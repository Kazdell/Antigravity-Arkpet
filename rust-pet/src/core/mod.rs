pub mod affinity;
pub mod approval_queue;
pub mod assistant;
pub mod constants;
pub mod desktop_control;
pub mod diagnostics;
pub mod i18n;
pub mod persona;
pub mod settings;
pub mod spine_import;
pub mod sys_health;
pub mod telemetry;
pub mod thumb_io;

use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);
static DIAG_SEQ: AtomicU64 = AtomicU64::new(0);
static HOTKEY_OK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_hotkey_registered_ok(ok: bool) {
    HOTKEY_OK.store(ok, Ordering::Relaxed);
    DIAG_SEQ.fetch_add(1, Ordering::Relaxed);
}

pub fn hotkey_registered_ok() -> bool {
    HOTKEY_OK.load(Ordering::Relaxed)
}
static DIAG_LOGS: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
static DIAG_LOG_PATH: OnceLock<PathBuf> = OnceLock::new();
static DIAG_FILE_LOCK: Mutex<()> = Mutex::new(());
const MAX_DIAG_LOGS: usize = 40;
const MAX_DIAG_LOG_BYTES: u64 = 2 * 1024 * 1024;
const MAX_DIAG_LOG_ROTATIONS: usize = 3;

const REDACT_KEYS: &[&str] = &[
    "client_secret",
    "refresh_token",
    "access_token",
    "token",
    "key",
    "code",
];

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'+' | b'/' | b'=')
}

/// Redacts Bearer tokens and sensitive key/value secrets before storing in RAM or disk (P20).
pub fn redact_diagnostic_secrets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // 1. "Bearer <token>" (case-insensitive)
        if i + 7 <= bytes.len()
            && bytes[i..i + 7].eq_ignore_ascii_case(b"bearer ")
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
        {
            out.push_str(&input[i..i + 7]);
            i += 7;
            while i < bytes.len() && bytes[i] == b' ' {
                out.push(' ');
                i += 1;
            }
            let start = i;
            while i < bytes.len() && is_token_char(bytes[i]) {
                i += 1;
            }
            if i > start {
                out.push_str("[REDACTED]");
            }
            continue;
        }
        // 2. key=value, key: value, or "key":"value"
        let mut matched_key = false;
        for &kw in REDACT_KEYS {
            let klen = kw.len();
            if i + klen < bytes.len()
                && bytes[i..i + klen].eq_ignore_ascii_case(kw.as_bytes())
                && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_')
            {
                let mut j = i + klen;
                let mut had_quote = false;
                if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    had_quote = true;
                    j += 1;
                }
                while j < bytes.len() && bytes[j] == b' ' {
                    j += 1;
                }
                if j < bytes.len() && (bytes[j] == b'=' || bytes[j] == b':') {
                    j += 1;
                    while j < bytes.len() && bytes[j] == b' ' {
                        j += 1;
                    }
                    let val_quote = if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                        let q = bytes[j];
                        j += 1;
                        Some(q)
                    } else {
                        None
                    };
                    let val_start = j;
                    if let Some(q) = val_quote {
                        while j < bytes.len() && bytes[j] != q {
                            j += 1;
                        }
                    } else {
                        while j < bytes.len() && is_token_char(bytes[j]) {
                            j += 1;
                        }
                    }
                    if j > val_start || had_quote {
                        out.push_str(&input[i..val_start]);
                        out.push_str("[REDACTED]");
                        if val_quote.is_some() && j < bytes.len() {
                            out.push(bytes[j] as char);
                            j += 1;
                        }
                        i = j;
                        matched_key = true;
                        break;
                    }
                }
            }
        }
        if matched_key {
            continue;
        }
        if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

pub fn init_diagnostic_log(path: &Path) {
    let _ = DIAG_LOG_PATH.set(path.to_path_buf());
}

pub fn diagnostic_seq() -> u64 {
    DIAG_SEQ.load(Ordering::Relaxed)
}

fn rotated_log_path(path: &Path, idx: usize) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(format!(".{idx}"));
    PathBuf::from(os)
}

pub(crate) fn append_rotating_log(path: &Path, entry: &str, max_bytes: u64) {
    let _guard = DIAG_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len().saturating_add(entry.len() as u64 + 1) > max_bytes {
            let oldest = rotated_log_path(path, MAX_DIAG_LOG_ROTATIONS);
            let _ = std::fs::remove_file(&oldest);
            for idx in (1..MAX_DIAG_LOG_ROTATIONS).rev() {
                let src = rotated_log_path(path, idx);
                let dst = rotated_log_path(path, idx + 1);
                if src.exists() {
                    let _ = std::fs::rename(&src, &dst);
                }
            }
            let backup1 = rotated_log_path(path, 1);
            let _ = std::fs::remove_file(&backup1);
            let _ = std::fs::rename(path, &backup1);
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{entry}");
    }
}

