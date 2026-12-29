//! Smart command output buffering, UTF-8 boundary alignment, ANSI stripping, and filtering.

use std::collections::VecDeque;
use std::io::Read;
use std::sync::{Arc, Mutex};

pub(super) const PIPE_HEAD_BYTES: usize = 4 * 1024;
pub(super) const PIPE_RING_TAIL_BYTES: usize = 128 * 1024;
pub(super) const DEFAULT_HEAD_KEEP_BYTES: usize = 2 * 1024;
pub(super) const DEFAULT_TAIL_KEEP_BYTES: usize = 14 * 1024;
pub(super) const MAX_FILTERED_OUTPUT_BYTES: usize = 16 * 1024;
pub(super) const DEFAULT_GREP_CONTEXT_LINES: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OutputMode {
    HeadTail,
    Tail,
    Grep,
}

impl OutputMode {
    pub(super) fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None | Some("head_tail") => Ok(Self::HeadTail),
            Some("tail") => Ok(Self::Tail),
            Some("grep") => Ok(Self::Grep),
            Some(other) => Err(format!(
                "Invalid output_mode '{}': expected 'head_tail', 'tail', or 'grep'",
                other
            )),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct OutputFilterOptions {
    pub(super) mode: OutputMode,
    pub(super) pattern: Option<String>,
    pub(super) context_lines: usize,
    pub(super) strip_ansi: bool,
    pub(super) head_bytes: usize,
    pub(super) tail_bytes: usize,
    pub(super) max_bytes: usize,
}

impl Default for OutputFilterOptions {
    fn default() -> Self {
        Self {
            mode: OutputMode::HeadTail,
            pattern: None,
            context_lines: DEFAULT_GREP_CONTEXT_LINES,
            strip_ansi: true,
            head_bytes: DEFAULT_HEAD_KEEP_BYTES,
            tail_bytes: DEFAULT_TAIL_KEEP_BYTES,
            max_bytes: MAX_FILTERED_OUTPUT_BYTES,
        }
    }
}

/// Bounded pipe buffer retaining the first `PIPE_HEAD_BYTES` and last `PIPE_RING_TAIL_BYTES`
/// while draining the child pipe to EOF so writers never encounter broken-pipe errors.
#[derive(Debug, Clone)]
pub(super) struct HeadTailPipeBuffer {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    total_bytes: usize,
    overflowed: bool,
    head_cap: usize,
    tail_cap: usize,
}

impl HeadTailPipeBuffer {
    pub(super) fn new() -> Self {
        Self::with_caps(PIPE_HEAD_BYTES, PIPE_RING_TAIL_BYTES)
    }

    pub(super) fn with_caps(head_cap: usize, tail_cap: usize) -> Self {
        Self {
            head: Vec::new(),
            tail: VecDeque::new(),
            total_bytes: 0,
            overflowed: false,
            head_cap,
            tail_cap,
        }
    }

    pub(super) fn push(&mut self, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        self.total_bytes = self.total_bytes.saturating_add(chunk.len());
        let head_rem = self.head_cap.saturating_sub(self.head.len());
        let to_head = chunk.len().min(head_rem);
        if to_head > 0 {
            self.head.extend_from_slice(&chunk[..to_head]);
        }
        let rest = &chunk[to_head..];
        if rest.is_empty() || self.tail_cap == 0 {
            if !rest.is_empty() {
                self.overflowed = true;
            }
            return;
        }
        if rest.len() >= self.tail_cap {
            self.tail.clear();
            self.tail.extend(&rest[rest.len() - self.tail_cap..]);
            self.overflowed = true;
        } else {
            let needed = self.tail.len() + rest.len();
            if needed > self.tail_cap {
                let drop_n = needed - self.tail_cap;
                self.tail.drain(..drop_n);
                self.overflowed = true;
            }
            self.tail.extend(rest);
        }
    }

    #[cfg(test)]
    pub(super) fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    #[cfg(test)]
    pub(super) fn retained_bytes(&self) -> usize {
        self.head.len() + self.tail.len()
    }

    #[cfg(test)]
    pub(super) fn overflowed(&self) -> bool {
        self.overflowed
    }

