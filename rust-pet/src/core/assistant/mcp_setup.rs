//! Safe local IDE MCP auto-setup (JSONC-aware merge, atomic write + .bak) & lightweight CLI.

use std::fs;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Map, Value};

use super::AssistantStore;

pub const MCP_SERVER_ENTRY_KEY: &str = "antigravity-pet-assistant";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdeTarget {
    Cursor,
    Claude,
    VsCode,
    Antigravity,
}

impl IdeTarget {
    pub const ALL: [Self; 4] = [Self::Cursor, Self::Claude, Self::VsCode, Self::Antigravity];

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cursor" => Some(Self::Cursor),
            "claude" | "claude-desktop" => Some(Self::Claude),
            "vscode" | "vs-code" | "code" => Some(Self::VsCode),
            "antigravity" | "agy" => Some(Self::Antigravity),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cursor => "cursor",
            Self::Claude => "claude",
            Self::VsCode => "vscode",
            Self::Antigravity => "antigravity",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Cursor => "Cursor",
            Self::Claude => "Claude Desktop",
            Self::VsCode => "VS Code",
            Self::Antigravity => "Antigravity IDE",
        }
    }

    pub const fn root_key(self) -> &'static str {
        match self {
            Self::VsCode => "servers",
            Self::Cursor | Self::Claude | Self::Antigravity => "mcpServers",
        }
    }

    pub fn config_path(self) -> Option<PathBuf> {
        let userprofile = std::env::var_os("USERPROFILE").map(PathBuf::from);
        let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
        match self {
            Self::Cursor => userprofile.map(|p| p.join(".cursor").join("mcp.json")),
            Self::Claude => appdata.map(|p| p.join("Claude").join("claude_desktop_config.json")),
            Self::VsCode => appdata.map(|p| p.join("Code").join("User").join("mcp.json")),
            Self::Antigravity => {
                userprofile.map(|p| p.join(".gemini").join("antigravity").join("mcp_config.json"))
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupMode {
    Stdio,
    RelayHttp,
}

impl SetupMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "stdio" | "local" => Some(Self::Stdio),
            "relay" | "http" | "remote" => Some(Self::RelayHttp),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::RelayHttp => "relay",
        }
    }
}

#[derive(Debug, Clone)]
pub struct IdeSetupPayload {
    pub app_root: PathBuf,
    pub mcp_url: String,
}

#[derive(Debug, Clone)]
pub struct IdeInstallResult {
    pub target: &'static str,
    pub path: String,
    pub backup_path: Option<String>,
    pub mode: &'static str,
}

#[derive(Debug, Clone)]
pub struct IdeDetectRow {
    #[allow(dead_code)]
    pub target: IdeTarget,
    pub id: &'static str,
    pub label: &'static str,
    pub config_path: String,
    pub detected: bool,
    pub installed: bool,
}

