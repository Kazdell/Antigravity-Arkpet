use std::collections::HashMap;

use serde_json::{json, Value};

use super::{
    constant_time_eq_str, now_epoch_f64, random_urlsafe_token, AssistantStore, MAX_OAUTH_TOKENS,
    OAUTH_ACCESS_TTL_SEC, OAUTH_CODE_TTL_SEC, OAUTH_REFRESH_GRACE_SECS,
};

pub const FULL_MCP_OAUTH_SCOPE: &str = "pet:read pet:write ws:read ws:write desktop:read desktop:write bridge:read bridge:write agy:read agy:write";
const DEFAULT_OAUTH_SCOPE: &str = FULL_MCP_OAUTH_SCOPE;
pub const CURRENT_AUTH_EPOCH: u64 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshTokenLookup {
    Valid(String),
    StaleEpoch,
    NotFound,
}

/// M1 (`L3-02`): Strict RFC 3986 / RFC 8252 OAuth 2.1 `redirect_uri` allowlist (pure Rust, 0 crates).
/// - Rejects control chars, whitespace, backslashes, userinfo (`@`), fragments (`#`), and invalid ports.
/// - Allows loopback ephemeral ports (`127.0.0.1`, `[::1]`, `localhost`) over `http` or `https`.
/// - Allows exact `https` origins of supported AI clients without broad wildcard suffixes.
pub fn is_allowed_oauth_redirect_uri(uri: &str) -> bool {
    let raw = uri.trim();
    if raw.is_empty()
        || raw.len() > 2048
        || raw.contains('#')
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_ascii_control() || c.is_whitespace())
    {
        return false;
    }
    let Some((scheme_raw, after_scheme)) = raw.split_once("://") else {
        return false;
    };
    let scheme = scheme_raw.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return false;
    }
    let authority = after_scheme.split(['/', '?']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let (host, port_opt): (String, Option<&str>) = if let Some(rest) = authority.strip_prefix('[') {
        let Some((ip_part, tail)) = rest.split_once(']') else {
            return false;
        };
        let port = if tail.is_empty() {
            None
        } else if let Some(p) = tail.strip_prefix(':') {
            Some(p)
        } else {
            return false;
        };
        (format!("[{}]", ip_part.to_ascii_lowercase()), port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        if h.contains(':') {
            return false;
        }
        (h.to_ascii_lowercase(), Some(p))
    } else {
        (authority.to_ascii_lowercase(), None)
    };
    if host.is_empty() {
        return false;
    }
    if let Some(p_str) = port_opt {
        if p_str.is_empty() || !p_str.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        let Ok(port) = p_str.parse::<u16>() else {
            return false;
        };
        if port == 0 {
            return false;
        }
    }
    if matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]") {
        return true;
    }
    if scheme != "https" {
        return false;
    }
    matches!(
        host.as_str(),
        "oauth-redirect.googleusercontent.com"
            | "oauth-redirect-sandbox.googleusercontent.com"
            | "oauth-redirect-test.googleusercontent.com"
            | "oauth-redirect.google.com"
            | "gemini.google.com"
            | "aistudio.google.com"
            | "accounts.google.com"
            | "oauth2.googleapis.com"
            | "vertexaisearch.cloud.google.com"
            | "claude.ai"
            | "chatgpt.com"
            | "chat.openai.com"
    )
}

fn token_has_current_epoch(entry: &Value) -> bool {
    entry.get("authEpoch").and_then(|v| v.as_u64()) == Some(CURRENT_AUTH_EPOCH)
}

fn normalize_oauth_scope(scope: &str) -> &str {
    let trimmed = scope.trim();
    if trimmed.is_empty() { DEFAULT_OAUTH_SCOPE } else { trimmed }
}

fn token_expires_at(entry: &Value) -> f64 {
    entry.get("expiresAt").and_then(|v| v.as_f64()).unwrap_or(0.0)
}

fn token_str_field<'a>(entry: &'a Value, key: &str) -> &'a str {
    entry.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn token_is_active(entry: &Value, now: f64) -> bool {
    token_expires_at(entry) > now
}