    fn into_decoded_parts(mut self, strip_ansi_codes: bool) -> (String, String, usize, bool) {
        let total = self.total_bytes;
        if !self.overflowed {
            let mut combined = self.head;
            combined.extend(self.tail);
            let raw = String::from_utf8_lossy(&combined).into_owned();
            let clean = if strip_ansi_codes { strip_ansi(&raw) } else { raw };
            return (clean, String::new(), total, false);
        }

        let head_trimmed = trim_trailing_incomplete_utf8(&self.head);
        let head_raw = String::from_utf8_lossy(head_trimmed).into_owned();
        let tail_vec: Vec<u8> = self.tail.drain(..).collect();
        let tail_aligned = align_tail_utf8_start(&tail_vec, true);
        let tail_raw = String::from_utf8_lossy(tail_aligned).into_owned();
        if strip_ansi_codes {
            (strip_ansi(&head_raw), strip_ansi(&tail_raw), total, true)
        } else {
            (head_raw, tail_raw, total, true)
        }
    }
}

pub(super) type BoundedPipe = (std::thread::JoinHandle<()>, Arc<Mutex<HeadTailPipeBuffer>>);

/// Drains `reader` until EOF while retaining `PIPE_HEAD_BYTES` head + `PIPE_RING_TAIL_BYTES` ring-tail.
pub(super) fn spawn_bounded_pipe_reader<R: Read + Send + 'static>(mut reader: R) -> BoundedPipe {
    let buf = Arc::new(Mutex::new(HeadTailPipeBuffer::new()));
    let buf_w = Arc::clone(&buf);
    let jh = std::thread::spawn(move || {
        let mut tmp = [0u8; 4096];
        loop {
            match reader.read(&mut tmp) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let mut g = buf_w.lock().unwrap_or_else(|e| e.into_inner());
                    g.push(&tmp[..n]);
                }
            }
        }
    });
    (jh, buf)
}

/// Trims any incomplete trailing multi-byte UTF-8 sequence (at most 3 bytes).
pub(super) fn trim_trailing_incomplete_utf8(bytes: &[u8]) -> &[u8] {
    if bytes.is_empty() {
        return bytes;
    }
    let check_start = bytes.len().saturating_sub(4);
    let mut i = bytes.len();
    while i > check_start {
        i -= 1;
        let b = bytes[i];
        if (b & 0xC0) != 0x80 {
            let expected = utf8_char_width(b);
            let available = bytes.len() - i;
            if expected > available {
                return &bytes[..i];
            }
            return bytes;
        }
    }
    bytes
}

/// Advances past any leading UTF-8 continuation bytes so decoding starts on a valid character boundary,
/// and optionally snaps to the first newline within 512 bytes when aligning a truncated ring-tail.
pub(super) fn align_tail_utf8_start(bytes: &[u8], snap_to_newline: bool) -> &[u8] {
    let mut start = 0usize;
    while start < bytes.len() && start < 4 && (bytes[start] & 0xC0) == 0x80 {
        start += 1;
    }
    let aligned = &bytes[start..];
    if snap_to_newline {
        let search_len = aligned.len().min(512);
        if let Some(nl) = aligned[..search_len].iter().position(|&b| b == b'\n') {
            if nl + 1 < aligned.len() {
                return &aligned[nl + 1..];
            }
        }
    }
    aligned
}

fn utf8_char_width(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if (first & 0xE0) == 0xC0 {
        2
    } else if (first & 0xF0) == 0xE0 {
        3
    } else if (first & 0xF8) == 0xF0 {
        4
    } else {
        1
    }
}

