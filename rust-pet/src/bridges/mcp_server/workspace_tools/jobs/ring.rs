use std::collections::VecDeque;

use super::super::output_filter::{align_tail_utf8_start, strip_ansi, trim_trailing_incomplete_utf8};
use super::super::truncate_chars;

struct OutputChunk {
    is_stderr: bool,
    start_offset: u64,
    data: Vec<u8>,
}

pub(super) struct JobOutputRing {
    chunks: VecDeque<OutputChunk>,
    stored_bytes: usize,
    pub(super) base_offset: u64,
    pub(super) total_bytes: u64,
    cap_bytes: usize,
}

impl JobOutputRing {
    pub(super) fn new(cap_bytes: usize) -> Self {
        Self {
            chunks: VecDeque::new(),
            stored_bytes: 0,
            base_offset: 0,
            total_bytes: 0,
            cap_bytes,
        }
    }

    pub(super) fn push(&mut self, is_stderr: bool, bytes: &[u8]) {
        if bytes.is_empty() || self.cap_bytes == 0 {
            return;
        }
        if bytes.len() >= self.cap_bytes {
            let keep = &bytes[bytes.len() - self.cap_bytes..];
            let new_total = self.total_bytes.saturating_add(bytes.len() as u64);
            let new_base = new_total.saturating_sub(keep.len() as u64);
            self.chunks.clear();
            self.chunks.push_back(OutputChunk {
                is_stderr,
                start_offset: new_base,
                data: keep.to_vec(),
            });
            self.stored_bytes = keep.len();
            self.base_offset = new_base;
            self.total_bytes = new_total;
            return;
        }

        let start_offset = self.total_bytes;
        self.chunks.push_back(OutputChunk {
            is_stderr,
            start_offset,
            data: bytes.to_vec(),
        });
        self.stored_bytes += bytes.len();
        self.total_bytes = self.total_bytes.saturating_add(bytes.len() as u64);

        while self.stored_bytes > self.cap_bytes {
            let excess = self.stored_bytes - self.cap_bytes;
            let drop_whole = self.chunks.front().is_some_and(|c| c.data.len() <= excess);
            if drop_whole {
                if let Some(dropped) = self.chunks.pop_front() {
                    self.stored_bytes -= dropped.data.len();
                    self.base_offset = self.base_offset.saturating_add(dropped.data.len() as u64);
                }
            } else if let Some(front) = self.chunks.front_mut() {
                front.data.drain(..excess);
                front.start_offset = front.start_offset.saturating_add(excess as u64);
                self.stored_bytes -= excess;
                self.base_offset = self.base_offset.saturating_add(excess as u64);
            } else {
                break;
            }
        }
    }

    pub(super) fn read_delta(&self, cursor: u64, max_chars: usize) -> (String, String, u64, bool) {
        let evicted = cursor < self.base_offset;
        let eff_cursor = cursor.max(self.base_offset);
        let (mut out_bytes, mut err_bytes) = (Vec::new(), Vec::new());

        for chunk in &self.chunks {
            let chunk_end = chunk.start_offset.saturating_add(chunk.data.len() as u64);
            if chunk_end <= eff_cursor {
                continue;
            }
            let slice_start = eff_cursor.saturating_sub(chunk.start_offset) as usize;
            let slice = &chunk.data[slice_start..];
            if chunk.is_stderr {
                err_bytes.extend_from_slice(slice);
            } else {
                out_bytes.extend_from_slice(slice);
            }
        }

        let decode = |raw: &[u8]| -> (String, bool, usize) {
            let aligned = if eff_cursor > 0 {
                align_tail_utf8_start(raw, false)
            } else {
                raw
            };
            let trimmed = trim_trailing_incomplete_utf8(aligned);
            let trailing = aligned.len().saturating_sub(trimmed.len());
            let (s, trunc) =
                truncate_chars(&strip_ansi(&String::from_utf8_lossy(trimmed)), max_chars);
            (s, trunc, trailing)
        };
        let (stdout, out_trunc, out_rem) = decode(&out_bytes);
        let (stderr, err_trunc, err_rem) = decode(&err_bytes);
        let tail_rem = match self.chunks.back() {
            Some(last) if last.is_stderr => err_rem,
            Some(_) => out_rem,
            None => 0,
        };
        let next_cursor = self
            .total_bytes
            .saturating_sub(tail_rem as u64)
            .max(eff_cursor);
        (stdout, stderr, next_cursor, evicted || out_trunc || err_trunc)
    }

    pub(super) fn read_tail_lines(
        &self,
        tail_lines: usize,
        max_chars: usize,
    ) -> (String, String, u64, bool) {
        let want_bytes = max_chars.saturating_mul(6).max(4096);
        let take_tail = |is_stderr: bool| -> (String, bool) {
            let mut picked: Vec<&[u8]> = Vec::new();
            let (mut bytes, mut newlines, mut skipped) = (0usize, 0usize, false);
            for chunk in self
                .chunks
                .iter()
                .rev()
                .filter(|c| c.is_stderr == is_stderr)
            {
                if newlines > tail_lines && bytes >= want_bytes {
                    skipped = true;
                    break;
                }
                newlines += chunk.data.iter().filter(|&&b| b == b'\n').count();
                bytes += chunk.data.len();
                picked.push(&chunk.data);
            }
            let mut raw = Vec::with_capacity(bytes);
            for part in picked.iter().rev() {
                raw.extend_from_slice(part);
            }
            let aligned = if self.base_offset > 0 || skipped {
                align_tail_utf8_start(&raw, true)
            } else {
                &raw[..]
            };
            let clean = strip_ansi(&String::from_utf8_lossy(aligned));
            let lines: Vec<&str> = clean.lines().collect();
            let line_trunc = lines.len() > tail_lines;
            let sliced = if line_trunc {
                lines[lines.len() - tail_lines..].join("\n")
            } else {
                clean
            };
            let (capped, char_trunc) = truncate_chars(&sliced, max_chars);
            (capped, skipped || line_trunc || char_trunc)
        };
        let (stdout, out_trunc) = take_tail(false);
        let (stderr, err_trunc) = take_tail(true);
        (
            stdout,
            stderr,
            self.total_bytes,
            self.base_offset > 0 || out_trunc || err_trunc,
        )
    }
}