fn token_in_grace(entry: &Value, now: f64) -> bool {
    now <= entry.get("prevGraceUntil").and_then(|v| v.as_f64()).unwrap_or(0.0)
}

fn token_client_matches(entry: &Value, client_id: &str) -> bool {
    let stored_cid = token_str_field(entry, "clientId");
    !stored_cid.is_empty() && !client_id.is_empty() && stored_cid == client_id
}

fn format_oauth_token_response(access: &str, refresh: &str, expires_in: i64, scope: &str) -> Value {
    json!({
        "access_token": access,
        "token_type": "Bearer",
        "expires_in": expires_in,
        "refresh_token": refresh,
        "scope": scope,
    })
}

fn parse_scope_vec(entry: &Value) -> Vec<String> {
    let raw = token_str_field(entry, "scope").trim();
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split_whitespace().map(str::to_string).collect()
}

fn new_oauth_access_token() -> String {
    format!("pet_at_{}", random_urlsafe_token(32))
}

fn new_oauth_refresh_token() -> String {
    format!("pet_rt_{}", random_urlsafe_token(32))
}

fn build_auth_code_record(
    client_id: &str,
    redirect_uri: &str,
    scope: &str,
    code_challenge: &str,
    code_challenge_method: &str,
    resource: &str,
    now: f64,
) -> Value {
    json!({
        "client_id": client_id,
        "redirect_uri": redirect_uri,
        "scope": normalize_oauth_scope(scope),
        "code_challenge": code_challenge,
        "code_challenge_method": code_challenge_method,
        "resource": resource,
        "authEpoch": CURRENT_AUTH_EPOCH,
        "expiresAt": now + OAUTH_CODE_TTL_SEC,
    })
}

fn build_token_record(client_id: &str, access_tok: &str, refresh_tok: &str, scope: &str, now: f64) -> Value {
    json!({
        "accessToken": access_tok,
        "refreshToken": refresh_tok,
        "clientId": client_id,
        "scope": scope,
        "authEpoch": CURRENT_AUTH_EPOCH,
        "createdAt": now,
        "expiresAt": now + OAUTH_ACCESS_TTL_SEC,
    })
}

fn token_effective_last_used(entry: &Value, last_used: &HashMap<String, f64>) -> f64 {
    let key = token_str_field(entry, "accessToken");
    if let Some(&ts) = last_used.get(key) {
        return ts;
    }
    entry.get("createdAt").and_then(|v| v.as_f64()).unwrap_or(0.0)
}

/// Evicts least-recently-used OAuth tokens (using RAM `last_used` with `createdAt` fallback)
/// until `tokens.len() <= max_tokens`. Index 0 (the freshly inserted token) is protected.
fn evict_lru_oauth_tokens(tokens: &mut Vec<Value>, last_used: &HashMap<String, f64>, max_tokens: usize) {
    if max_tokens == 0 {
        tokens.clear();
        return;
    }
    while tokens.len() > max_tokens {
        if let Some((victim_idx, _)) = tokens
            .iter()
            .enumerate()
            .skip(1)
            .min_by(|(_, a), (_, b)| {
                token_effective_last_used(a, last_used)
                    .total_cmp(&token_effective_last_used(b, last_used))
            })
        {
            tokens.remove(victim_idx);
        } else {
            tokens.pop();
        }
    }
}

fn rotate_token_entry(entry: &mut Value, old_refresh: String, new_access: &str, new_refresh: &str, now: f64) -> Value {
    let old_access = token_str_field(entry, "accessToken").to_string();
    let scope = normalize_oauth_scope(token_str_field(entry, "scope")).to_string();
    entry["prevAccessToken"] = Value::String(old_access);
    entry["prevRefreshToken"] = Value::String(old_refresh);
    entry["prevGraceUntil"] = json!(now + OAUTH_REFRESH_GRACE_SECS);
    entry["accessToken"] = Value::String(new_access.to_string());
    entry["refreshToken"] = Value::String(new_refresh.to_string());
    entry["expiresAt"] = json!(now + OAUTH_ACCESS_TTL_SEC);
    entry["updatedAt"] = json!(now);
    entry["authEpoch"] = json!(CURRENT_AUTH_EPOCH);
    format_oauth_token_response(new_access, new_refresh, OAUTH_ACCESS_TTL_SEC as i64, &scope)
}

