//! Pure-Rust parser for Antigravity `brain/<conv>/.system_generated/logs/transcript.jsonl`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;

use crate::core::settings::ChatFeedMsg;

/// P3-09: Typed NDJSON row avoiding generic `serde_json::Value` map allocations per line.
#[derive(Deserialize)]
struct RawTranscriptRow<'a> {
    #[serde(rename = "type", default)]
    ty: &'a str,
    #[serde(default)]
    created_at: Option<&'a str>,
    #[serde(default)]
    content: Option<std::borrow::Cow<'a, str>>,
    #[serde(default)]
    response: Option<std::borrow::Cow<'a, str>>,
    #[serde(default)]
    text: Option<std::borrow::Cow<'a, str>>,
    #[serde(default)]
    thinking: Option<std::borrow::Cow<'a, str>>,
    #[serde(default)]
    model: Option<std::borrow::Cow<'a, str>>,
    #[serde(default)]
    input_tokens: Option<f64>,
    #[serde(default)]
    cache_read_tokens: Option<f64>,
    #[serde(default)]
    output_tokens: Option<f64>,
}

const MAX_CACHE_ENTRIES: usize = 160;
const MAX_MSG_CHARS: usize = 680;
pub const MAX_TITLE_CHARS: usize = 72;

#[derive(Debug, Clone)]
pub struct ParsedResponse {
    pub line_idx: usize,
    pub ts_ms: i64,
    pub model: String,
    pub input: u64,
    pub cache_read: u64,
    pub output: u64,
    pub est_thinking: u64,
    pub duration_sec: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedTranscript {
    pub conv_id: String,
    pub mtime_ms: i64,
    pub step_count: u64,
    pub is_user_conv: bool,
    pub has_req_tag: bool,
    pub last_activity_ms: i64,
    pub title: String,
    pub recent_messages: Vec<ChatFeedMsg>,
    pub responses: Vec<ParsedResponse>,
    pub checkpoint_usage: Vec<ParsedResponse>,
    pub last_checkpoint_idx: Option<usize>,
}

impl ParsedTranscript {
    pub fn last_resp(&self) -> Option<&ParsedResponse> {
        self.responses.last()
    }

    /// Context tokens currently in the window (0 right after a `/compact` checkpoint).
    pub fn used_tokens(&self) -> u64 {
        match (self.last_resp(), self.last_checkpoint_idx) {
            (Some(r), Some(cp)) if cp > r.line_idx => 0,
            (Some(r), _) => r.input + r.cache_read,
            _ => 0,
        }
    }