/// Strips ANSI CSI (`\x1b[...`), OSC (`\x1b]...`), and 2-byte ESC terminal control sequences.
pub(super) fn strip_ansi(input: &str) -> String {
    if !input.contains('\x1b') {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == 0x1B {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'[' => {
                    // CSI: parameter bytes 0x30..=0x3F, intermediate 0x20..=0x2F, final 0x40..=0x7E
                    i += 1;
                    while i < bytes.len() && !(0x40..=0x7E).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                }
                b']' => {
                    // OSC: terminated by BEL (0x07) or ST (ESC \)
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1B && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                b'(' | b')' | b'*' | b'+' => {
                    i = (i + 2).min(bytes.len());
                }
                _ => {
                    i += 1;
                }
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn slice_head_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let candidate = &s[..end];
    let bytes = candidate.as_bytes();
    let lookback_start = bytes.len().saturating_sub(256);
    if let Some(rel_nl) = bytes[lookback_start..].iter().rposition(|&b| b == b'\n') {
        let nl_idx = lookback_start + rel_nl;
        if nl_idx > 0 {
            return &candidate[..nl_idx];
        }
    }
    candidate
}

fn slice_tail_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut start = s.len().saturating_sub(max_bytes);
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    let candidate = &s[start..];
    let bytes = candidate.as_bytes();
    let lookahead_end = bytes.len().min(256);
    if let Some(nl) = bytes[..lookahead_end].iter().position(|&b| b == b'\n') {
        if nl + 1 < candidate.len() {
            return &candidate[nl + 1..];
        }
    }
    candidate
}

fn grep_text(text: &str, pattern: &str, context_lines: usize, max_bytes: usize) -> (String, bool) {
    let keywords: Vec<String> = pattern
        .split('|')
        .map(|k| k.trim().to_lowercase())
        .filter(|k| !k.is_empty())
        .collect();
    if keywords.is_empty() {
        return (String::new(), false);
    }

    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return (String::new(), false);
    }

    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let lower = line.to_lowercase();
        if keywords.iter().any(|kw| lower.contains(kw)) {
            let start = idx.saturating_sub(context_lines);
            let end = (idx + context_lines).min(lines.len() - 1);
            if let Some(last) = ranges.last_mut() {
                if start <= last.1 + 1 {
                    last.1 = last.1.max(end);
                    continue;
                }
            }
            ranges.push((start, end));
        }
    }

    if ranges.is_empty() {
        return (String::new(), false);
    }

    let mut out = String::new();
    let mut truncated = false;
    for (ri, (start, end)) in ranges.iter().enumerate() {
        if ri > 0 {
            if out.len() + 4 > max_bytes {
                truncated = true;
                break;
            }
            out.push_str("--\n");
        }
        for line in &lines[*start..=*end] {
            let needed = line.len() + 1;
            if out.len() + needed > max_bytes {
                let rem = max_bytes.saturating_sub(out.len());
                if rem > 0 {
                    out.push_str(slice_head_utf8(line, rem));
                }
                truncated = true;
                break;
            }
            out.push_str(line);
            out.push('\n');
        }
        if truncated {
            break;
        }
    }

    if truncated {
        out.push_str("\n[... truncated grep output ...]");
    }
    (out, truncated)
}

pub(super) fn filter_pipe_buffer(
    buf: HeadTailPipeBuffer,
    opts: &OutputFilterOptions,
) -> (String, bool) {
    let (head_or_full, tail_opt, total_bytes, overflowed) =
        buf.into_decoded_parts(opts.strip_ansi);

    match opts.mode {
        OutputMode::HeadTail => {
            if !overflowed {
                if head_or_full.len() <= opts.head_bytes + opts.tail_bytes {
                    return (head_or_full, false);
                }
                let head_part = slice_head_utf8(&head_or_full, opts.head_bytes);
                let tail_part = slice_tail_utf8(&head_or_full, opts.tail_bytes);
                let dropped = total_bytes.saturating_sub(head_part.len() + tail_part.len());
                (
                    format!("{head_part}\n[... truncated {dropped} bytes ...]\n{tail_part}"),
                    true,
                )
            } else {
                let head_part = slice_head_utf8(&head_or_full, opts.head_bytes);
                let tail_part = slice_tail_utf8(&tail_opt, opts.tail_bytes);
                let dropped = total_bytes
                    .saturating_sub(head_part.len() + tail_part.len())
                    .max(1);
                (
                    format!("{head_part}\n[... truncated {dropped} bytes ...]\n{tail_part}"),
                    true,
                )
            }
        }
        OutputMode::Tail => {
            if !overflowed {
                if head_or_full.len() <= opts.max_bytes {
                    return (head_or_full, false);
                }
                let tail_part = slice_tail_utf8(&head_or_full, opts.max_bytes);
                let dropped = total_bytes.saturating_sub(tail_part.len());
                (
                    format!("[... truncated {dropped} bytes ...]\n{tail_part}"),
                    true,
                )
            } else {
                let tail_part = slice_tail_utf8(&tail_opt, opts.max_bytes);
                let dropped = total_bytes.saturating_sub(tail_part.len()).max(1);
                (
                    format!("[... truncated {dropped} bytes ...]\n{tail_part}"),
                    true,
                )
            }
        }
        OutputMode::Grep => {
            let pat = opts.pattern.as_deref().unwrap_or("");
            let searchable = if overflowed {
                format!("{head_or_full}\n{tail_opt}")
            } else {
                head_or_full
            };
            let (matched, grep_trunc) =
                grep_text(&searchable, pat, opts.context_lines, opts.max_bytes);
            (matched, overflowed || grep_trunc)
        }
    }
}