/// Strips JSONC `//` line comments, `/* ... */` block comments, and trailing commas outside strings.
pub fn strip_jsonc(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut no_comments = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    let mut in_str = false;
    let mut esc = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            no_comments.push(b);
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_str = true;
            no_comments.push(b);
            i += 1;
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            no_comments.push(b);
            i += 1;
        }
    }
    let mut out = Vec::with_capacity(no_comments.len());
    in_str = false;
    esc = false;
    let mut j = 0usize;
    while j < no_comments.len() {
        let b = no_comments[j];
        if in_str {
            out.push(b);
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            j += 1;
            continue;
        }
        if b == b'"' {
            in_str = true;
            out.push(b);
            j += 1;
        } else if b == b',' {
            let mut k = j + 1;
            while k < no_comments.len() && no_comments[k].is_ascii_whitespace() {
                k += 1;
            }
            if k < no_comments.len() && (no_comments[k] == b'}' || no_comments[k] == b']') {
                j += 1;
                continue;
            }
            out.push(b);
            j += 1;
        } else {
            out.push(b);
            j += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn build_server_entry(target: IdeTarget, mode: SetupMode, payload: &IdeSetupPayload) -> Value {
    let bridge = payload
        .app_root
        .join("app")
        .join("scripts")
        .join("mcp-stdio-bridge.mjs")
        .to_string_lossy()
        .into_owned();
    match (target, mode) {
        (IdeTarget::VsCode, SetupMode::Stdio) => {
            json!({ "type": "stdio", "command": "node", "args": [bridge] })
        }
        (IdeTarget::VsCode, SetupMode::RelayHttp) => {
            json!({ "type": "http", "url": payload.mcp_url })
        }
        (_, SetupMode::Stdio) => json!({ "command": "node", "args": [bridge] }),
        (_, SetupMode::RelayHttp) => json!({ "url": payload.mcp_url }),
    }
}

pub fn install_ide_config_at(
    path: &Path,
    target: IdeTarget,
    mode: SetupMode,
    payload: &IdeSetupPayload,
) -> Result<IdeInstallResult, String> {
    if mode == SetupMode::RelayHttp && payload.mcp_url.trim().is_empty() {
        return Err("Relay MCP URL is empty; enable ArkPet Relay first".into());
    }
    let mut backup_path = None;
    let mut root = if path.is_file() {
        let raw = fs::read_to_string(path).map_err(|e| format!("read failed: {e}"))?;
        let cleaned = strip_jsonc(&raw);
        let parsed: Value = if cleaned.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&cleaned)
                .map_err(|e| format!("invalid JSON/JSONC in {}: {e}", path.display()))?
        };
        if !parsed.is_object() {
            return Err(format!("root JSON in {} must be an object", path.display()));
        }
        let bak = PathBuf::from(format!("{}.bak", path.display()));
        fs::copy(path, &bak).map_err(|e| format!("backup failed: {e}"))?;
        backup_path = Some(bak.to_string_lossy().into_owned());
        parsed
    } else {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create dir failed: {e}"))?;
        }
        json!({})
    };

    let key = target.root_key();
    let Some(obj) = root.as_object_mut() else {
        return Err("root JSON is not an object".into());
    };
    if !obj.get(key).is_some_and(Value::is_object) {
        obj.insert(key.to_string(), Value::Object(Map::new()));
    }
    if let Some(servers) = obj.get_mut(key).and_then(Value::as_object_mut) {
        servers.insert(
            MCP_SERVER_ENTRY_KEY.to_string(),
            build_server_entry(target, mode, payload),
        );
    }

    if !crate::core::write_json_atomic(path, &root, true) {
        return Err(format!("atomic write failed for {}", path.display()));
    }
    Ok(IdeInstallResult {
        target: target.as_str(),
        path: path.to_string_lossy().into_owned(),
        backup_path,
        mode: mode.as_str(),
    })
}

pub fn install_ide_config(
    target: IdeTarget,
    mode: SetupMode,
    payload: &IdeSetupPayload,
) -> Result<IdeInstallResult, String> {
    let path = target
        .config_path()
        .ok_or_else(|| format!("cannot resolve config path for {}", target.display_name()))?;
    install_ide_config_at(&path, target, mode, payload)
}

pub fn detect_installed_ides() -> Vec<IdeDetectRow> {
    IdeTarget::ALL
        .iter()
        .map(|&target| {
            let path = target.config_path();
            let detected = path
                .as_ref()
                .and_then(|p| p.parent())
                .is_some_and(Path::is_dir);
            let installed = path
                .as_ref()
                .filter(|p| p.is_file())
                .and_then(|p| fs::read_to_string(p).ok())
                .and_then(|raw| serde_json::from_str::<Value>(&strip_jsonc(&raw)).ok())
                .and_then(|v| v.get(target.root_key())?.get(MCP_SERVER_ENTRY_KEY).cloned())
                .is_some();
            IdeDetectRow {
                target,
                id: target.as_str(),
                label: target.display_name(),
                config_path: path
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                detected,
                installed,
            }
        })
        .collect()
}

#[cfg(windows)]
fn attach_parent_console_if_no_pipe() {
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
        fn GetStdHandle(n_std_handle: u32) -> isize;
    }
    const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5;
    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    unsafe {
        let h = GetStdHandle(STD_OUTPUT_HANDLE);
        if h == 0 || h == -1 {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(not(windows))]
fn attach_parent_console_if_no_pipe() {}

fn parse_flag_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2)
        .find(|w| w[0] == flag)
        .map(|w| w[1].clone())
}

fn emit_cli_json(val: &Value, out_file: Option<&str>) {
    let text = serde_json::to_string_pretty(val).unwrap_or_else(|_| "{}".to_string());
    if let Some(path) = out_file {
        let _ = crate::core::write_json_atomic(Path::new(path), val, true);
    }
    println!("{text}");
}