    /// Responses that happened after the last checkpoint (used for sparkline / burn rate).
    pub fn post_checkpoint(&self) -> &[ParsedResponse] {
        let start = match self.last_checkpoint_idx {
            Some(cp) => self.responses.iter().position(|r| r.line_idx > cp).unwrap_or(self.responses.len()),
            None => 0,
        };
        &self.responses[start..]
    }
}

pub(super) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `YYYY-MM-DDTHH:MM:SS[.fff](Z|+HH:MM|-HH:MM)` -> unix milliseconds.
pub fn parse_iso8601_ms(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !(b[10] == b'T' || b[10] == b' ') {
        return None;
    }
    let num = |a: usize, l: usize| -> Option<i64> { s.get(a..a + l)?.parse::<i64>().ok() };
    let (y, mo, d, h, mi, se) = (num(0, 4)?, num(5, 2)?, num(8, 2)?, num(11, 2)?, num(14, 2)?, num(17, 2)?);
    let mut idx = 19;
    let mut ms = 0i64;
    if b.get(idx) == Some(&b'.') {
        idx += 1;
        let start = idx;
        while idx < b.len() && b[idx].is_ascii_digit() {
            idx += 1;
        }
        let frac: String = s[start..idx].chars().take(3).collect();
        ms = frac.parse::<i64>().unwrap_or(0);
        for _ in frac.len()..3 {
            ms *= 10;
        }
    }
    let mut off_min = 0i64;
    if let Some(&c) = b.get(idx) {
        if c == b'+' || c == b'-' {
            let hh = s.get(idx + 1..idx + 3)?.parse::<i64>().ok()?;
            let mm = s.get(idx + 4..idx + 6).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
            off_min = if c == b'+' { 1 } else { -1 } * (hh * 60 + mm);
        }
    }
    let days = days_from_civil(y, mo, d);
    Some(((days * 86_400 + h * 3600 + mi * 60 + se) - off_min * 60) * 1000 + ms)
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out = out.trim_end().to_string();
    out.push('…');
    out
}

/// Drops `<tag>` fragments, turns `[label](url)` into `label`, collapses whitespace.
pub fn clean_text(raw: &str) -> String {
    if !raw.contains('<') && !raw.contains('[') {
        return raw.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    let mut out = String::with_capacity(raw.len().min(4096));
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '<' {
            if let Some(off) = chars[i + 1..].iter().take(200).position(|&x| x == '>') {
                let inner: String = chars[i + 1..i + 1 + off].iter().collect();
                if !inner.is_empty() && !inner.contains('<') {
                    out.push(' ');
                    i += off + 2;
                    continue;
                }
            }
        }
        if c == '[' {
            if let Some(close) = chars[i + 1..].iter().take(300).position(|&x| x == ']') {
                let after = i + 1 + close + 1;
                if chars.get(after) == Some(&'(') {
                    if let Some(pc) = chars[after + 1..].iter().take(600).position(|&x| x == ')') {
                        out.extend(chars[i + 1..i + 1 + close].iter());
                        i = after + 1 + pc + 1;
                        continue;
                    }
                }
            }
        }
        out.push(c);
        i += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Returns `(text, has_user_request_tag)` using the LAST `<USER_REQUEST>` block.
pub fn extract_user_request_text(raw: &str) -> (String, bool) {
    let lower = raw.to_ascii_lowercase();
    if let Some(pos) = lower.rfind("<user_request>") {
        let start = pos + "<user_request>".len();
        let end = lower[start..].find("</user_request>").map(|e| start + e).unwrap_or(raw.len());
        let body = &raw[start..end];
        let body_lower = &lower[start..end];
        let body = match body_lower.find("<additional_metadata>") {
            Some(m) => &body[..m],
            None => body,
        };
        return (clean_text(body), true);
    }
    let cut = lower.find("<additional_metadata>").unwrap_or(raw.len());
    (clean_text(&raw[..cut]), false)
}

#[inline]
fn opt_tok(v: Option<f64>) -> u64 {
    v.map(|f| f.max(0.0) as u64).unwrap_or(0)
}

fn push_msg(feed: &mut Vec<ChatFeedMsg>, role: &str, text: &str, ts_ms: i64) {
    let clean = text.trim();
    if clean.is_empty() {
        return;
    }
    let capped: String = if clean.chars().count() > MAX_MSG_CHARS {
        let mut s: String = clean.chars().take(MAX_MSG_CHARS - 1).collect();
        s.push('…');
        s
    } else {
        clean.to_string()
    };
    feed.push(ChatFeedMsg { role: role.to_string(), text: capped, ts: ts_ms as f64 });
    if feed.len() > 12 {
        feed.remove(0);
    }
}

#[derive(Clone, Default)]
struct TranscriptParseState {
    parsed_offset: u64,
    mtime_ms: i64,
    next_row_seq: usize,
    saw_leading_system: bool,
    seen_first: bool,
    first_user_trim: String,
    user_inputs: u32,
    last_user_ms: i64,
    first_title_cand: String,
    title: String,
    prev_ts: Option<i64>,
    parsed: Arc<ParsedTranscript>,
}

impl TranscriptParseState {
    fn new(conv_id: &str, mtime_ms: i64) -> Self {
        Self {
            parsed: Arc::new(ParsedTranscript { conv_id: conv_id.to_string(), mtime_ms, ..Default::default() }),
            ..Default::default()
        }
    }

    fn feed_row(&mut self, row: RawTranscriptRow<'_>, fallback_ms: i64) {
        let parsed = Arc::make_mut(&mut self.parsed);
        parsed.step_count += 1;
        let idx = self.next_row_seq;
        self.next_row_seq += 1;
        let ty = row.ty;
        if !self.seen_first {
            self.seen_first = true;
            self.saw_leading_system = ty == "SYSTEM_MESSAGE";
        }
        let ts = row.created_at.and_then(parse_iso8601_ms);
        match ty {
            "USER_INPUT" => {
                self.user_inputs += 1;
                if let Some(t) = ts {
                    self.last_user_ms = self.last_user_ms.max(t);
                }
                let raw = row.content.as_deref().unwrap_or("");
                let (msg, tagged) = extract_user_request_text(raw);
                parsed.has_req_tag |= tagged;
                if self.first_user_trim.is_empty() {
                    self.first_user_trim = raw.trim().chars().take(24).collect();
                }
                if !msg.is_empty() {
                    if self.first_title_cand.is_empty() {
                        self.first_title_cand = msg.clone();
                    }
                    if self.title.is_empty() && !msg.trim().eq_ignore_ascii_case("/compact") {
                        self.title = msg.clone();
                    }
                    push_msg(&mut parsed.recent_messages, "user", &msg, ts.unwrap_or(fallback_ms));
                }
            }
            "CHECKPOINT" => {
                parsed.last_checkpoint_idx = Some(idx);
                parsed.checkpoint_usage.push(ParsedResponse {
                    line_idx: idx,
                    ts_ms: ts.unwrap_or(fallback_ms),
                    model: row.model.map(|c| c.into_owned()).unwrap_or_else(|| "unknown".into()),
                    input: opt_tok(row.input_tokens),
                    cache_read: opt_tok(row.cache_read_tokens),
                    output: opt_tok(row.output_tokens),
                    est_thinking: 0,
                    duration_sec: None,
                });
            }
            "PLANNER_RESPONSE" => {
                let reply = [row.response.as_deref(), row.content.as_deref(), row.text.as_deref()]
                    .into_iter()
                    .flatten()
                    .find(|s| !s.trim().is_empty())
                    .unwrap_or("");
                if !reply.is_empty() {
                    push_msg(&mut parsed.recent_messages, "assistant", reply, ts.unwrap_or(fallback_ms));
                }
                let thinking_chars = row.thinking.as_deref().map(|s| s.chars().count()).unwrap_or(0) as u64;
                let duration_sec = match (ts, self.prev_ts) {
                    (Some(a), Some(b)) => {
                        let dt = (a - b) as f64 / 1000.0;
                        (0.25..=180.0).contains(&dt).then_some(dt)
                    }
                    _ => None,
                };
                parsed.responses.push(ParsedResponse {
                    line_idx: idx,
                    ts_ms: ts.unwrap_or(fallback_ms),
                    model: row.model.map(|c| c.into_owned()).unwrap_or_else(|| "unknown".into()),
                    input: opt_tok(row.input_tokens),
                    cache_read: opt_tok(row.cache_read_tokens),
                    output: opt_tok(row.output_tokens),
                    est_thinking: thinking_chars / 4,
                    duration_sec,
                });
            }
            _ => {}
        }
        if ts.is_some() {
            self.prev_ts = ts;
        }
    }

    fn finalize(&mut self, mtime_ms: i64) {
        self.mtime_ms = mtime_ms;
        let parsed = Arc::make_mut(&mut self.parsed);
        parsed.mtime_ms = mtime_ms;
        let first_trim = self.first_user_trim.trim();
        parsed.is_user_conv = parsed.has_req_tag
            || (self.user_inputs > 0
                && !self.saw_leading_system
                && !first_trim.starts_with("TASK:")
                && !first_trim.starts_with("You are "));
        let raw_title = if !self.title.is_empty() { &self.title } else { &self.first_title_cand };
        parsed.title = if raw_title.is_empty() {
            parsed.conv_id.chars().take(8).collect()
        } else {
            truncate_chars(raw_title, MAX_TITLE_CHARS)
        };
        let last_resp_ms = parsed.responses.last().map(|r| r.ts_ms).unwrap_or(0);
        parsed.last_activity_ms = match self.last_user_ms.max(last_resp_ms) {
            0 => mtime_ms,
            v => v,
        };
    }

    fn parsed_arc(&self) -> Arc<ParsedTranscript> {
        Arc::clone(&self.parsed)
    }

    /// True when the cached parse already covers the whole file at this mtime.
    fn is_current(&self, mtime_ms: i64, len: u64) -> bool {
        self.mtime_ms == mtime_ms && self.parsed_offset == len
    }

    /// True when the file shrank below what was already parsed (rewritten transcript).
    fn is_truncated_by(&self, len: u64) -> bool {
        len < self.parsed_offset
    }

    /// Parses only the bytes appended since the previous call and refreshes derived fields.
    fn read_delta(&mut self, path: &Path, len: u64, mtime_ms: i64) -> Option<()> {
        use std::io::{Read, Seek, SeekFrom};

        let start_offset = self.parsed_offset;
        let mut buf = Vec::new();
        if len > start_offset {
            let mut f = std::fs::File::open(path).ok()?;
            f.seek(SeekFrom::Start(start_offset)).ok()?;
            f.take(len - start_offset).read_to_end(&mut buf).ok()?;
        }

        let mut consumed = 0u64;
        let mut pos = 0usize;
        while pos < buf.len() {
            if let Some(nl_rel) = buf[pos..].iter().position(|&b| b == b'\n') {
                let trimmed = buf[pos..pos + nl_rel].trim_ascii();
                if !trimmed.is_empty() {
                    if let Ok(row) = serde_json::from_slice::<RawTranscriptRow<'_>>(trimmed) {
                        self.feed_row(row, mtime_ms);
                    }
                }
                let step = nl_rel + 1;
                pos += step;
                consumed += step as u64;
            } else {
                let tail = &buf[pos..];
                let trimmed = tail.trim_ascii();
                if trimmed.is_empty() {
                    consumed += tail.len() as u64;
                } else if let Ok(row) = serde_json::from_slice::<RawTranscriptRow<'_>>(trimmed) {
                    self.feed_row(row, mtime_ms);
                    consumed += tail.len() as u64;
                }
                break;
            }
        }

        self.parsed_offset = start_offset + consumed;
        self.finalize(mtime_ms);
        Some(())
    }
}

#[cfg(test)]
fn parse_transcript_text(conv_id: &str, text: &str, mtime_ms: i64) -> ParsedTranscript {
    let mut state = TranscriptParseState::new(conv_id, mtime_ms);
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(row) = serde_json::from_str::<RawTranscriptRow<'_>>(line) {
            state.feed_row(row, mtime_ms);
        }
    }
    state.finalize(mtime_ms);
    (*state.parsed_arc()).clone()
}