/// L5-23: Truncates a raw string on a valid UTF-8 character boundary *before* `serde_json::to_string`
/// so multi-byte Vietnamese text or JSON escape sequences (`\"`, `\\`, `\n`) are never split mid-token.
#[cfg(test)]
pub(in crate::bridges::mcp_server) fn truncate_utf8_for_json(s: &str, max_raw_bytes: usize) -> (String, bool) {
    if s.len() <= max_raw_bytes {
        return (s.to_string(), false);
    }
    (slice_head_utf8(s, max_raw_bytes).to_string(), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_output_filter_head_tail_preserves_utf8_ansi_and_failures() {
        let mut buf = HeadTailPipeBuffer::new();
        // > 50 KB of Vietnamese UTF-8 + ANSI color codes + failures block at end (AC1)
        let header = "\x1b[32mĐầu log tiếng Việt: kiểm tra hệ thống ✓\x1b[0m\n";
        buf.push(header.as_bytes());
        let filler = "\x1b[33mDòng dữ liệu tiếng Việt số liệu dài — 0123456789abcdef\x1b[0m\n";
        for _ in 0..1200 {
            buf.push(filler.as_bytes());
        }
        let footer = "\x1b[31mfailures:\n    tests::test_critical_bug\n\ntest result: FAILED. 1 failed\x1b[0m\n";
        buf.push(footer.as_bytes());
        assert!(buf.total_bytes() > 50 * 1024);

        let (out, truncated) = filter_pipe_buffer(buf, &OutputFilterOptions::default());
        assert!(truncated);
        assert!(out.contains("Đầu log tiếng Việt"), "head must be preserved");
        assert!(out.contains("failures:"), "tail failures block must be preserved");
        assert!(out.contains("test_critical_bug"));
        assert!(out.contains("[... truncated "));
        assert!(!out.contains('\x1b'), "ANSI escape sequences must be stripped");
        assert!(!out.contains('\u{FFFD}'), "must not contain UTF-8 replacement char");
        assert!(out.len() <= MAX_FILTERED_OUTPUT_BYTES + 64);
    }

    #[test]
    fn test_output_filter_ring_overflow_utf8_alignment() {
        // Force overflow (> 132 KB) with 3-byte Vietnamese characters so split lands mid-char
        let mut buf = HeadTailPipeBuffer::new();
        let line = "Tiếng Việt có dấu ư ơ ă â đ ê ô — kiểm tra biên UTF-8\n";
        for _ in 0..3000 {
            buf.push(line.as_bytes());
        }
        assert!(buf.overflowed());
        assert!(buf.retained_bytes() <= PIPE_HEAD_BYTES + PIPE_RING_TAIL_BYTES);

        let (out, truncated) = filter_pipe_buffer(buf, &OutputFilterOptions::default());
        assert!(truncated);
        assert!(!out.contains('\u{FFFD}'), "overflow split must never create U+FFFD");
        assert!(out.contains("Tiếng Việt có dấu"));
    }

    #[test]
    fn test_output_filter_grep_mode_multi_keyword_and_context() {
        let mut buf = HeadTailPipeBuffer::new();
        let log = "line 1 ok\nline 2 ok\nline 3 context before\nline 4 FAILED: bad input\nline 5 context after\nline 6 ok\nline 7 ok\nline 8 ok\nline 9 PANIC at main.rs:42\nline 10 tail\n";
        buf.push(log.as_bytes());

        let opts = OutputFilterOptions {
            mode: OutputMode::Grep,
            pattern: Some("failed|panic".to_string()),
            context_lines: 1,
            ..OutputFilterOptions::default()
        };
        let (out, truncated) = filter_pipe_buffer(buf, &opts);
        assert!(!truncated);
        assert!(out.contains("line 3 context before"));
        assert!(out.contains("line 4 FAILED: bad input"));
        assert!(out.contains("line 5 context after"));
        assert!(out.contains("--\n"));
        assert!(out.contains("line 9 PANIC at main.rs:42"));
        assert!(!out.contains("line 1 ok"));
    }

    #[test]
    fn test_output_filter_tail_mode() {
        let mut buf = HeadTailPipeBuffer::new();
        for i in 0..800 {
            buf.push(format!("row-{i:04}: some repeated padding text here\n").as_bytes());
        }
        let opts = OutputFilterOptions {
            mode: OutputMode::Tail,
            ..OutputFilterOptions::default()
        };
        let (out, truncated) = filter_pipe_buffer(buf, &opts);
        assert!(truncated);
        assert!(out.contains("row-0799:"));
        assert!(!out.contains("row-0000:"));
    }

    #[test]
    fn test_strip_ansi_csi_and_osc() {
        let s = "\x1b[1;31mError\x1b[0m: \x1b]0;Window Title\x07plain\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\";
        assert_eq!(strip_ansi(s), "Error: plainlink");
    }
}