pub fn run_mcp_cli(args: &[String], rt_dir: &Path, app_root: &Path) {
    attach_parent_console_if_no_pipe();
    let sub = args.get(2).map(String::as_str).unwrap_or("status");
    let out_file = parse_flag_value(args, "--out");
    let store = AssistantStore::load(rt_dir);
    let cfg = store.get_mcp_config();
    let port = cfg
        .get("port")
        .and_then(Value::as_u64)
        .unwrap_or(super::DEFAULT_MCP_PORT as u64) as u16;
    let relay_url = store.get_relay_url();
    let dev_id = cfg
        .get("relayDeviceId")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mcp_url = if !relay_url.is_empty() && !dev_id.is_empty() {
        format!("{relay_url}/u/{dev_id}/mcp")
    } else {
        String::new()
    };

    match sub {
        "status" => {
            let addr = SocketAddr::from(([127, 0, 0, 1], port));
            let local_health = TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok();
            let ides: Vec<Value> = detect_installed_ides()
                .into_iter()
                .map(|r| {
                    json!({
                        "id": r.id,
                        "label": r.label,
                        "configPath": r.config_path,
                        "detected": r.detected,
                        "installed": r.installed
                    })
                })
                .collect();
            emit_cli_json(
                &json!({
                    "ok": true,
                    "localHealth": local_health,
                    "port": port,
                    "relayUrl": relay_url,
                    "mcpUrl": mcp_url,
                    "detectedIdes": ides
                }),
                out_file.as_deref(),
            );
        }
        "install" => {
            let target = parse_flag_value(args, "--target")
                .as_deref()
                .and_then(IdeTarget::parse);
            let mode = parse_flag_value(args, "--mode")
                .as_deref()
                .and_then(SetupMode::parse)
                .unwrap_or(SetupMode::Stdio);
            let Some(t) = target else {
                emit_cli_json(
                    &json!({ "ok": false, "error": "missing or invalid --target <cursor|claude|vscode|antigravity>" }),
                    out_file.as_deref(),
                );
                return;
            };
            let payload = IdeSetupPayload {
                app_root: app_root.to_path_buf(),
                mcp_url,
            };
            match install_ide_config(t, mode, &payload) {
                Ok(res) => emit_cli_json(
                    &json!({
                        "ok": true,
                        "target": res.target,
                        "path": res.path,
                        "backupPath": res.backup_path,
                        "mode": res.mode
                    }),
                    out_file.as_deref(),
                ),
                Err(e) => emit_cli_json(&json!({ "ok": false, "error": e }), out_file.as_deref()),
            }
        }
        other => {
            emit_cli_json(
                &json!({ "ok": false, "error": format!("unknown mcp subcommand: {other}") }),
                out_file.as_deref(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_tmp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rust_pet_mcp_setup_{tag}_{}",
            super::super::new_id("s1")
        ));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn test_s1_install_new_merge_jsonc_root_keys_and_corrupt_reject() {
        let dir = mk_tmp("all");
        let payload = IdeSetupPayload {
            app_root: PathBuf::from("D:\\DesktopPet"),
            mcp_url: format!("{}/u/test1234/mcp", super::super::DEFAULT_RELAY_URL),
        };

        // (1) Install fresh file for VS Code -> root key "servers" + "type": "stdio"
        let vs_path = dir.join("vscode_mcp.json");
        let r1 = install_ide_config_at(&vs_path, IdeTarget::VsCode, SetupMode::Stdio, &payload)
            .expect("vscode fresh install");
        assert!(r1.backup_path.is_none());
        let vs_val: Value =
            serde_json::from_str(&fs::read_to_string(&vs_path).unwrap()).unwrap();
        assert_eq!(vs_val["servers"][MCP_SERVER_ENTRY_KEY]["type"], "stdio");
        assert!(vs_val.get("mcpServers").is_none());

        // (2) & (3) Merge existing JSONC with // comment, /* */ comment & trailing comma for Cursor
        let cur_path = dir.join("cursor_mcp.json");
        let other_url = "https://other.invalid/mcp";
        fs::write(
            &cur_path,
            format!("{{\n  // existing server\n  \"mcpServers\": {{\n    \"other\": {{ \"url\": \"{other_url}\", }}, /* trailing */\n  }},\n}}\n"),
        )
        .unwrap();
        let r2 = install_ide_config_at(&cur_path, IdeTarget::Cursor, SetupMode::RelayHttp, &payload)
            .expect("cursor jsonc merge");
        assert!(r2.backup_path.is_some());
        assert!(Path::new(r2.backup_path.as_deref().unwrap()).is_file());
        let cur_val: Value =
            serde_json::from_str(&fs::read_to_string(&cur_path).unwrap()).unwrap();
        assert_eq!(cur_val["mcpServers"]["other"]["url"], other_url);
        assert_eq!(
            cur_val["mcpServers"][MCP_SERVER_ENTRY_KEY]["url"],
            payload.mcp_url
        );

        // (5) Reject corrupt JSON safely without overwriting
        let bad_path = dir.join("corrupt.json");
        fs::write(&bad_path, "{ broken json").unwrap();
        assert!(
            install_ide_config_at(&bad_path, IdeTarget::Claude, SetupMode::Stdio, &payload)
                .is_err()
        );
        assert_eq!(fs::read_to_string(&bad_path).unwrap(), "{ broken json");

        let _ = fs::remove_dir_all(&dir);
    }
}
