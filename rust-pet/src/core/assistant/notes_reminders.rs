//! Local time conversion & flexible Vietnamese/English reminder parsing + Notes/Reminders store ops.

use std::cmp::Ordering;

use serde_json::{json, Value};

use super::{now_epoch_f64, AssistantStore, MAX_NOTES, MAX_REMINDERS};

#[cfg(windows)]
mod local_time {
    #[repr(C)]
    #[derive(Default, Copy, Clone)]
    struct Tm {
        tm_sec: i32, tm_min: i32, tm_hour: i32,
        tm_mday: i32, tm_mon: i32, tm_year: i32,
        tm_wday: i32, tm_yday: i32, tm_isdst: i32,
    }

    extern "C" {
        fn _localtime64_s(tm: *mut Tm, time: *const i64) -> i32;
        fn _mktime64(tm: *mut Tm) -> i64;
    }

    pub(super) fn local_hhmm_to_epoch(now_epoch: f64, hour: i32, min: i32) -> Option<f64> {
        let now_i = now_epoch as i64;
        let mut tm = Tm::default();
        // Safety: both pointers are valid stack locals.
        if unsafe { _localtime64_s(&mut tm, &now_i) } != 0 { return None; }
        tm.tm_hour = hour;
        tm.tm_min = min;
        tm.tm_sec = 0;
        tm.tm_isdst = -1;
        let mut target = unsafe { _mktime64(&mut tm) };
        if target < 0 { return None; }
        if (target as f64) <= now_epoch + 5.0 {
            tm.tm_mday += 1;
            tm.tm_isdst = -1;
            let next_day = unsafe { _mktime64(&mut tm) };
            if next_day >= 0 { target = next_day; }
        }
        Some(target as f64)
    }

    pub(super) fn local_ymd_hms_to_epoch(y: i32, m: i32, d: i32, h: i32, min: i32, sec: i32) -> Option<f64> {
        let mut tm = Tm {
            tm_sec: sec, tm_min: min, tm_hour: h,
            tm_mday: d, tm_mon: m - 1, tm_year: y - 1900,
            tm_wday: 0, tm_yday: 0, tm_isdst: -1,
        };
        let ts = unsafe { _mktime64(&mut tm) };
        if ts < 0 { None } else { Some(ts as f64) }
    }

    pub fn format_epoch_hm_dm(epoch: f64) -> String {
        let t = epoch as i64;
        let mut tm = Tm::default();
        if unsafe { _localtime64_s(&mut tm, &t) } == 0 {
            format!("{:02}:{:02} {:02}/{:02}", tm.tm_hour, tm.tm_min, tm.tm_mday, tm.tm_mon + 1)
        } else {
            format!("{}", t)
        }
    }

    pub fn format_epoch_ymd_hm(epoch: f64) -> String {
        let t = epoch as i64;
        let mut tm = Tm::default();
        if unsafe { _localtime64_s(&mut tm, &t) } == 0 {
            format!("{:04}-{:02}-{:02} {:02}:{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min)
        } else {
            format!("{}", t)
        }
    }
}

#[cfg(not(windows))]
mod local_time {
    pub(super) fn local_hhmm_to_epoch(now_epoch: f64, hour: i32, min: i32) -> Option<f64> {
        let day_sec = 86400i64;
        let now_i = now_epoch as i64;
        let mut target = (now_i - now_i.rem_euclid(day_sec)) + (hour as i64) * 3600 + (min as i64) * 60;
        if (target as f64) <= now_epoch + 5.0 { target += day_sec; }
        Some(target as f64)
    }

    fn local_ymd_hms_to_epoch(year: i32, month: i32, day: i32, hour: i32, min: i32, sec: i32) -> Option<f64> {
        let y = year as i64 - if month <= 2 { 1 } else { 0 };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let m = month as i64;
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + (day as i64) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146097 + doe - 719468;
        Some((days * 86400 + (hour as i64) * 3600 + (min as i64) * 60 + (sec as i64)) as f64)
    }