pub fn record_diagnostic(area: &str, msg: &str) {
    let logs = DIAG_LOGS.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_DIAG_LOGS)));
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let redacted = redact_diagnostic_secrets(msg.trim());
    let clean: String = redacted.chars().take(240).collect();
    let entry = format!("[{secs}] [{area}] {clean}");
    {
        let mut g = logs.lock().unwrap_or_else(|e| e.into_inner());
        if g.len() >= MAX_DIAG_LOGS {
            g.pop_front();
        }
        g.push_back(entry.clone());
    }
    DIAG_SEQ.fetch_add(1, Ordering::Relaxed);
    if let Some(path) = DIAG_LOG_PATH.get() {
        append_rotating_log(path, &entry, MAX_DIAG_LOG_BYTES);
    }
}

pub fn diagnostic_logs() -> Vec<String> {
    let Some(logs) = DIAG_LOGS.get() else {
        return Vec::new();
    };
    logs.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
}

/// Normalizes a locale tag to one of `zh` | `en` | `vi` (default).
pub fn normalize_lang(lang: &str) -> &'static str {
    let l = lang.to_ascii_lowercase();
    if l.starts_with("zh") {
        "zh"
    } else if l.starts_with("en") {
        "en"
    } else {
        "vi"
    }
}

pub fn safe_ark_key(key: &str) -> String {
    let cleaned: String = key
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." || cleaned.contains("..") {
        cleaned.replace('.', "_")
    } else {
        cleaned
    }
}

pub fn read_json_value(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null)
}

pub fn write_json_atomic(path: &Path, data: &Value, pretty: bool) -> bool {
    if let Some(parent) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            record_diagnostic("persist", &format!("create_dir_all {} failed: {e}", parent.display()));
        }
    }
    let res = if pretty {
        serde_json::to_string_pretty(data)
    } else {
        serde_json::to_string(data)
    };
    let txt = match res {
        Ok(s) => s,
        Err(e) => {
            record_diagnostic("persist", &format!("serialize {} failed: {e}", path.display()));
            return false;
        }
    };
    match write_bytes_atomic(path, txt.as_bytes()) {
        Ok(()) => true,
        Err(e) => {
            record_diagnostic("persist", &format!("atomic write {} failed: {e}", path.display()));
            false
        }
    }
}

/// Durable atomic write: tmp file -> write_all -> sync_all -> rename with retry backoff.
pub(crate) fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    const BACKOFF_MS: [u64; 4] = [10, 20, 40, 80];
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
    let tmp = path.with_file_name(format!("{file_name}.{}.{seq}.tmp", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write tmp {} failed: {e}", tmp.display()));
    }
    let mut last_err = None;
    for (attempt, delay) in BACKOFF_MS.iter().enumerate() {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt + 1 < BACKOFF_MS.len() {
                    std::thread::sleep(std::time::Duration::from_millis(*delay));
                }
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    Err(format!(
        "rename {} -> {} failed after {} attempts: {}",
        tmp.display(),
        path.display(),
        BACKOFF_MS.len(),
        last_err.map(|e| e.to_string()).unwrap_or_default()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_json_roundtrip_atomic() {
        let dir = std::env::temp_dir().join(format!("rust_pet_core_test_{}", std::process::id()));
        let p = dir.join("sample.json");
        assert!(write_json_atomic(&p, &json!({ "ok": true, "n": 7 }), false));
        let v = read_json_value(&p);
        assert_eq!(v.get("ok").and_then(|x| x.as_bool()), Some(true));
        assert_eq!(v.get("n").and_then(|x| x.as_u64()), Some(7));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_safe_ark_key_blocks_traversal() {
        assert_ne!(safe_ark_key("."), ".");
        assert_ne!(safe_ark_key(".."), "..");
        assert!(!safe_ark_key("a..b").contains(".."));
        assert_eq!(safe_ark_key("amiya.skel"), "amiya.skel");
    }

    #[test]
    fn test_diagnostic_ring_buffer_caps_at_max() {
        let seq_before = diagnostic_seq();
        for i in 0..(MAX_DIAG_LOGS + 10) {
            record_diagnostic("test", &format!("diag_{i}"));
        }
        let logs = diagnostic_logs();
        assert!(logs.len() <= MAX_DIAG_LOGS);
        assert!(logs.last().is_some_and(|s| s.contains("diag_49")));
        assert!(diagnostic_seq() >= seq_before + (MAX_DIAG_LOGS + 10) as u64);
    }

    #[test]
    fn test_diagnostic_log_rotation() {
        let dir = std::env::temp_dir().join(format!("rust_pet_diag_rot_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let log_path = dir.join("diagnostics.log");
        let bak_path = dir.join("diagnostics.log.1");
        for i in 0..8 {
            append_rotating_log(&log_path, &format!("[1] [t] line_padding_{i}_0123456789abcdef"), 128);
        }
        assert!(log_path.exists());
        assert!(bak_path.exists());
        let cur_len = std::fs::metadata(&log_path).map(|m| m.len()).unwrap_or(999);
        assert!(cur_len <= 128);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
