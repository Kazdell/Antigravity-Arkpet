//! HKCU\...\Run startup listing and StartupApproved\Run 12-byte toggle (Wave 10B).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegEnumValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_BINARY, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE,
    REG_SZ,
};

use crate::platform::gfx::wide_null;

const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const STARTUP_APPROVED_SUBKEY: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StartupEntry {
    pub name: String,
    pub command: String,
    pub exe_path: String,
    pub enabled: bool,
    pub source: String,
}

/// Windows Task Manager StartupApproved\Run 12-byte rule (QA P2-2):
/// even first byte (0x02, 0x06, ...) = enabled; odd (0x03, ...) = disabled.
pub(crate) fn decode_startup_approved(bytes: &[u8]) -> bool {
    bytes.first().is_none_or(|b| b % 2 == 0)
}

/// Encodes a 12-byte StartupApproved\Run binary flag.
pub(crate) fn encode_startup_approved(enabled: bool, filetime: u64) -> [u8; 12] {
    let mut out = [0u8; 12];
    if enabled {
        out[0] = 0x02;
    } else {
        out[0] = 0x03;
        out[4..12].copy_from_slice(&filetime.to_le_bytes());
    }
    out
}

fn current_windows_filetime() -> u64 {
    const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
    let unix_100ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_nanos() as u64
        / 100;
    unix_100ns.saturating_add(EPOCH_DIFF_100NS)
}

fn read_startup_approved_flag(name: &str) -> bool {
    unsafe {
        let sub = wide_null(STARTUP_APPROVED_SUBKEY);
        let val = wide_null(name);
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return true;
        }
        let mut buf = [0u8; 32];
        let mut sz = buf.len() as u32;
        let rc = RegQueryValueExW(
            hkey,
            val.as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            &mut sz,
        );
        RegCloseKey(hkey);
        if rc != 0 || sz == 0 {
            return true;
        }
        decode_startup_approved(&buf[..(sz as usize).min(buf.len())])
    }
}

pub(crate) fn extract_exe_display(cmd: &str) -> String {
    let s = cmd.trim();
    if let Some(rest) = s.strip_prefix('"') {
        if let Some(exe) = rest.split('"').next() {
            return exe.trim().to_string();
        }
    }
    let lower = s.to_ascii_lowercase();
    if let Some(pos) = lower.find(".exe") {
        let end = pos + 4;
        let at_boundary = s.as_bytes().get(end).is_none_or(|b| b.is_ascii_whitespace() || *b == b'"');
        if at_boundary {
            return s[..end].trim().to_string();
        }
    }
    s.split_whitespace().next().unwrap_or("").to_string()
}

#[link(name = "kernel32")]
extern "system" {
    fn ExpandEnvironmentStringsW(lpsrc: *const u16, lpdst: *mut u16, nsize: u32) -> u32;
}