    pub fn format_epoch_hm_dm(epoch: f64) -> String { format!("{:.0}", epoch) }
    pub fn format_epoch_ymd_hm(epoch: f64) -> String { format!("{:.0}", epoch) }
}

pub use local_time::{format_epoch_hm_dm, format_epoch_ymd_hm};

/// Parses flexible Vietnamese/English reminder specs into `Some((due_epoch, remaining_text))`:
/// - Relative: `15m uống nước`, `15p họp nhóm`, `2h review PR`, `30s test`, `1d backup`
/// - Plain minutes: `20 nghỉ mắt`
/// - Clock time: `18:30 đi tập gym` (today, or tomorrow if already passed)
/// - ISO datetime: `2026-12-11 19:30` or `2026-12-11T19:30:00`
pub(super) fn parse_reminder_spec(spec: &str, now_epoch: f64) -> Option<(f64, String)> {
    let raw = spec.trim();
    if raw.is_empty() { return None; }

    if let Some((due, rem)) = parse_iso_datetime_prefix(raw) {
        let title = if rem.is_empty() { "Nhắc nhở".to_string() } else { rem };
        return Some((due, title));
    }

    let mut split = raw.splitn(2, char::is_whitespace);
    let token = split.next().unwrap_or("").trim().to_ascii_lowercase();
    let rest = split.next().unwrap_or("").trim();
    let title = if rest.is_empty() { "Nhắc nhở".to_string() } else { rest.to_string() };

    if let Some(due) = parse_relative_token(&token, now_epoch) {
        return Some((due, title));
    }
    if let Some(due) = parse_clock_token(&token, now_epoch) {
        return Some((due, title));
    }
    if !token.is_empty() && token.bytes().all(|b| b.is_ascii_digit()) {
        if let Ok(mins) = token.parse::<i64>() {
            return Some((now_epoch + (mins.clamp(1, 10080) as f64) * 60.0, title));
        }
    }
    None
}

fn parse_relative_token(token: &str, now_epoch: f64) -> Option<f64> {
    let idx = token.find(|c: char| !c.is_ascii_digit() && c != '.')?;
    if idx == 0 { return None; }
    let (num_str, unit) = token.split_at(idx);
    let val = num_str.parse::<f64>().ok()?;
    if !val.is_finite() || val <= 0.0 { return None; }
    let mult = match unit {
        "s" | "sec" | "giay" => 1.0,
        "m" | "min" | "p" | "phut" => 60.0,
        "h" | "hr" | "gio" => 3600.0,
        "d" | "ngay" => 86400.0,
        _ => return None,
    };
    Some(now_epoch + (val * mult).clamp(10.0, 30.0 * 86400.0))
}

fn parse_clock_token(token: &str, now_epoch: f64) -> Option<f64> {
    let (hh_s, mm_s) = token.split_once(':')?;
    if hh_s.is_empty() || hh_s.len() > 2 || mm_s.len() != 2
        || !hh_s.bytes().all(|b| b.is_ascii_digit())
        || !mm_s.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let (hh, mm) = (hh_s.parse::<i32>().ok()?, mm_s.parse::<i32>().ok()?);
    if !(0..=23).contains(&hh) || !(0..=59).contains(&mm) { return None; }
    local_time::local_hhmm_to_epoch(now_epoch, hh, mm)
}

fn parse_iso_datetime_prefix(raw: &str) -> Option<(f64, String)> {
    let bytes = raw.as_bytes();
    if bytes.len() < 16 || bytes[4] != b'-' || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't' | b' ') || bytes[13] != b':'
    {
        return None;
    }
    let year: i32 = raw[0..4].parse().ok()?;
    let month: i32 = raw[5..7].parse().ok()?;
    let day: i32 = raw[8..10].parse().ok()?;
    let hour: i32 = raw[11..13].parse().ok()?;
    let min: i32 = raw[14..16].parse().ok()?;
    if !(1970..=2100).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour) || !(0..=59).contains(&min)
    {
        return None;
    }
    let (mut consumed, mut sec) = (16, 0i32);
    if bytes.len() >= 19 && bytes[16] == b':' {
        if let Ok(s) = raw[17..19].parse::<i32>() {
            if (0..=59).contains(&s) { sec = s; consumed = 19; }
        }
    }
    if bytes.get(consumed).copied() == Some(b'Z') { consumed += 1; }
    if consumed < bytes.len() && !bytes[consumed].is_ascii_whitespace() { return None; }
    let epoch = local_time::local_ymd_hms_to_epoch(year, month, day, hour, min, sec)?;
    Some((epoch, raw[consumed..].trim().to_string()))
}

pub fn parse_iso_timestamp(iso: &str) -> Option<f64> {
    parse_iso_datetime_prefix(iso.trim()).map(|(ts, _)| ts)
}

fn val_str<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("")
}

fn val_f64(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(|x| x.as_f64()).unwrap_or(0.0)
}

impl AssistantStore {
    fn sanitize_note_text(text: &str) -> Result<String, String> {
        let trimmed: String = text.trim().chars().take(2000).collect();
        if trimmed.is_empty() {
            return Err("Note text cannot be empty".to_string());
        }
        Ok(trimmed)
    }

