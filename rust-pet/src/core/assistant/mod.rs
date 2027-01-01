//! Local Personal Assistant Store: Notes, Timed Reminders, MCP Config & OAuth 2.1 persistence.
//! - 100% local & offline JSON persistence (`<rt_dir>/assistant.json`).
//! - Atomic temp-file write + rename and `Arc<Mutex<_>>` thread safety.
//! - Constant-time secret comparisons via `subtle::ConstantTimeEq`.

mod bridge;
pub use bridge::*;
mod notes_reminders;
pub use notes_reminders::*;
pub mod mcp_setup;
pub mod swarm_state;
pub mod workspaces;
pub use workspaces::*;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub const DEFAULT_MCP_PORT: u16 = 37918;
pub const DEFAULT_WARM_WINDOW_MINS: u64 = 120;
pub(super) const MAX_NOTES: usize = 200;
pub(super) const MAX_REMINDERS: usize = 200;
const MAX_OAUTH_CLIENTS: usize = 50;
const MAX_OAUTH_TOKENS: usize = 256;
pub const MAX_MCP_SESSIONS: usize = 2048;
pub const MCP_SESSION_TTL_SEC: f64 = 7.0 * 86400.0;
const OAUTH_ACCESS_TTL_SEC: f64 = 30.0 * 86400.0;
const OAUTH_CODE_TTL_SEC: f64 = 180.0;
pub(super) const OAUTH_REFRESH_GRACE_SECS: f64 = 60.0;

pub fn now_epoch_f64() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn fill_random_bytes(out: &mut [u8]) {
    if let Err(err) = getrandom::getrandom(out) {
        crate::core::record_diagnostic(
            "assistant",
            &format!("getrandom failed, using SHA-256 fallback: {err}"),
        );
        static FALLBACK_COUNTER: AtomicU64 = AtomicU64::new(1);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id();
        let mut offset = 0usize;
        while offset < out.len() {
            let ctr = FALLBACK_COUNTER.fetch_add(1, Ordering::Relaxed);
            let mut hasher = Sha256::new();
            hasher.update(nanos.to_le_bytes());
            hasher.update(pid.to_le_bytes());
            hasher.update(ctr.to_le_bytes());
            let digest = hasher.finalize();
            let take = (out.len() - offset).min(digest.len());
            out[offset..offset + take].copy_from_slice(&digest[..take]);
            offset += take;
        }
    }
}

pub fn random_urlsafe_token(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    fill_random_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

pub fn new_id(prefix: &str) -> String {
    let mut buf = [0u8; 4];
    fill_random_bytes(&mut buf);
    format!("{}_{:02x}{:02x}{:02x}{:02x}", prefix, buf[0], buf[1], buf[2], buf[3])
}

pub fn constant_time_eq_str(a: &str, b: &str) -> bool {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    ab.len() == bb.len() && !ab.is_empty() && bool::from(ab.ct_eq(bb))
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn hex_to_bytes(hex: &str) -> Option<Vec<u8>> {
    let b = hex.as_bytes();
    if b.len() & 1 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(b.len() / 2);
    for pair in b.as_chunks::<2>().0 {
        let s = std::str::from_utf8(pair).ok()?;
        out.push(u8::from_str_radix(s, 16).ok()?);
    }
    Some(out)
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let h = Sha256::digest(key);
        k_block[..32].copy_from_slice(&h);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut msg = Vec::with_capacity(salt.len() + 4);
    msg.extend_from_slice(salt);
    msg.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac_sha256(password, &msg);
    let mut dk = u;
    for _ in 1..rounds {
        u = hmac_sha256(password, &u);
        for (d, b) in dk.iter_mut().zip(u.iter()) {
            *d ^= *b;
        }
    }
    dk
}

const PASSCODE_PBKDF2_ROUNDS: u32 = 100_000;

fn hash_passcode(passcode: &str) -> String {
    let mut salt = [0u8; 16];
    fill_random_bytes(&mut salt);
    let dk = pbkdf2_hmac_sha256(passcode.as_bytes(), &salt, PASSCODE_PBKDF2_ROUNDS);
    format!("pbkdf2${PASSCODE_PBKDF2_ROUNDS}${}${}", bytes_to_hex(&salt), bytes_to_hex(&dk))
}

fn verify_passcode_hash(passcode: &str, stored: &str) -> bool {
    let mut parts = stored.split('$');
    let (Some("pbkdf2"), Some(rounds_s), Some(salt_hex), Some(dk_hex), None) =
        (parts.next(), parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Ok(rounds) = rounds_s.parse::<u32>() else {
        return false;
    };
    if rounds == 0 || rounds > 2_000_000 {
        return false;
    }
    let Some(salt) = hex_to_bytes(salt_hex) else {
        return false;
    };
    let dk = pbkdf2_hmac_sha256(passcode.as_bytes(), &salt, rounds);
    constant_time_eq_str(&bytes_to_hex(&dk), dk_hex)
}

fn lock_mutex<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn ensure_array_mut<'a>(root: &'a mut Value, key: &str) -> Option<&'a mut Vec<Value>> {
    if !root.is_object() {
        *root = json!({});
    }
    let entry = root.as_object_mut()?.entry(key).or_insert_with(|| json!([]));
    if !entry.is_array() {
        *entry = json!([]);
    }
    entry.as_array_mut()
}

fn ensure_map_object_mut<'a>(map: &'a mut Map<String, Value>, key: &str) -> Option<&'a mut Map<String, Value>> {
    let entry = map.entry(key).or_insert_with(|| json!({}));
    if !entry.is_object() { *entry = json!({}); }
    entry.as_object_mut()
}