/// Bounded `conv_id -> TranscriptParseState` cache so unchanged transcripts are never re-parsed
/// and appended transcripts only parse newly written bytes.
#[derive(Default)]
pub struct TranscriptCache {
    map: HashMap<String, TranscriptParseState>,
}

impl TranscriptCache {
    /// Zero-clone cached load using `Arc<ParsedTranscript>` (P3-08/09).
    pub fn load_arc(&mut self, conv_id: &str, path: &Path) -> Option<Arc<ParsedTranscript>> {
        let meta = std::fs::metadata(path).ok()?;
        let len = meta.len();
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        if let Some(st) = self.map.get(conv_id) {
            if st.is_current(mtime_ms, len) {
                return Some(st.parsed_arc());
            }
            if st.is_truncated_by(len) {
                self.map.remove(conv_id);
            }
        }

        if !self.map.contains_key(conv_id) && self.map.len() >= MAX_CACHE_ENTRIES {
            if let Some(oldest) = self.map.iter().min_by_key(|(_, v)| v.mtime_ms).map(|(k, _)| k.clone()) {
                self.map.remove(&oldest);
            }
        }

        let st = self
            .map
            .entry(conv_id.to_string())
            .or_insert_with(|| TranscriptParseState::new(conv_id, mtime_ms));
        st.read_delta(path, len, mtime_ms)?;
        Some(st.parsed_arc())
    }