    fn sanitize_note_tag(tag: &str) -> String {
        let clean: String = tag
            .chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' '))
            .collect::<String>()
            .trim()
            .chars()
            .take(24)
            .collect();
        if clean.is_empty() { "general".to_string() } else { clean }
    }

    fn build_note_entry(text: String, tag: String, pinned: bool, now: f64) -> Value {
        json!({
            "id": super::new_id("note"),
            "text": text,
            "tag": tag,
            "pinned": pinned,
            "createdAt": now,
            "updatedAt": now,
        })
    }

    fn insert_front_capped(list: &mut Vec<Value>, entry: Value, cap: usize) {
        list.insert(0, entry);
        list.truncate(cap);
    }

    pub fn add_note(&self, text: &str) -> Result<Value, String> {
        self.add_note_with_options(text, "general", false)
    }

    pub fn add_note_with_options(&self, text: &str, tag: &str, pinned: bool) -> Result<Value, String> {
        let trimmed = Self::sanitize_note_text(text)?;
        let final_tag = Self::sanitize_note_tag(tag);
        let note = Self::build_note_entry(trimmed, final_tag, pinned, now_epoch_f64());
        self.mutate_and_save(|guard| {
            let Some(notes) = super::ensure_array_mut(&mut guard.data, "notes") else {
                return ((), false);
            };
            Self::insert_front_capped(notes, note.clone(), MAX_NOTES);
            ((), true)
        });
        Ok(note)
    }

    pub fn delete_note(&self, note_id: &str) -> bool {
        let nid = note_id.trim();
        self.mutate_and_save(|guard| {
            let Some(notes) = guard.data.get_mut("notes").and_then(|v| v.as_array_mut()) else {
                return (false, false);
            };
            let before = notes.len();
            notes.retain(|n| n.get("id").and_then(|v| v.as_str()) != Some(nid));
            let changed = notes.len() != before;
            (changed, changed)
        })
    }

    pub fn toggle_pin_note(&self, note_id: &str) -> Option<Value> {
        let nid = note_id.trim();
        let now = now_epoch_f64();
        self.mutate_and_save(|guard| {
            let mut updated = None;
            if let Some(notes) = guard.data.get_mut("notes").and_then(|v| v.as_array_mut()) {
                for n in notes.iter_mut() {
                    if n.get("id").and_then(|v| v.as_str()) == Some(nid) {
                        let cur = n.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false);
                        n["pinned"] = Value::Bool(!cur);
                        n["updatedAt"] = json!(now);
                        updated = Some(n.clone());
                        break;
                    }
                }
            }
            let dirty = updated.is_some();
            (updated, dirty)
        })
    }

    pub fn list_notes(&self, limit: usize) -> Vec<Value> {
        self.list_notes_filtered("", "", limit)
    }

    pub fn list_notes_filtered(&self, query: &str, tag: &str, limit: usize) -> Vec<Value> {
        let q = query.trim().to_ascii_lowercase();
        let tg = tag.trim().to_ascii_lowercase();
        let cap = limit.clamp(1, MAX_NOTES);
        let guard = self.lock_inner();
        let mut items: Vec<Value> = guard.data.get("notes").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        if !q.is_empty() {
            items.retain(|n| val_str(n, "text").to_ascii_lowercase().contains(&q)
                || val_str(n, "tag").to_ascii_lowercase().contains(&q));
        }
        if !tg.is_empty() {
            items.retain(|n| val_str(n, "tag").to_ascii_lowercase() == tg);
        }
        items.sort_by(|a, b| {
            let pa = u8::from(!a.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false));
            let pb = u8::from(!b.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false));
            pa.cmp(&pb).then_with(|| val_f64(b, "updatedAt").partial_cmp(&val_f64(a, "updatedAt")).unwrap_or(Ordering::Equal))
        });
        items.truncate(cap);
        items
    }

    pub fn add_reminder(&self, text: &str, due_at: f64) -> Result<Value, String> {
        let clean_title: String = text.trim().chars().take(300).collect();
        if clean_title.is_empty() { return Err("Reminder title cannot be empty".to_string()); }
        let now = now_epoch_f64();
        let rem = json!({
            "id": super::new_id("rem"), "title": clean_title, "text": clean_title,
            "dueAt": due_at, "status": "pending", "triggered": false, "createdAt": now,
        });
        self.mutate_and_save(|guard| {
            let Some(rems) = super::ensure_array_mut(&mut guard.data, "reminders") else {
                return ((), false);
            };
            rems.push(rem.clone());
            if rems.len() > MAX_REMINDERS {
                rems.sort_by(|a, b| {
                    let sa = u8::from(val_str(a, "status") != "pending");
                    let sb = u8::from(val_str(b, "status") != "pending");
                    sa.cmp(&sb).then_with(|| val_f64(b, "createdAt").partial_cmp(&val_f64(a, "createdAt")).unwrap_or(Ordering::Equal))
                });
                rems.truncate(MAX_REMINDERS);
            }
            ((), true)
        });
        Ok(rem)
    }

    pub fn add_reminder_from_spec(&self, spec: &str) -> Result<Value, String> {
        let (due_at, title) = parse_reminder_spec(spec, now_epoch_f64())
            .ok_or_else(|| "Could not parse reminder spec".to_string())?;
        self.add_reminder(&title, due_at)
    }

    fn apply_reminder_completion(rem: &mut Value, done: bool, now: f64) {
        if done {
            rem["status"] = Value::String("done".into());
            rem["completedAt"] = json!(now);
        } else {
            rem["status"] = Value::String("pending".into());
            rem["triggered"] = Value::Bool(false);
            if let Some(obj) = rem.as_object_mut() { obj.remove("completedAt"); }
        }
    }

    pub fn complete_reminder(&self, rem_id: &str, done: bool) -> bool {
        let rid = rem_id.trim();
        let now = now_epoch_f64();
        self.mutate_and_save(|guard| {
            let Some(rems) = guard.data.get_mut("reminders").and_then(|v| v.as_array_mut()) else {
                return (false, false);
            };
            let Some(rem) = rems.iter_mut().find(|r| r.get("id").and_then(|v| v.as_str()) == Some(rid)) else {
                return (false, false);
            };
            Self::apply_reminder_completion(rem, done, now);
            (true, true)
        })
    }

    pub fn delete_reminder(&self, rem_id: &str) -> bool {
        let rid = rem_id.trim();
        self.mutate_and_save(|guard| {
            let Some(rems) = guard.data.get_mut("reminders").and_then(|v| v.as_array_mut()) else {
                return (false, false);
            };
            let before = rems.len();
            rems.retain(|r| r.get("id").and_then(|v| v.as_str()) != Some(rid));
            let changed = rems.len() != before;
            (changed, changed)
        })
    }

    pub fn list_reminders(&self, include_done: bool, limit: usize) -> Vec<Value> {
        let cap = limit.clamp(1, MAX_REMINDERS);
        let guard = self.lock_inner();
        let mut items: Vec<Value> = guard.data.get("reminders").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        if !include_done {
            items.retain(|r| val_str(r, "status") != "done");
        }
        items.sort_by(|a, b| {
            let pa = u8::from(val_str(a, "status") != "pending");
            let pb = u8::from(val_str(b, "status") != "pending");
            pa.cmp(&pb).then_with(|| val_f64(a, "dueAt").partial_cmp(&val_f64(b, "dueAt")).unwrap_or(Ordering::Equal))
        });
        items.truncate(cap);
        items
    }

    pub fn pending_count(&self) -> usize {
        let guard = self.lock_inner();
        guard.data.get("reminders").and_then(|v| v.as_array()).map(|rems| {
            rems.iter().filter(|r| matches!(val_str(r, "status"), "pending" | "fired")).count()
        }).unwrap_or(0)
    }

    pub fn pop_due_reminders(&self) -> Vec<(String, String)> {
        let now = now_epoch_f64();
        self.mutate_and_save(|guard| {
            let (mut due, mut dirty) = (Vec::new(), false);
            if let Some(rems) = guard.data.get_mut("reminders").and_then(|v| v.as_array_mut()) {
                for r in rems.iter_mut() {
                    let status = val_str(r, "status");
                    let triggered = r.get("triggered").and_then(|v| v.as_bool()).unwrap_or(false);
                    let due_at = r.get("dueAt").and_then(|v| v.as_f64()).unwrap_or(f64::MAX);
                    if status == "pending" && !triggered && due_at <= now {
                        r["status"] = Value::String("fired".into());
                        r["triggered"] = Value::Bool(true);
                        r["firedAt"] = json!(now);
                        let id = val_str(r, "id").to_string();
                        let text = r.get("title").or_else(|| r.get("text"))
                            .and_then(|v| v.as_str()).unwrap_or("").to_string();
                        due.push((id, text));
                        dirty = true;
                    }
                }
            }
            (due, dirty)
        })
    }
}