fn default_allowed_origins() -> Vec<String> {
    vec![
        "https://gemini.google.com".into(), "https://aistudio.google.com".into(),
        "http://127.0.0.1".into(), "http://localhost".into(),
    ]
}

fn default_state() -> Value {
    json!({
        "version": 1, "notes": [], "reminders": [], "bridgeTasks": [],
        "workspaces": [], "activeWorkspaceId": "",
        "mcp": {
            "enabled": false, "port": DEFAULT_MCP_PORT,
            "token": random_urlsafe_token(24), "tunnelProvider": "tailscale",
            "tunnelDesired": false, "lastTailscaleDns": "",
            "passcodeHash": "", "allowedOrigins": default_allowed_origins(),
            "oauthClientId": "antigravity-pet-mcp", "oauthClients": {}, "oauthTokens": []
        }
    })
}

pub(super) struct StoreInner {
    path: PathBuf,
    pub(super) data: Value,
    auth_codes: HashMap<String, Value>,
    pub(super) token_last_used: HashMap<String, f64>,
    rev: u64,
}

impl StoreInner {
    fn save_initial(&self) {
        let _ = crate::core::write_json_atomic(&self.path, &self.data, true);
    }

    fn mcp_obj(&self) -> &Map<String, Value> {
        static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
        self.data.get("mcp").and_then(|v| v.as_object()).unwrap_or_else(|| EMPTY.get_or_init(Map::new))
    }

    pub(super) fn with_mcp_mut<R>(&mut self, f: impl FnOnce(&mut Map<String, Value>) -> R) -> Option<R> {
        if !self.data.is_object() { self.data = json!({}); }
        ensure_map_object_mut(self.data.as_object_mut()?, "mcp").map(f)
    }
}

#[derive(Clone)]
pub struct AssistantStore {
    inner: Arc<Mutex<StoreInner>>,
    save_lock: Arc<Mutex<u64>>,
    sessions: Arc<sessions::SessionStore>,
    swarm_board: Arc<swarm_state::SwarmStateBoard>,
}

pub const DEFAULT_RELAY_URL: &str = "https://arkpet-relay.arkpet.workers.dev";