fn grace_token_response(entry: &Value, now: f64) -> Value {
    let cur_access = token_str_field(entry, "accessToken");
    let cur_refresh = token_str_field(entry, "refreshToken");
    let expires_at = entry.get("expiresAt").and_then(|v| v.as_f64()).unwrap_or(now + OAUTH_ACCESS_TTL_SEC);
    let expires_in = (expires_at - now).clamp(1.0, OAUTH_ACCESS_TTL_SEC) as i64;
    let scope = normalize_oauth_scope(token_str_field(entry, "scope"));
    format_oauth_token_response(cur_access, cur_refresh, expires_in, scope)
}

impl AssistantStore {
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
        let rec = build_auth_code_record(
            client_id, redirect_uri, scope, code_challenge, code_challenge_method, resource, now,
        );
        let mut guard = self.lock_inner();
        guard.auth_codes.retain(|_, v| token_is_active(v, now));
        guard.auth_codes.insert(code.clone(), rec);
        code
    }

    pub fn consume_auth_code(&self, code: &str) -> Option<Value> {
        let now = now_epoch_f64();
        let rec = self.lock_inner().auth_codes.remove(code.trim())?;
        token_is_active(&rec, now).then_some(rec)
    }

    pub fn create_token_pair(&self, client_id: &str, scope: &str) -> Value {
        let now = now_epoch_f64();
        let access_tok = new_oauth_access_token();
        let refresh_tok = new_oauth_refresh_token();
        let final_scope = normalize_oauth_scope(scope);
        let record = build_token_record(client_id, &access_tok, &refresh_tok, final_scope, now);
        self.mutate_and_save(|guard| {
            guard.token_last_used.insert(access_tok.clone(), now);
            let last_used_snapshot = guard.token_last_used.clone();
            let mut kept_keys: Vec<String> = Vec::new();
            guard.with_mcp_mut(|mcp| {
                let mut tokens: Vec<Value> = mcp
                    .get("oauthTokens")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|t| token_is_active(t, now))
                    .collect();
                tokens.insert(0, record);
                evict_lru_oauth_tokens(&mut tokens, &last_used_snapshot, MAX_OAUTH_TOKENS);
                kept_keys = tokens
                    .iter()
                    .map(|t| token_str_field(t, "accessToken").to_string())
                    .filter(|k| !k.is_empty())
                    .collect();
                mcp.insert("oauthTokens".into(), Value::Array(tokens));
            });
            guard.token_last_used.retain(|k, _| kept_keys.iter().any(|kept| kept == k));
            ((), true)
        });
        format_oauth_token_response(&access_tok, &refresh_tok, OAUTH_ACCESS_TTL_SEC as i64, final_scope)
    }

    pub fn verify_bearer_token(&self, candidate: &str) -> Option<Vec<String>> {
        let cand = candidate.trim();
        if cand.is_empty() { return None; }
        let now = now_epoch_f64();
        let mut guard = self.lock_inner();
        let mut matched: Option<(String, Vec<String>)> = None;
        {
            let mcp = guard.mcp_obj();
            let master = mcp.get("token").and_then(|v| v.as_str()).unwrap_or("");
            if constant_time_eq_str(cand, master) {
                return Some(FULL_MCP_OAUTH_SCOPE.split_whitespace().map(str::to_string).collect());
            }
            if let Some(tokens) = mcp.get("oauthTokens").and_then(|v| v.as_array()) {
                for t in tokens {
                    if !token_has_current_epoch(t) {
                        continue;
                    }
                    let current_ok = token_is_active(t, now)
                        && constant_time_eq_str(cand, token_str_field(t, "accessToken"));
                    let grace_ok = token_in_grace(t, now)
                        && constant_time_eq_str(cand, token_str_field(t, "prevAccessToken"));
                    if current_ok || grace_ok {
                        matched = Some((token_str_field(t, "accessToken").to_string(), parse_scope_vec(t)));
                        break;
                    }
                }
            }
        }
        if let Some((access_key, scopes)) = matched {
            // RAM-only last_used_at tracking: NEVER acquires save_lock or writes assistant.json.
            if !access_key.is_empty() {
                guard.token_last_used.insert(access_key, now);
            }
            return Some(scopes);
        }
        None
    }

    /// Resolves a valid Bearer token to a stable principal identifier that survives OAuth token rotation.
    pub fn resolve_bearer_principal(&self, candidate: &str) -> Option<String> {
        let cand = candidate.trim();
        if cand.is_empty() {
            return None;
        }
        let now = now_epoch_f64();
        let guard = self.lock_inner();
        let mcp = guard.mcp_obj();
        let master = mcp.get("token").and_then(|v| v.as_str()).unwrap_or("");
        if constant_time_eq_str(cand, master) {
            return Some("master".to_string());
        }
        let tokens = mcp.get("oauthTokens").and_then(|v| v.as_array())?;
        for t in tokens {
            if !token_has_current_epoch(t) {
                continue;
            }
            let current_ok = token_is_active(t, now)
                && constant_time_eq_str(cand, token_str_field(t, "accessToken"));
            let grace_ok = token_in_grace(t, now)
                && constant_time_eq_str(cand, token_str_field(t, "prevAccessToken"));
            if current_ok || grace_ok {
                let client_id = token_str_field(t, "clientId").trim();
                if !client_id.is_empty() {
                    return Some(format!("oauth:{client_id}"));
                }
                return None;
            }
        }
        None
    }

    pub fn lookup_refresh_token_client(&self, refresh_token: &str) -> RefreshTokenLookup {
        let ref_tok = refresh_token.trim();
        if ref_tok.is_empty() { return RefreshTokenLookup::NotFound; }
        let now = now_epoch_f64();
        let guard = self.lock_inner();
        let Some(tokens) = guard.mcp_obj().get("oauthTokens").and_then(|v| v.as_array()) else {
            return RefreshTokenLookup::NotFound;
        };
        for t in tokens {
            let cur_match = constant_time_eq_str(ref_tok, token_str_field(t, "refreshToken"));
            let grace_match = token_in_grace(t, now) && constant_time_eq_str(ref_tok, token_str_field(t, "prevRefreshToken"));
            if cur_match || grace_match {
                if !token_has_current_epoch(t) {
                    return RefreshTokenLookup::StaleEpoch;
                }
                return RefreshTokenLookup::Valid(token_str_field(t, "clientId").to_string());
            }
        }
        RefreshTokenLookup::NotFound
    }

    #[cfg(test)]
    pub fn find_refresh_token_client_id(&self, refresh_token: &str) -> Option<String> {
        match self.lookup_refresh_token_client(refresh_token) {
            RefreshTokenLookup::Valid(cid) => Some(cid),
            RefreshTokenLookup::StaleEpoch | RefreshTokenLookup::NotFound => None,
        }
    }

    pub fn refresh_access_token(&self, refresh_token: &str, client_id: &str) -> Option<Value> {
        let ref_tok = refresh_token.trim();
        if ref_tok.is_empty() { return None; }
        let now = now_epoch_f64();
        let new_access = new_oauth_access_token();
        let new_refresh = new_oauth_refresh_token();

        self.mutate_and_save(|guard| {
            let mut rotated_old_access: Option<String> = None;
            let outcome = guard.with_mcp_mut(|mcp| {
                let tokens = mcp.get_mut("oauthTokens").and_then(|v| v.as_array_mut())?;
                for t in tokens.iter_mut() {
                    let stored_ref = token_str_field(t, "refreshToken").to_string();
                    if constant_time_eq_str(ref_tok, &stored_ref) {
                        if !token_has_current_epoch(t) || !token_client_matches(t, client_id) {
                            return Some((None, false));
                        }
                        let old_acc = token_str_field(t, "accessToken").to_string();
                        rotated_old_access = Some(old_acc);
                        return Some((Some(rotate_token_entry(t, stored_ref, &new_access, &new_refresh, now)), true));
                    }
                    if token_in_grace(t, now) && constant_time_eq_str(ref_tok, token_str_field(t, "prevRefreshToken")) {
                        if !token_has_current_epoch(t) || !token_client_matches(t, client_id) {
                            return Some((None, false));
                        }
                        return Some((Some(grace_token_response(t, now)), false));
                    }
                }
                None
            }).flatten();
            if let Some(old_acc) = rotated_old_access {
                if !old_acc.is_empty() {
                    guard.token_last_used.remove(&old_acc);
                }
                guard.token_last_used.insert(new_access.clone(), now);
            }
            outcome.unwrap_or((None, false))
        })
    }

    /// P04 (RFC 7009): Revokes a single OAuth access or refresh token. Returns true if found and removed.
    pub fn revoke_oauth_token(&self, candidate: &str) -> bool {
        let cand = candidate.trim();
        if cand.is_empty() {
            return false;
        }
        self.mutate_and_save(|guard| {
            let mut removed_access = Vec::new();
            let removed = guard
                .with_mcp_mut(|mcp| {
                    let Some(tokens) = mcp.get_mut("oauthTokens").and_then(|v| v.as_array_mut()) else {
                        return false;
                    };
                    let before = tokens.len();
                    tokens.retain(|t| {
                        let m = constant_time_eq_str(cand, token_str_field(t, "accessToken"))
                            || constant_time_eq_str(cand, token_str_field(t, "refreshToken"))
                            || constant_time_eq_str(cand, token_str_field(t, "prevAccessToken"));
                        if m {
                            let acc = token_str_field(t, "accessToken").to_string();
                            if !acc.is_empty() {
                                removed_access.push(acc);
                            }
                        }
                        !m
                    });
                    tokens.len() < before
                })
                .unwrap_or(false);
            for acc in removed_access {
                guard.token_last_used.remove(&acc);
            }
            (removed, removed)
        })
    }

    pub fn revoke_all_oauth(&self) -> usize {
        self.mutate_and_save(|guard| {
            guard.token_last_used.clear();
            let cnt = guard.with_mcp_mut(|mcp| {
                let c = mcp.get("oauthTokens").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
                mcp.insert("oauthTokens".into(), json!([]));
                c
            }).unwrap_or(0);
            (cnt, true)
        })
    }

    pub fn oauth_connected_count(&self) -> usize {
        let now = now_epoch_f64();
        self.lock_inner().mcp_obj().get("oauthTokens").and_then(|v| v.as_array()).map(|arr| {
            arr.iter().filter(|t| token_is_active(t, now)).count()
        }).unwrap_or(0)
    }

    pub fn full_mcp_oauth_scope() -> &'static str {
        FULL_MCP_OAUTH_SCOPE
    }

    /// M4-2: Enforces `CURRENT_AUTH_EPOCH`. When `mcp.authEpoch != CURRENT_AUTH_EPOCH`, wipes
    /// stale OAuth tokens, auth codes, legacy migration markers, and persisted `<rt_dir>/mcp_sessions.json`
    /// while preserving valid DCR `oauthClients`. Must be called BEFORE `load_mcp_sessions()`.
    pub fn ensure_current_auth_epoch(&self) -> usize {
        if self.lock_inner().mcp_obj().get("authEpoch").and_then(|v| v.as_u64()) == Some(CURRENT_AUTH_EPOCH) {
            return 0;
        }
        let (wiped_count, changed) = self.mutate_and_save(|guard| {
            if guard.mcp_obj().get("authEpoch").and_then(|v| v.as_u64()) == Some(CURRENT_AUTH_EPOCH) {
                return ((0usize, false), false);
            }
            let mut wiped = guard.auth_codes.len();
            guard.auth_codes.clear();
            guard.token_last_used.clear();
            guard.with_mcp_mut(|mcp| {
                wiped += mcp.get("oauthTokens").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
                mcp.insert("oauthTokens".into(), json!([]));
                if let Some(Value::Object(old_codes)) = mcp.remove("oauthCodes") {
                    wiped += old_codes.len();
                }
                mcp.remove("scopesMigratedV0814");
                mcp.remove("mcpSessions");
                if let Some(clients) = mcp.get_mut("oauthClients").and_then(|v| v.as_object_mut()) {
                    let before = clients.len();
                    clients.retain(|cid, rec| {
                        !cid.trim().is_empty()
                            && rec
                                .get("redirect_uris")
                                .and_then(|v| v.as_array())
                                .is_some_and(|uris| {
                                    !uris.is_empty()
                                        && uris.iter().all(|u| {
                                            u.as_str().is_some_and(is_allowed_oauth_redirect_uri)
                                        })
                                })
                    });
                    wiped += before.saturating_sub(clients.len());
                }
                mcp.insert("authEpoch".into(), json!(CURRENT_AUTH_EPOCH));
            });
            ((wiped, true), true)
        });
        if !changed {
            return 0;
        }
        let cleared_sess = self.sessions.clear_all();
        crate::core::record_diagnostic(
            "mcp",
            &format!(
                "WARN: authEpoch bumped to {}; wiped {} stale OAuth/client records and {} persisted sessions",
                CURRENT_AUTH_EPOCH, wiped_count, cleared_sess
            ),
        );
        wiped_count + cleared_sess
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{new_id, MAX_MCP_SESSIONS};

    #[test]
    fn test_m17_caps_and_lru_eviction_uses_ram_last_used() {
        assert_eq!(MAX_OAUTH_TOKENS, 256);
        assert_eq!(MAX_MCP_SESSIONS, 2048);

        let mut tokens = vec![
            build_token_record("c_new", "at_new", "rt_new", "pet:read", 100.0),
            build_token_record("c_old_active", "at_old_active", "rt_1", "pet:read", 10.0),
            build_token_record("c_mid_idle", "at_mid_idle", "rt_2", "pet:read", 50.0),
        ];
        let mut last_used = HashMap::new();
        // `at_old_active` was created earliest (10.0) but used most recently (95.0) -> must survive.
        last_used.insert("at_old_active".to_string(), 95.0);

        evict_lru_oauth_tokens(&mut tokens, &last_used, 2);
        let ids: Vec<&str> = tokens.iter().map(|t| token_str_field(t, "accessToken")).collect();
        assert_eq!(ids, vec!["at_new", "at_old_active"]);
    }

    #[test]
    fn test_m17_verify_bearer_token_updates_ram_last_used_without_disk_write() {
        let dir = std::env::temp_dir().join(format!("rust_pet_m17_{}", new_id("m17")));
        let _ = std::fs::create_dir_all(&dir);
        let store = AssistantStore::load(&dir);
        let pair = store.create_token_pair("cli_1", "pet:read");
        let access = pair["access_token"].as_str().unwrap().to_string();
        let rev_before = store.lock_inner().rev;
        store.lock_inner().token_last_used.clear();

        let scopes = store.verify_bearer_token(&access).expect("token should verify");
        assert_eq!(scopes, vec!["pet:read"]);
        assert!(store.lock_inner().token_last_used.contains_key(&access));
        assert_eq!(
            store.lock_inner().rev,
            rev_before,
            "verify_bearer_token must be RAM-only and never bump store rev / write disk"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_qa_p2_refresh_access_token_updates_ram_last_used_and_removes_old_key() {
        let dir = std::env::temp_dir().join(format!("rust_pet_qap2_{}", new_id("rf")));
        let _ = std::fs::create_dir_all(&dir);
        let store = AssistantStore::load(&dir);
        let pair = store.create_token_pair("cli_rf", "pet:read");
        let old_access = pair["access_token"].as_str().unwrap().to_string();
        let refresh = pair["refresh_token"].as_str().unwrap().to_string();
        assert!(store.lock_inner().token_last_used.contains_key(&old_access));

        let rotated = store
            .refresh_access_token(&refresh, "cli_rf")
            .expect("refresh should succeed");
        let new_access = rotated["access_token"].as_str().unwrap().to_string();
        assert_ne!(old_access, new_access);
        let guard = store.lock_inner();
        assert!(!guard.token_last_used.contains_key(&old_access));
        assert!(guard.token_last_used.contains_key(&new_access));
        drop(guard);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