    #[cfg(any(test, feature = "perf_probe"))]
    pub fn load(&mut self, conv_id: &str, path: &Path) -> Option<ParsedTranscript> {
        self.load_arc(conv_id, path).map(|a| (*a).clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_iso8601_offsets() {
        let z = parse_iso8601_ms("2026-12-18T06:49:26Z").unwrap();
        let plus7 = parse_iso8601_ms("2026-12-18T13:49:26+07:00").unwrap();
        assert_eq!(z, plus7);
        assert_eq!(parse_iso8601_ms("1970-01-01T00:00:01.500Z"), Some(1500));
        assert!(parse_iso8601_ms("garbage").is_none());
    }

    #[test]
    fn test_extract_last_user_request() {
        let raw = "<CONTEXT_SUMMARY>old <USER_REQUEST>x</USER_REQUEST></CONTEXT_SUMMARY>\n<USER_REQUEST>\n/compact [doc](http://a.b)\n</USER_REQUEST>\n<ADDITIONAL_METADATA>time</ADDITIONAL_METADATA>";
        let (t, tagged) = extract_user_request_text(raw);
        assert!(tagged);
        assert_eq!(t, "/compact doc");
    }

    #[test]
    fn test_title_truncation_utf8() {
        let long = "Đ".repeat(100);
        let line = format!(
            "{{\"type\":\"USER_INPUT\",\"created_at\":\"2026-12-18T01:00:00Z\",\"content\":\"<USER_REQUEST>{long}</USER_REQUEST>\"}}"
        );
        let p = parse_transcript_text("abcdef123456", &line, 0);
        assert_eq!(p.title.chars().count(), MAX_TITLE_CHARS);
        assert!(p.title.ends_with('…'));
        assert!(p.is_user_conv);
    }

    #[test]
    fn test_subagent_and_checkpoint() {
        let sub = "{\"type\":\"SYSTEM_MESSAGE\",\"content\":\"hi\"}\n{\"type\":\"USER_INPUT\",\"content\":\"TASK: do\"}";
        assert!(!parse_transcript_text("sub", sub, 5).is_user_conv);
        let main = [
            "{\"type\":\"USER_INPUT\",\"created_at\":\"2026-12-18T01:00:00Z\",\"content\":\"<USER_REQUEST>hello</USER_REQUEST>\"}",
            "{\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-18T01:00:05Z\",\"model\":\"m\",\"input_tokens\":10,\"cache_read_tokens\":90,\"output_tokens\":5}",
            "{\"type\":\"CHECKPOINT\",\"created_at\":\"2026-12-18T01:00:09Z\",\"input_tokens\":1,\"cache_read_tokens\":2,\"output_tokens\":3}",
        ]
        .join("\n");
        let p = parse_transcript_text("main", &main, 0);
        assert!(p.is_user_conv);
        assert_eq!(p.used_tokens(), 0);
        assert_eq!(p.responses.len(), 1);
        assert_eq!(p.checkpoint_usage.len(), 1);
        assert!(p.post_checkpoint().is_empty());
        assert!(p.last_activity_ms > 0);
    }

    #[test]
    fn test_incremental_cache_append_partial_and_truncate() {
        use std::io::Write;

        let dir = std::env::temp_dir().join(format!("pet_inc_cache_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("transcript.jsonl");

        let l1 = "{\"type\":\"USER_INPUT\",\"created_at\":\"2026-12-18T01:00:00Z\",\"content\":\"<USER_REQUEST>hello</USER_REQUEST>\"}";
        let l2 = "{\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-18T01:00:05Z\",\"model\":\"m\",\"input_tokens\":10,\"cache_read_tokens\":90,\"output_tokens\":5}";
        std::fs::write(&path, format!("{l1}\n{l2}")).unwrap();

        let mut cache = TranscriptCache::default();
        let p1 = cache.load("c1", &path).unwrap();
        assert_eq!(p1.step_count, 2);
        assert_eq!(p1.responses.len(), 1);

        // Append an incomplete JSON fragment; cache should ignore it and keep prior stats.
        {
            let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            f.write_all(b"\n{\"type\":\"PLANNER_RES").unwrap();
        }
        let p2 = cache.load("c1", &path).unwrap();
        assert_eq!(p2.step_count, 2);
        assert_eq!(p2.responses.len(), 1);

        // Append the rest of the incomplete line + a new PLANNER_RESPONSE line.
        {
            let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            f.write_all(b"PONSE\",\"created_at\":\"2026-12-18T01:00:10Z\",\"model\":\"m\",\"input_tokens\":20,\"cache_read_tokens\":100,\"output_tokens\":10}\n{\"type\":\"PLANNER_RESPONSE\",\"created_at\":\"2026-12-18T01:00:15Z\",\"model\":\"m\",\"input_tokens\":30,\"cache_read_tokens\":110,\"output_tokens\":15}\n").unwrap();
        }
        let p3 = cache.load("c1", &path).unwrap();
        let full = parse_transcript_text("c1", &std::fs::read_to_string(&path).unwrap(), p3.mtime_ms);
        assert_eq!(p3.step_count, full.step_count);
        assert_eq!(p3.responses.len(), full.responses.len());
        assert_eq!(p3.used_tokens(), full.used_tokens());
        assert_eq!(p3.last_activity_ms, full.last_activity_ms);

        // Overwrite with a shorter 1-line transcript (len < parsed_offset) resets cleanly.
        std::fs::write(&path, l1).unwrap();
        let p4 = cache.load("c1", &path).unwrap();
        assert_eq!(p4.step_count, 1);
        assert_eq!(p4.responses.len(), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