/// Encodes 128 random bits into a compact 22-char Base62 device ID (`[0-9A-Za-z]`).
pub(crate) fn encode_base62_128(bytes: [u8; 16]) -> String {
    const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut n = u128::from_be_bytes(bytes);
    let mut out = [b'0'; 22];
    for slot in out.iter_mut().rev() {
        *slot = ALPHABET[(n % 62) as usize];
        n /= 62;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_valid_relay_base_url(raw: &str) -> bool {
    let t = raw.trim().trim_end_matches('/');
    if t.is_empty() || t.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let Some(rest) = t.strip_prefix("https://") else {
        return false;
    };
    !rest.is_empty() && !rest.contains('/') && !rest.contains('?') && !rest.contains('@')
}

impl AssistantStore {
    pub fn swarm_snapshot_json(&self) -> Value { self.swarm_board.snapshot_json() }
    pub fn swarm_upsert(&self, agent: &str, task: &str, files: Vec<String>, status: &str, note: &str) -> Value {
        self.swarm_board.upsert(agent, task, files, status, note)
    }
    pub fn swarm_release(&self, agent: &str) -> Value { self.swarm_board.release(agent) }
    pub fn swarm_clear(&self) -> Value { self.swarm_board.clear() }

    pub(super) fn lock_inner(&self) -> MutexGuard<'_, StoreInner> { lock_mutex(&self.inner) }

    /// Runs `f` under `self.inner`, releases `self.inner`, and only then writes to disk under
    /// `self.save_lock`. Snapshots the latest `data` after acquiring `save_lock` so concurrent
    /// writers can never overwrite newer mutations with an older snapshot.
    pub(super) fn mutate_and_save<R>(&self, f: impl FnOnce(&mut StoreInner) -> (R, bool)) -> R {
        let (res, dirty) = {
            let mut guard = self.lock_inner();
            let (res, dirty) = f(&mut guard);
            if dirty {
                guard.rev = guard.rev.wrapping_add(1);
            }
            (res, dirty)
        };
        if dirty {
            let mut saved_rev = lock_mutex(&self.save_lock);
            let snapshot = {
                let guard = self.lock_inner();
                if *saved_rev == guard.rev {
                    None
                } else {
                    Some((guard.rev, guard.path.clone(), guard.data.clone()))
                }
            };
            if let Some((rev, path, data)) = snapshot {
                if crate::core::write_json_atomic(&path, &data, true) {
                    *saved_rev = rev;
                }
            }
        }
        res
    }

    pub fn rt_dir(&self) -> PathBuf {
        self.lock_inner()
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn merge_loaded_state(state: &mut Value, obj: &Map<String, Value>) {
        if let Some(Value::Array(notes)) = obj.get("notes") {
            state["notes"] = Value::Array(notes.iter().take(MAX_NOTES).cloned().collect());
        }
        if let Some(Value::Array(rems)) = obj.get("reminders") {
            state["reminders"] = Value::Array(rems.iter().take(MAX_REMINDERS).cloned().collect());
        }
        if let Some(Value::Array(tasks)) = obj.get("bridgeTasks") {
            let start = tasks.len().saturating_sub(MAX_BRIDGE_TASKS);
            state["bridgeTasks"] = Value::Array(tasks[start..].to_vec());
        }
        if let Some(Value::Array(ws)) = obj.get("workspaces") {
            state["workspaces"] = Value::Array(ws.clone());
        }
        if let Some(Value::String(active_id)) = obj.get("activeWorkspaceId") {
            state["activeWorkspaceId"] = Value::String(active_id.clone());
        }
        if let Some(Value::Object(mcp_in)) = obj.get("mcp") {
            if let Some(mcp_dst) = state["mcp"].as_object_mut() {
                for (k, v) in mcp_in { mcp_dst.insert(k.clone(), v.clone()); }
            }
        }
    }

    pub fn load(rt_dir: &Path) -> Self {
        let path = rt_dir.join("assistant.json");
        let mut state = default_state();
        let mut changed = false;

        match fs::read_to_string(&path).ok().and_then(|raw| serde_json::from_str::<Value>(&raw).ok()) {
            Some(Value::Object(obj)) => Self::merge_loaded_state(&mut state, &obj),
            _ => changed = true,
        }

        if !state.get("bridgeTasks").is_some_and(|v| v.is_array()) {
            state["bridgeTasks"] = json!([]);
            changed = true;
        }
        if let Some(mcp) = state["mcp"].as_object_mut() {
            if Self::normalize_mcp_defaults(mcp) { changed = true; }
        }

        let legacy_sessions = state.get("mcp").and_then(|m| m.get("mcpSessions")).cloned();
        let sessions = Arc::new(sessions::SessionStore::load(rt_dir, legacy_sessions.as_ref()));
        let swarm_board = Arc::new(swarm_state::SwarmStateBoard::load(rt_dir));
        let inner = StoreInner { path, data: state, auth_codes: HashMap::new(), token_last_used: HashMap::new(), rev: 0 };
        if changed { inner.save_initial(); }
        Self {
            inner: Arc::new(Mutex::new(inner)),
            save_lock: Arc::new(Mutex::new(0)),
            sessions,
            swarm_board,
        }
    }

    fn normalize_mcp_defaults(mcp: &mut Map<String, Value>) -> bool {
        let mut changed = false;
        if mcp.get("token").and_then(|v| v.as_str()).is_none_or(|s| s.trim().is_empty()) {
            mcp.insert("token".into(), Value::String(random_urlsafe_token(24)));
            changed = true;
        }
        let prov = mcp.get("tunnelProvider").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
        if prov != "tailscale" && prov != "cloudflared" && prov != "relay" {
            mcp.insert("tunnelProvider".into(), Value::String("tailscale".into()));
            changed = true;
        }
        if mcp.get("oauthClientId").and_then(|v| v.as_str()).is_none_or(|s| s.trim().is_empty()) {
            mcp.insert("oauthClientId".into(), Value::String("antigravity-pet-mcp".into()));
            changed = true;
        }
        if !mcp.get("oauthClients").is_some_and(|v| v.is_object()) {
            mcp.insert("oauthClients".into(), json!({}));
            changed = true;
        }
        if !mcp.get("oauthTokens").is_some_and(|v| v.is_array()) {
            mcp.insert("oauthTokens".into(), json!([]));
            changed = true;
        }
        if !mcp.get("allowedOrigins").is_some_and(|v| v.is_array()) {
            mcp.insert("allowedOrigins".into(), json!(default_allowed_origins()));
            changed = true;
        }
        let port = mcp.get("port").and_then(|v| v.as_u64()).unwrap_or(DEFAULT_MCP_PORT as u64);
        if !(1024..=65535).contains(&port) {
            mcp.insert("port".into(), json!(DEFAULT_MCP_PORT));
            changed = true;
        }
        let had_warm = mcp.get("warmWindowMins").and_then(|v| v.as_u64());
        if had_warm.is_none() {
            mcp.insert("warmWindowMins".into(), json!(DEFAULT_WARM_WINDOW_MINS));
            mcp.insert("warmWindowMigrated".into(), Value::Bool(true));
            changed = true;
        } else if !mcp.get("warmWindowMigrated").and_then(|v| v.as_bool()).unwrap_or(false) {
            if had_warm == Some(30) {
                mcp.insert("warmWindowMins".into(), json!(DEFAULT_WARM_WINDOW_MINS));
            }
            mcp.insert("warmWindowMigrated".into(), Value::Bool(true));
            changed = true;
        }
        changed
    }

    // ---------- MCP Config & Passcode ----------

    pub fn allowed_origins(&self) -> Vec<String> {
        let guard = self.lock_inner();
        guard
            .mcp_obj()
            .get("allowedOrigins")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_else(default_allowed_origins)
    }

    pub fn get_mcp_config(&self) -> Value {
        let guard = self.lock_inner();
        let mcp = guard.mcp_obj();
        let now = now_epoch_f64();
        let active_oauth = mcp.get("oauthTokens").and_then(|v| v.as_array()).map(|arr| {
            arr.iter().filter(|t| t.get("expiresAt").and_then(|v| v.as_f64()).unwrap_or(0.0) > now).count()
        }).unwrap_or(0);
        let passcode_configured = mcp.get("passcodeHash").and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty());
        let allowed_origins = mcp.get("allowedOrigins").cloned().unwrap_or_else(|| json!(default_allowed_origins()));

        let relay_url_raw = mcp.get("relayUrl").and_then(|v| v.as_str()).unwrap_or("").trim();
        let relay_url = if relay_url_raw.is_empty() { DEFAULT_RELAY_URL } else { relay_url_raw };
        let relay_secret_cfg = mcp.get("relayDeviceSecret").and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty());

        json!({
            "enabled": mcp.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
            "port": mcp.get("port").and_then(|v| v.as_u64()).unwrap_or(DEFAULT_MCP_PORT as u64),
            "token": mcp.get("token").and_then(|v| v.as_str()).unwrap_or(""),
            "tunnelProvider": mcp.get("tunnelProvider").and_then(|v| v.as_str()).unwrap_or("tailscale"),
            "tunnelDesired": mcp.get("tunnelDesired").and_then(|v| v.as_bool()).unwrap_or(false),
            "lastTailscaleDns": mcp.get("lastTailscaleDns").and_then(|v| v.as_str()).unwrap_or(""),
            "relayUrl": relay_url,
            "relayDeviceId": mcp.get("relayDeviceId").and_then(|v| v.as_str()).unwrap_or(""),
            "relaySecretConfigured": relay_secret_cfg,
            "passcodeConfigured": passcode_configured, "allowedOrigins": allowed_origins,
            "oauthClientId": mcp.get("oauthClientId").and_then(|v| v.as_str()).unwrap_or("antigravity-pet-mcp"),
            "oauthConnectedCount": active_oauth,
        })
    }

    fn apply_mcp_config_patch(mcp: &mut Map<String, Value>, patch: &Value) {
        if let Some(enabled) = patch.get("enabled").and_then(|v| v.as_bool()) {
            mcp.insert("enabled".into(), Value::Bool(enabled));
        }
        if let Some(port) = patch.get("port").and_then(|v| v.as_u64()).filter(|p| (1024..=65535).contains(p)) {
            mcp.insert("port".into(), json!(port));
        }
        if let Some(prov) = patch.get("tunnelProvider").and_then(|v| v.as_str()) {
            let p = prov.trim().to_ascii_lowercase();
            if p == "tailscale" || p == "cloudflared" || p == "relay" {
                mcp.insert("tunnelProvider".into(), Value::String(p));
            }
        }
        if let Some(rurl) = patch.get("relayUrl").and_then(|v| v.as_str()) {
            let clean = rurl.trim().trim_end_matches('/');
            if clean.is_empty() || is_valid_relay_base_url(clean) {
                mcp.insert("relayUrl".into(), Value::String(clean.to_string()));
            }
        }
        if let Some(desired) = patch.get("tunnelDesired").and_then(|v| v.as_bool()) {
            mcp.insert("tunnelDesired".into(), Value::Bool(desired));
        }
        if let Some(dns) = patch.get("lastTailscaleDns").and_then(|v| v.as_str()) {
            mcp.insert("lastTailscaleDns".into(), Value::String(dns.trim().to_string()));
        }
        Self::apply_mcp_security_patch(mcp, patch);
    }

    fn apply_mcp_security_patch(mcp: &mut Map<String, Value>, patch: &Value) {
        if patch.get("regenerateToken").or_else(|| patch.get("rotateToken")).and_then(|v| v.as_bool()).unwrap_or(false) {
            mcp.insert("token".into(), Value::String(random_urlsafe_token(24)));
            mcp.insert("oauthTokens".into(), json!([]));
        }
        if let Some(pass) = patch.get("passcode").and_then(|v| v.as_str()) {
            let t = pass.trim();
            let hash = if t.is_empty() { String::new() } else { hash_passcode(t) };
            mcp.insert("passcodeHash".into(), Value::String(hash));
        }
        if patch.get("revoke_oauth").or_else(|| patch.get("revokeOauth")).and_then(|v| v.as_bool()).unwrap_or(false) {
            mcp.insert("oauthTokens".into(), json!([]));
        }
        if let Some(origins) = patch.get("allowedOrigins").and_then(|v| v.as_array()) {
            let cleaned: Vec<Value> = origins.iter().filter_map(|v| v.as_str())
                .map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).map(Value::String).collect();
            mcp.insert("allowedOrigins".into(), Value::Array(cleaned));
        }
        if let Some(mins) = patch.get("warmWindowMins").and_then(|v| v.as_u64()) {
            let norm = if matches!(mins, 0 | 30 | 60 | 180) { mins } else { mins.min(1440) };
            mcp.insert("warmWindowMins".into(), json!(norm));
        }
    }

    pub fn update_mcp_config(&self, patch: &Value) -> Value {
        self.mutate_and_save(|guard| {
            guard.with_mcp_mut(|mcp| Self::apply_mcp_config_patch(mcp, patch));
            ((), true)
        });
        self.get_mcp_config()
    }

    pub fn get_relay_url(&self) -> String {
        let raw = self
            .lock_inner()
            .mcp_obj()
            .get("relayUrl")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .trim_end_matches('/')
            .to_string();
        if raw.is_empty() {
            DEFAULT_RELAY_URL.to_string()
        } else {
            raw
        }
    }

    pub fn set_relay_url(&self, raw: &str) -> Result<String, String> {
        let clean = raw.trim().trim_end_matches('/');
        if !clean.is_empty() && !is_valid_relay_base_url(clean) {
            return Err("Relay URL must be an https:// origin (no path or query)".into());
        }
        self.mutate_and_save(|guard| {
            guard.with_mcp_mut(|mcp| {
                mcp.insert("relayUrl".into(), Value::String(clean.to_string()));
            });
            ((), true)
        });
        Ok(self.get_relay_url())
    }

    /// Loads or generates persistent `(device_id, device_secret)` protected with Windows DPAPI.
    pub fn ensure_relay_credentials(&self) -> Result<(String, String), String> {
        let (existing_id, existing_enc) = {
            let g = self.lock_inner();
            let mcp = g.mcp_obj();
            (
                mcp.get("relayDeviceId").and_then(|v| v.as_str()).unwrap_or("").trim().to_string(),
                mcp.get("relayDeviceSecret").and_then(|v| v.as_str()).unwrap_or("").trim().to_string(),
            )
        };
        if !existing_id.is_empty() && !existing_enc.is_empty() {
            if let Ok(secret) = crate::platform::http_client::dpapi_unprotect_str(&existing_enc) {
                if secret.len() >= 16 {
                    return Ok((existing_id, secret));
                }
            }
        }
        let mut id_bytes = [0u8; 16];
        getrandom::getrandom(&mut id_bytes).map_err(|e| format!("random id failed: {e}"))?;
        let device_id = encode_base62_128(id_bytes);
        let secret = random_urlsafe_token(32);
        let protected = crate::platform::http_client::dpapi_protect_str(&secret)?;
        self.mutate_and_save(|guard| {
            guard.with_mcp_mut(|mcp| {
                mcp.insert("relayDeviceId".into(), Value::String(device_id.clone()));
                mcp.insert("relayDeviceSecret".into(), Value::String(protected.clone()));
            });
            ((), true)
        });
        Ok((device_id, secret))
    }

    pub fn get_tunnel_desired(&self) -> bool {
        self.lock_inner()
            .mcp_obj()
            .get("tunnelDesired")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }

    /// Configured keep-warm window in minutes (`0` = always-on, default `120`).
    pub fn warm_window_mins(&self) -> u64 {
        self.lock_inner()
            .mcp_obj()
            .get("warmWindowMins")
            .and_then(|v| v.as_u64())
            .unwrap_or(DEFAULT_WARM_WINDOW_MINS)
    }

    pub fn set_tunnel_desired(&self, desired: bool) {
        self.mutate_and_save(|guard| {
            let cur = guard
                .mcp_obj()
                .get("tunnelDesired")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if cur == desired {
                return ((), false);
            }
            guard.with_mcp_mut(|mcp| {
                mcp.insert("tunnelDesired".into(), Value::Bool(desired));
            });
            ((), true)
        });
    }

    pub fn get_last_tailscale_dns(&self) -> String {
        self.lock_inner()
            .mcp_obj()
            .get("lastTailscaleDns")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    }

    pub fn set_last_tailscale_dns(&self, dns: &str) {
        let clean = dns.trim();
        if clean.is_empty() {
            return;
        }
        self.mutate_and_save(|guard| {
            let cur = guard
                .mcp_obj()
                .get("lastTailscaleDns")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if cur == clean {
                return ((), false);
            }
            guard.with_mcp_mut(|mcp| {
                mcp.insert("lastTailscaleDns".into(), Value::String(clean.to_string()));
            });
            ((), true)
        });
    }

    #[cfg(test)]
    pub(crate) fn get_passcode_hash(&self) -> String {
        self.lock_inner().mcp_obj().get("passcodeHash").and_then(|v| v.as_str()).unwrap_or("").to_string()
    }

    pub fn verify_passcode(&self, candidate: &str) -> bool {
        let cand = candidate.trim();
        if cand.is_empty() { return false; }
        let guard = self.lock_inner();
        let mcp = guard.mcp_obj();
        let pass_hash = mcp.get("passcodeHash").and_then(|v| v.as_str()).unwrap_or("");
        if !pass_hash.is_empty() {
            return verify_passcode_hash(cand, pass_hash);
        }
        let token = mcp.get("token").and_then(|v| v.as_str()).unwrap_or("");
        constant_time_eq_str(cand, token)
    }

    // ---------- OAuth 2.1 ----------

    pub fn register_oauth_client(&self, record: Value) -> Result<Value, String> {
        let cid = record.get("client_id").and_then(|v| v.as_str())
            .map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
            .ok_or_else(|| "client_id required".to_string())?;

        let now = now_epoch_f64();
        self.mutate_and_save(|guard| {
            let active_cids: std::collections::HashSet<String> = guard
                .mcp_obj()
                .get("oauthTokens")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter(|t| t.get("expiresAt").and_then(|v| v.as_f64()).unwrap_or(0.0) > now)
                        .filter_map(|t| t.get("clientId").and_then(|v| v.as_str()).map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();

            guard.with_mcp_mut(|mcp| {
                if let Some(clients) = ensure_map_object_mut(mcp, "oauthClients") {
                    if !clients.contains_key(&cid) && clients.len() >= MAX_OAUTH_CLIENTS {
                        let mut cands: Vec<(bool, f64, String)> = clients
                            .iter()
                            .map(|(k, v)| {
                                let is_active = active_cids.contains(k);
                                let ts = v.get("createdAt").and_then(|x| x.as_f64()).unwrap_or(0.0);
                                (is_active, ts, k.clone())
                            })
                            .collect();
                        cands.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
                        let need_remove = clients.len() - MAX_OAUTH_CLIENTS + 1;
                        for (_, _, old_k) in cands.into_iter().take(need_remove) {
                            clients.remove(&old_k);
                        }
                    }
                    clients.insert(cid, record.clone());
                }
            });
            (Ok(record), true)
        })
    }

    pub fn load_mcp_sessions(&self) -> HashMap<String, f64> {
        self.sessions.load_active()
    }

    pub fn record_mcp_session(&self, sid: &str) {
        self.sessions.record(sid);
    }

    #[cfg(test)]
    pub fn remove_mcp_session(&self, sid: &str) {
        self.sessions.remove(sid);
    }

    pub fn remove_mcp_sessions_batch(&self, sids: &[String]) -> usize {
        self.sessions.remove_batch(sids)
    }

    pub fn load_revoked_mcp_sessions(&self) -> HashMap<String, f64> {
        self.sessions.load_revoked()
    }

    pub fn record_revoked_mcp_session(&self, sid: &str) {
        self.sessions.record_revoked(sid);
    }

    #[cfg(test)]
    pub fn unrevoke_mcp_session(&self, sid: &str) -> bool {
        self.sessions.unrevoke(sid)
    }

    pub fn clear_revoked_mcp_sessions(&self) -> usize {
        self.sessions.clear_revoked()
    }

    pub fn flush_mcp_sessions(&self) {
        self.sessions.flush_all();
    }

}

mod oauth;
pub use oauth::{is_allowed_oauth_redirect_uri, RefreshTokenLookup, CURRENT_AUTH_EPOCH};
mod sessions;
pub use sessions::{MAX_REVOKED_SESSIONS, REVOKED_SESSION_TTL_SEC};
pub mod pomodoro;
#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub use pomodoro::{PomodoroEvent, PomodoroPhase, PomodoroPreset, PomodoroTimer};