fn expand_env_string(raw: &str) -> String {
    if !raw.contains('%') {
        return raw.to_string();
    }
    let src = wide_null(raw);
    unsafe {
        let needed = ExpandEnvironmentStringsW(src.as_ptr(), std::ptr::null_mut(), 0);
        if needed == 0 {
            return raw.to_string();
        }
        let mut buf = vec![0u16; needed as usize];
        let written = ExpandEnvironmentStringsW(src.as_ptr(), buf.as_mut_ptr(), needed);
        if written == 0 {
            return raw.to_string();
        }
        let len = (written as usize).saturating_sub(1).min(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }
}

/// Lists HKCU\...\Run entries merged with StartupApproved\Run enabled status.
pub fn list_hkcu_startup_entries() -> Vec<StartupEntry> {
    let mut entries = Vec::new();
    unsafe {
        let sub = wide_null(RUN_SUBKEY);
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return entries;
        }
        let mut idx = 0u32;
        let mut name_buf = vec![0u16; 260];
        let mut data_buf = vec![0u8; 2048];
        loop {
            let mut name_len = name_buf.len() as u32;
            let mut data_len = data_buf.len() as u32;
            let mut val_type = 0u32;
            let mut rc = RegEnumValueW(
                hkey,
                idx,
                name_buf.as_mut_ptr(),
                &mut name_len,
                std::ptr::null_mut(),
                &mut val_type,
                data_buf.as_mut_ptr(),
                &mut data_len,
            );
            if rc == ERROR_MORE_DATA {
                if (name_len as usize) >= name_buf.len() {
                    name_buf.resize((name_len as usize).saturating_add(1), 0);
                }
                if (data_len as usize) > data_buf.len() {
                    data_buf.resize(data_len as usize, 0);
                } else {
                    data_buf.resize(data_buf.len().saturating_mul(2).min(65_536), 0);
                }
                name_len = name_buf.len() as u32;
                data_len = data_buf.len() as u32;
                rc = RegEnumValueW(
                    hkey,
                    idx,
                    name_buf.as_mut_ptr(),
                    &mut name_len,
                    std::ptr::null_mut(),
                    &mut val_type,
                    data_buf.as_mut_ptr(),
                    &mut data_len,
                );
            }
            idx += 1;
            if rc == ERROR_NO_MORE_ITEMS {
                break;
            }
            if rc != 0 || (val_type != REG_SZ && val_type != REG_EXPAND_SZ) {
                continue;
            }
            let name = String::from_utf16_lossy(&name_buf[..name_len as usize])
                .trim()
                .to_string();
            if name.is_empty() {
                continue;
            }
            let u16_count = (data_len as usize) / 2;
            let mut wide = Vec::with_capacity(u16_count);
            for chunk in data_buf[..u16_count * 2].as_chunks::<2>().0 {
                let ch = u16::from_le_bytes(*chunk);
                if ch == 0 {
                    break;
                }
                wide.push(ch);
            }
            let raw_cmd = String::from_utf16_lossy(&wide).trim().to_string();
            let command = if val_type == REG_EXPAND_SZ {
                expand_env_string(&raw_cmd)
            } else {
                raw_cmd
            };
            let exe_path = extract_exe_display(&command);
            let enabled = read_startup_approved_flag(&name);
            entries.push(StartupEntry {
                name,
                command,
                exe_path,
                enabled,
                source: "HKCU\\Run".into(),
            });
        }
        RegCloseKey(hkey);
    }
    entries.sort_by_key(|a| a.name.to_ascii_lowercase());
    entries
}

/// Toggles an HKCU\...\Run entry via StartupApproved\Run (never deletes the Run value).
pub fn set_hkcu_startup_enabled(name: &str, enabled: bool) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Empty startup entry name".into());
    }
    let payload = encode_startup_approved(enabled, current_windows_filetime());
    unsafe {
        let sub = wide_null(STARTUP_APPROVED_SUBKEY);
        let val = wide_null(trimmed);
        let mut hkey: HKEY = std::ptr::null_mut();
        let rc = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            sub.as_ptr(),
            0,
            std::ptr::null_mut(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        );
        if rc != 0 {
            return Err(format!("RegCreateKeyExW failed ({rc})"));
        }
        let wrc = RegSetValueExW(
            hkey,
            val.as_ptr(),
            0,
            REG_BINARY,
            payload.as_ptr(),
            payload.len() as u32,
        );
        RegCloseKey(hkey);
        if wrc != 0 {
            return Err(format!("RegSetValueExW failed ({wrc})"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_startup_approved_12byte_encode_decode() {
        assert!(decode_startup_approved(&[]));
        assert!(decode_startup_approved(&[0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(decode_startup_approved(&[0x06, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(!decode_startup_approved(&[0x03, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]));

        let en = encode_startup_approved(true, 999);
        assert_eq!(en, [0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert!(decode_startup_approved(&en));

        let dis = encode_startup_approved(false, 0x01DB_1234_5678_9ABC);
        assert_eq!(dis[0], 0x03);
        assert_eq!(&dis[4..12], &0x01DB_1234_5678_9ABCu64.to_le_bytes());
        assert!(!decode_startup_approved(&dis));

        assert_eq!(
            extract_exe_display("\"C:\\Program Files\\App\\app.exe\" --tray"),
            "C:\\Program Files\\App\\app.exe"
        );
        assert_eq!(
            extract_exe_display("C:\\Program Files\\App\\app.exe --minimized"),
            "C:\\Program Files\\App\\app.exe"
        );
    }

    #[test]
    fn test_b2_expand_env_string() {
        let plain = r"C:\Tools\app.exe";
        assert_eq!(expand_env_string(plain), plain);
        if let Ok(sys_root) = std::env::var("SystemRoot") {
            let expanded = expand_env_string(r"%SystemRoot%\notepad.exe");
            assert_eq!(expanded, format!(r"{sys_root}\notepad.exe"));
        }
    }
}
