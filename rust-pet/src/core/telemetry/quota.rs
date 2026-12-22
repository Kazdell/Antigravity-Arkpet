//! `agy usage --json` quota collector (run on its own thread; may take several seconds).

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::transcript::parse_iso8601_ms;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const USAGE_DEADLINE: Duration = Duration::from_secs(12);

#[derive(Debug, Clone, Default)]
pub struct QuotaBucketRaw {
    pub id: String,
    pub group: String,
    pub name: String,
    pub window: String,
    pub percent: f32,
    pub reset_ms: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct QuotaSnapshot {
    pub buckets: Vec<QuotaBucketRaw>,
}

pub fn format_countdown(reset_ms: Option<i64>, now_ms: i64, lang: &str) -> String {
    let Some(reset) = reset_ms else { return String::new() };
    let diff = reset - now_ms;
    if diff <= 0 {
        return match lang {
            "zh" => "即将重置",
            "en" => "soon",
            _ => "sắp reset",
        }
        .to_string();
    }
    let total_min = diff / 60_000;
    let (days, hours, mins) = (total_min / 1440, (total_min % 1440) / 60, total_min % 60);
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{}m", mins.max(1))
    }
}

pub fn parse_usage_json(v: &Value) -> Option<QuotaSnapshot> {
    let groups = v.pointer("/command/data/groups")?.as_array()?;
    let mut snap = QuotaSnapshot::default();
    for g in groups {
        let gname = g.get("name").and_then(|x| x.as_str()).unwrap_or("Models").to_string();
        for b in g.get("buckets").and_then(|x| x.as_array()).into_iter().flatten() {
            if b.get("disabled").and_then(|x| x.as_bool()).unwrap_or(false) {
                continue;
            }
            let Some(frac) = b.get("remaining_fraction").and_then(|x| x.as_f64()) else { continue };
            let window = match b.get("window").and_then(|x| x.as_str()).unwrap_or("") {
                "5h" => "5H".to_string(),
                "weekly" => "7D".to_string(),
                other => other.to_ascii_uppercase(),
            };
            snap.buckets.push(QuotaBucketRaw {
                id: b.get("id").and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase(),
                group: gname.clone(),
                name: b.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                window,
                percent: (frac.clamp(0.0, 1.0) * 100.0).round() as f32,
                reset_ms: b.get("reset_time").and_then(|x| x.as_str()).and_then(parse_iso8601_ms),
            });
        }
    }
    (!snap.buckets.is_empty()).then_some(snap)
}

/// Runs `agy usage --json` with a hard deadline, aborting early if `stop` is set.
pub fn fetch_quota_interruptible(stop: &std::sync::atomic::AtomicBool) -> Option<QuotaSnapshot> {
    let exe = crate::platform::sys::find_agy_executable()?;
    let mut child = Command::new(exe)
        .args(["usage", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    let _job = crate::platform::sys::attach_child_kill_on_close(&child);
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = stdout.by_ref().take(512 * 1024).read_to_string(&mut buf);
        buf
    });
    let start = Instant::now();
    loop {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < USAGE_DEADLINE => std::thread::sleep(Duration::from_millis(80)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    let raw = reader.join().ok()?;
    parse_usage_json(&serde_json::from_str::<Value>(raw.trim()).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_usage_and_countdown() {
        let v: Value = serde_json::from_str(
            r#"{"command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-5h","name":"Five","window":"5h","remaining_fraction":0.85,"reset_time":"2026-12-18T10:48:53Z"}]}]}}}"#,
        )
        .unwrap();
        let s = parse_usage_json(&v).unwrap();
        assert_eq!(s.buckets[0].window, "5H");
        assert_eq!(s.buckets[0].percent, 85.0);
        let reset = s.buckets[0].reset_ms;
        assert_eq!(format_countdown(reset, reset.unwrap() - 150 * 60_000, "vi"), "2h 30m");
        assert_eq!(format_countdown(reset, reset.unwrap() + 1, "en"), "soon");
    }
}
