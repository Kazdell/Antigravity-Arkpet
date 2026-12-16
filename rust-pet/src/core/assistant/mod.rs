//! Local Personal Assistant Store: Notes, Timed Reminders, MCP Config & OAuth 2.1 persistence.
//! - 100% local & offline JSON persistence (`<rt_dir>/assistant.json`).
//! - Atomic temp-file write + rename and `Arc<Mutex<_>>` thread safety.
//! - Constant-time secret comparisons via `subtle::ConstantTimeEq`.

mod bridge;
pub use bridge::*;
mod notes_reminders;
pub use notes_reminders::*;
pub mod workspaces;
pub use workspaces::*;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub const DEFAULT_MCP_PORT: u16 = 37918;
pub(super) const MAX_NOTES: usize = 200;
pub(super) const MAX_REMINDERS: usize = 200;
const MAX_OAUTH_CLIENTS: usize = 50;
const MAX_OAUTH_TOKENS: usize = 25;
const MAX_MCP_SESSIONS: usize = 64;
const MCP_SESSION_TTL_SEC: f64 = 7.0 * 86400.0;
const OAUTH_ACCESS_TTL_SEC: f64 = 30.0 * 86400.0;
const OAUTH_CODE_TTL_SEC: f64 = 180.0;

pub fn now_epoch_f64() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub fn random_urlsafe_token(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    getrandom::getrandom(&mut buf).expect("OS CSPRNG (getrandom) failed");
    URL_SAFE_NO_PAD.encode(buf)
}

pub fn new_id(prefix: &str) -> String {
    let mut buf = [0u8; 4];
    getrandom::getrandom(&mut buf).expect("OS CSPRNG (getrandom) failed");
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

pub fn hash_passcode(passcode: &str) -> String {
    let mut salt = [0u8; 16];
    getrandom::getrandom(&mut salt).expect("OS CSPRNG (getrandom) failed");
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

pub(super) fn ensure_array_mut<'a>(root: &'a mut Value, key: &str) -> &'a mut Vec<Value> {
    if !root.is_object() { *root = json!({}); }
    if !root.get(key).is_some_and(|v| v.is_array()) { root[key] = json!([]); }
    root.get_mut(key).and_then(|v| v.as_array_mut()).expect("array initialized")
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
            "token": random_urlsafe_token(24), "urlToken": random_urlsafe_token(24),
            "urlKeyEnabled": false, "tunnelProvider": "tailscale",
            "passcodeHash": "", "allowedOrigins": default_allowed_origins(),
            "oauthClientId": "antigravity-pet-mcp", "oauthClients": {}, "oauthTokens": [],
            "mcpSessions": {}, "mcpCompactTools": false
        }
    })
}

pub(super) struct StoreInner {
    path: PathBuf,
    pub(super) data: Value,
    auth_codes: HashMap<String, Value>,
}

impl StoreInner {
    pub(super) fn save(&self) {
        let _ = crate::core::write_json_atomic(&self.path, &self.data, true);
    }

    fn mcp_obj(&self) -> &Map<String, Value> {
        static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
        self.data.get("mcp").and_then(|v| v.as_object()).unwrap_or_else(|| EMPTY.get_or_init(Map::new))
    }

    fn with_mcp_mut<R>(&mut self, f: impl FnOnce(&mut Map<String, Value>) -> R) -> Option<R> {
        if !self.data.is_object() { self.data = json!({}); }
        ensure_map_object_mut(self.data.as_object_mut()?, "mcp").map(f)
    }
}

#[derive(Clone)]
pub struct AssistantStore {
    inner: Arc<Mutex<StoreInner>>,
}

impl AssistantStore {
    pub(super) fn lock_inner(&self) -> MutexGuard<'_, StoreInner> { lock_mutex(&self.inner) }

    #[allow(dead_code)]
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

        let inner = StoreInner { path, data: state, auth_codes: HashMap::new() };
        if changed { inner.save(); }
        Self { inner: Arc::new(Mutex::new(inner)) }
    }

    fn normalize_mcp_defaults(mcp: &mut Map<String, Value>) -> bool {
        let mut changed = false;
        if mcp.get("token").and_then(|v| v.as_str()).is_none_or(|s| s.trim().is_empty()) {
            mcp.insert("token".into(), Value::String(random_urlsafe_token(24)));
            changed = true;
        }
        if mcp.get("urlToken").and_then(|v| v.as_str()).is_none_or(|s| s.trim().is_empty()) {
            mcp.insert("urlToken".into(), Value::String(random_urlsafe_token(24)));
            changed = true;
        }
        if !mcp.get("urlKeyEnabled").is_some_and(|v| v.is_boolean()) {
            mcp.insert("urlKeyEnabled".into(), Value::Bool(false));
            changed = true;
        }
        let prov = mcp.get("tunnelProvider").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
        if prov != "tailscale" && prov != "cloudflared" {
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
        if !mcp.get("mcpSessions").is_some_and(|v| v.is_object()) {
            mcp.insert("mcpSessions".into(), json!({}));
            changed = true;
        }
        if !mcp.get("mcpCompactTools").is_some_and(|v| v.is_boolean()) {
            mcp.insert("mcpCompactTools".into(), Value::Bool(false));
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

        json!({
            "enabled": mcp.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
            "port": mcp.get("port").and_then(|v| v.as_u64()).unwrap_or(DEFAULT_MCP_PORT as u64),
            "token": mcp.get("token").and_then(|v| v.as_str()).unwrap_or(""),
            "urlToken": mcp.get("urlToken").and_then(|v| v.as_str()).unwrap_or(""),
            "urlKeyEnabled": mcp.get("urlKeyEnabled").and_then(|v| v.as_bool()).unwrap_or(false),
            "tunnelProvider": mcp.get("tunnelProvider").and_then(|v| v.as_str()).unwrap_or("tailscale"),
            "passcodeConfigured": passcode_configured, "allowedOrigins": allowed_origins,
            "oauthClientId": mcp.get("oauthClientId").and_then(|v| v.as_str()).unwrap_or("antigravity-pet-mcp"),
            "oauthConnectedCount": active_oauth,
            "mcpCompactTools": mcp.get("mcpCompactTools").and_then(|v| v.as_bool()).unwrap_or(false),
        })
    }

    pub fn is_compact_mcp_tools(&self) -> bool {
        self.lock_inner()
            .mcp_obj()
            .get("mcpCompactTools")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }

    fn apply_mcp_config_patch(mcp: &mut Map<String, Value>, patch: &Value) {
        if let Some(enabled) = patch.get("enabled").and_then(|v| v.as_bool()) {
            mcp.insert("enabled".into(), Value::Bool(enabled));
        }
        if let Some(compact) = patch.get("mcpCompactTools").and_then(|v| v.as_bool()) {
            mcp.insert("mcpCompactTools".into(), Value::Bool(compact));
        }
        if let Some(port) = patch.get("port").and_then(|v| v.as_u64()).filter(|p| (1024..=65535).contains(p)) {
            mcp.insert("port".into(), json!(port));
        }
        if let Some(prov) = patch.get("tunnelProvider").and_then(|v| v.as_str()) {
            let p = prov.trim().to_ascii_lowercase();
            if p == "tailscale" || p == "cloudflared" { mcp.insert("tunnelProvider".into(), Value::String(p)); }
        }
        Self::apply_mcp_security_patch(mcp, patch);
    }

    fn apply_mcp_security_patch(mcp: &mut Map<String, Value>, patch: &Value) {
        if patch.get("regenerateToken").or_else(|| patch.get("rotateToken")).and_then(|v| v.as_bool()).unwrap_or(false) {
            mcp.insert("token".into(), Value::String(random_urlsafe_token(24)));
            mcp.insert("oauthTokens".into(), json!([]));
        }
        if patch.get("rotateUrlToken").and_then(|v| v.as_bool()).unwrap_or(false) {
            mcp.insert("urlToken".into(), Value::String(random_urlsafe_token(24)));
        }
        if let Some(enabled) = patch.get("urlKeyEnabled").and_then(|v| v.as_bool()) {
            mcp.insert("urlKeyEnabled".into(), Value::Bool(enabled));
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
    }

    pub fn update_mcp_config(&self, patch: &Value) -> Value {
        {
            let mut guard = self.lock_inner();
            guard.with_mcp_mut(|mcp| Self::apply_mcp_config_patch(mcp, patch));
            guard.save();
        }
        self.get_mcp_config()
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

    pub fn get_url_token(&self) -> String {
        self.lock_inner().mcp_obj().get("urlToken").and_then(|v| v.as_str()).unwrap_or("").to_string()
    }

    pub fn is_url_key_enabled(&self) -> bool {
        self.lock_inner().mcp_obj().get("urlKeyEnabled").and_then(|v| v.as_bool()).unwrap_or(false)
    }

    pub fn verify_url_key(&self, candidate: &str) -> bool {
        let cand = candidate.trim();
        if cand.is_empty() { return false; }
        let guard = self.lock_inner();
        let mcp = guard.mcp_obj();
        let enabled = mcp.get("urlKeyEnabled").and_then(|v| v.as_bool()).unwrap_or(false);
        if !enabled { return false; }
        let tok = mcp.get("urlToken").and_then(|v| v.as_str()).unwrap_or("");
        constant_time_eq_str(cand, tok)
    }

    // ---------- OAuth 2.1 ----------

    pub fn register_oauth_client(&self, record: Value) -> Result<Value, String> {
        let cid = record.get("client_id").and_then(|v| v.as_str())
            .map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
            .ok_or_else(|| "client_id required".to_string())?;

        let now = now_epoch_f64();
        let mut guard = self.lock_inner();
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
        guard.save();
        Ok(record)
    }

    pub fn load_mcp_sessions(&self) -> HashMap<String, f64> {
        let now = now_epoch_f64();
        let guard = self.lock_inner();
        let Some(obj) = guard.mcp_obj().get("mcpSessions").and_then(|v| v.as_object()) else {
            return HashMap::new();
        };
        obj.iter()
            .filter_map(|(k, v)| {
                let exp = v.as_f64()?;
                (exp > now).then(|| (k.clone(), exp))
            })
            .collect()
    }

    pub fn record_mcp_session(&self, sid: &str) {
        let sid_t = sid.trim();
        if sid_t.is_empty() {
            return;
        }
        let now = now_epoch_f64();
        let mut guard = self.lock_inner();
        guard.with_mcp_mut(|mcp| {
            if let Some(sessions) = ensure_map_object_mut(mcp, "mcpSessions") {
                sessions.retain(|_, v| v.as_f64().unwrap_or(0.0) > now);
                if !sessions.contains_key(sid_t) && sessions.len() >= MAX_MCP_SESSIONS {
                    let mut by_exp: Vec<(f64, String)> = sessions
                        .iter()
                        .map(|(k, v)| (v.as_f64().unwrap_or(0.0), k.clone()))
                        .collect();
                    by_exp.sort_by(|a, b| a.0.total_cmp(&b.0));
                    let need = sessions.len() - MAX_MCP_SESSIONS + 1;
                    for (_, old_k) in by_exp.into_iter().take(need) {
                        sessions.remove(&old_k);
                    }
                }
                sessions.insert(sid_t.to_string(), json!(now + MCP_SESSION_TTL_SEC));
            }
        });
        guard.save();
    }

    pub fn remove_mcp_session(&self, sid: &str) {
        let sid_t = sid.trim();
        if sid_t.is_empty() {
            return;
        }
        let mut guard = self.lock_inner();
        let removed = guard
            .with_mcp_mut(|mcp| {
                mcp.get_mut("mcpSessions")
                    .and_then(|v| v.as_object_mut())
                    .and_then(|m| m.remove(sid_t))
                    .is_some()
            })
            .unwrap_or(false);
        if removed {
            guard.save();
        }
    }

    pub fn find_oauth_client(&self, client_id: &str) -> Option<Value> {
        let cid = client_id.trim();
        if cid.is_empty() { return None; }
        self.lock_inner().mcp_obj().get("oauthClients").and_then(|v| v.as_object()).and_then(|m| m.get(cid)).cloned()
    }

    pub fn create_auth_code(
        &self, client_id: &str, redirect_uri: &str, scope: &str,
        code_challenge: &str, code_challenge_method: &str, resource: &str,
    ) -> String {
        let now = now_epoch_f64();
        let code = random_urlsafe_token(32);
        let rec = json!({
            "client_id": client_id, "redirect_uri": redirect_uri,
            "scope": if scope.trim().is_empty() { "pet:read pet:write" } else { scope.trim() },
            "code_challenge": code_challenge, "code_challenge_method": code_challenge_method,
            "resource": resource, "expiresAt": now + OAUTH_CODE_TTL_SEC,
        });
        let mut guard = self.lock_inner();
        guard.auth_codes.retain(|_, v| v.get("expiresAt").and_then(|x| x.as_f64()).unwrap_or(0.0) > now);
        guard.auth_codes.insert(code.clone(), rec);
        code
    }

    pub fn consume_auth_code(&self, code: &str) -> Option<Value> {
        let now = now_epoch_f64();
        let rec = self.lock_inner().auth_codes.remove(code.trim())?;
        (rec.get("expiresAt").and_then(|v| v.as_f64()).unwrap_or(0.0) > now).then_some(rec)
    }

    pub fn create_token_pair(&self, client_id: &str, scope: &str) -> Value {
        let now = now_epoch_f64();
        let access_tok = format!("pet_at_{}", random_urlsafe_token(32));
        let refresh_tok = format!("pet_rt_{}", random_urlsafe_token(32));
        let final_scope = if scope.trim().is_empty() { "pet:read pet:write" } else { scope.trim() };
        let record = json!({
            "accessToken": access_tok, "refreshToken": refresh_tok, "clientId": client_id,
            "scope": final_scope, "createdAt": now, "expiresAt": now + OAUTH_ACCESS_TTL_SEC,
        });
        {
            let mut guard = self.lock_inner();
            guard.with_mcp_mut(|mcp| {
                let mut tokens: Vec<Value> = mcp.get("oauthTokens").and_then(|v| v.as_array()).cloned().unwrap_or_default()
                    .into_iter().filter(|t| t.get("expiresAt").and_then(|v| v.as_f64()).unwrap_or(0.0) > now).collect();
                tokens.insert(0, record);
                tokens.truncate(MAX_OAUTH_TOKENS);
                mcp.insert("oauthTokens".into(), Value::Array(tokens));
            });
            guard.save();
        }
        json!({
            "access_token": access_tok, "token_type": "Bearer",
            "expires_in": OAUTH_ACCESS_TTL_SEC as i64, "refresh_token": refresh_tok, "scope": final_scope,
        })
    }

    pub fn verify_bearer_token(&self, candidate: &str) -> Option<Vec<String>> {
        let cand = candidate.trim();
        if cand.is_empty() { return None; }
        let now = now_epoch_f64();
        let guard = self.lock_inner();
        let mcp = guard.mcp_obj();

        let master = mcp.get("token").and_then(|v| v.as_str()).unwrap_or("");
        if constant_time_eq_str(cand, master) {
            return Some(vec!["pet:read".into(), "pet:write".into()]);
        }
        for t in mcp.get("oauthTokens").and_then(|v| v.as_array())? {
            if t.get("expiresAt").and_then(|v| v.as_f64()).unwrap_or(0.0) <= now { continue; }
            let tok = t.get("accessToken").and_then(|v| v.as_str()).unwrap_or("");
            if constant_time_eq_str(cand, tok) {
                return Some(
                    t.get("scope").and_then(|v| v.as_str()).unwrap_or("pet:read pet:write")
                        .split_whitespace().map(str::to_string).collect(),
                );
            }
        }
        None
    }

    pub fn find_refresh_token_client_id(&self, refresh_token: &str) -> Option<String> {
        let ref_tok = refresh_token.trim();
        if ref_tok.is_empty() { return None; }
        let guard = self.lock_inner();
        let tokens = guard.mcp_obj().get("oauthTokens").and_then(|v| v.as_array())?;
        for t in tokens {
            let stored_ref = t.get("refreshToken").and_then(|v| v.as_str()).unwrap_or("");
            if constant_time_eq_str(ref_tok, stored_ref) {
                let cid = t.get("clientId").and_then(|v| v.as_str()).unwrap_or("");
                return Some(cid.to_string());
            }
        }
        None
    }

    pub fn refresh_access_token(&self, refresh_token: &str, client_id: &str) -> Option<Value> {
        let ref_tok = refresh_token.trim();
        if ref_tok.is_empty() { return None; }
        let now = now_epoch_f64();
        let new_access = format!("pet_at_{}", random_urlsafe_token(32));
        let new_refresh = format!("pet_rt_{}", random_urlsafe_token(32));

        let mut guard = self.lock_inner();
        let refreshed = guard.with_mcp_mut(|mcp| {
            let tokens = mcp.get_mut("oauthTokens").and_then(|v| v.as_array_mut())?;
            for t in tokens.iter_mut() {
                let stored_ref = t.get("refreshToken").and_then(|v| v.as_str()).unwrap_or("");
                if constant_time_eq_str(ref_tok, stored_ref) {
                    let stored_cid = t.get("clientId").and_then(|v| v.as_str()).unwrap_or("");
                    if !stored_cid.is_empty() && !client_id.is_empty() && stored_cid != client_id { return None; }
                    let scope = t.get("scope").and_then(|v| v.as_str()).unwrap_or("pet:read pet:write").to_string();
                    t["accessToken"] = Value::String(new_access.clone());
                    t["refreshToken"] = Value::String(new_refresh.clone());
                    t["expiresAt"] = json!(now + OAUTH_ACCESS_TTL_SEC);
                    t["updatedAt"] = json!(now);
                    return Some(json!({
                        "access_token": new_access, "token_type": "Bearer",
                        "expires_in": OAUTH_ACCESS_TTL_SEC as i64, "refresh_token": new_refresh, "scope": scope,
                    }));
                }
            }
            None
        }).flatten();
        if refreshed.is_some() { guard.save(); }
        refreshed
    }

    #[allow(dead_code)]
    pub fn revoke_all_oauth(&self) -> usize {
        let mut guard = self.lock_inner();
        let cnt = guard.with_mcp_mut(|mcp| {
            let c = mcp.get("oauthTokens").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
            mcp.insert("oauthTokens".into(), json!([]));
            c
        }).unwrap_or(0);
        guard.save();
        cnt
    }

    #[allow(dead_code)]
    pub fn oauth_connected_count(&self) -> usize {
        let now = now_epoch_f64();
        self.lock_inner().mcp_obj().get("oauthTokens").and_then(|v| v.as_array()).map(|arr| {
            arr.iter().filter(|t| t.get("expiresAt").and_then(|v| v.as_f64()).unwrap_or(0.0) > now).count()
        }).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("rust_pet_test_{}_{}", name, new_id("t")));
        let _ = fs::create_dir_all(&p);
        p
    }

    #[test]
    fn test_parse_reminder_spec_relative_and_clock_and_iso() {
        let now = 1_700_000_000.0;
        let (due, txt) = parse_reminder_spec("15m drink water", now).unwrap();
        assert!((due - (now + 900.0)).abs() < 1e-3 && txt == "drink water");
        let (due_p, txt_p) = parse_reminder_spec("15p họp nhóm", now).unwrap();
        assert!((due_p - (now + 900.0)).abs() < 1e-3 && txt_p == "họp nhóm");
        let (due_h, txt_h) = parse_reminder_spec("2h review PR", now).unwrap();
        assert!((due_h - (now + 7200.0)).abs() < 1e-3 && txt_h == "review PR");
        let (due_s, txt_s) = parse_reminder_spec("30s stretch", now).unwrap();
        assert!((due_s - (now + 30.0)).abs() < 1e-3 && txt_s == "stretch");
        let (due_min, _) = parse_reminder_spec("2s quick", now).unwrap();
        assert!((due_min - (now + 10.0)).abs() < 1e-3);
        let (due_clk, txt_clk) = parse_reminder_spec("18:30 gym", now).unwrap();
        assert!(due_clk > now && txt_clk == "gym");
        let (due_iso, txt_iso) = parse_reminder_spec("2026-12-11 19:30 dinner", now).unwrap();
        assert!(due_iso > now && txt_iso == "dinner");
        assert!(parse_reminder_spec("", now).is_none());
        assert!(parse_reminder_spec("invalid spec without time", now).is_none());
    }

    #[test]
    fn test_store_notes_reminders_and_passcode() {
        let dir = temp_dir("store");
        let store = AssistantStore::load(&dir);
        let n1 = store.add_note("First note").unwrap();
        let nid = n1["id"].as_str().unwrap().to_string();
        assert_eq!(store.list_notes(10).len(), 1);
        assert!(store.delete_note(&nid));
        assert_eq!(store.list_notes(10).len(), 0);

        store.update_mcp_config(&json!({ "passcode": "my-secret-99" }));
        assert!(!store.get_passcode_hash().is_empty());
        assert!(store.verify_passcode("my-secret-99"));
        assert!(!store.verify_passcode("wrong-secret"));

        let r = store.add_reminder("Due now", now_epoch_f64() - 5.0).unwrap();
        let rid = r["id"].as_str().unwrap().to_string();
        assert_eq!(store.pending_count(), 1);
        let due = store.pop_due_reminders();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0], (rid.clone(), "Due now".to_string()));
        assert!(store.pop_due_reminders().is_empty());
        assert!(store.complete_reminder(&rid, true));
        assert_eq!(store.pending_count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_store_oauth_lifecycle() {
        let dir = temp_dir("oauth");
        let store = AssistantStore::load(&dir);
        let client = json!({ "client_id": "pet_cli_abc", "redirect_uris": ["http://127.0.0.1:8080/cb"], "createdAt": now_epoch_f64() });
        store.register_oauth_client(client).unwrap();
        assert!(store.find_oauth_client("pet_cli_abc").is_some());

        let code = store.create_auth_code("pet_cli_abc", "http://127.0.0.1:8080/cb", "pet:read pet:write", "challenge123", "S256", "");
        assert!(store.consume_auth_code(&code).is_some());
        assert!(store.consume_auth_code(&code).is_none());

        let pair = store.create_token_pair("pet_cli_abc", "pet:read pet:write");
        let (at, rt) = (pair["access_token"].as_str().unwrap(), pair["refresh_token"].as_str().unwrap());
        assert!(store.verify_bearer_token(at).is_some());
        assert_eq!(store.oauth_connected_count(), 1);

        let rotated = store.refresh_access_token(rt, "pet_cli_abc").unwrap();
        let new_at = rotated["access_token"].as_str().unwrap();
        assert_ne!(at, new_at);
        assert!(store.verify_bearer_token(at).is_none());
        assert!(store.verify_bearer_token(new_at).is_some());
        assert_eq!(store.revoke_all_oauth(), 1);
        assert_eq!(store.oauth_connected_count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }
}
