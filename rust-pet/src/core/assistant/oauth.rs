use serde_json::{json, Value};

use super::{
    constant_time_eq_str, now_epoch_f64, random_urlsafe_token, AssistantStore, MAX_OAUTH_TOKENS,
    OAUTH_ACCESS_TTL_SEC, OAUTH_CODE_TTL_SEC, OAUTH_REFRESH_GRACE_SECS,
};

const DEFAULT_OAUTH_SCOPE: &str = "pet:read pet:write";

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
    stored_cid.is_empty() || client_id.is_empty() || stored_cid == client_id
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
    let raw = token_str_field(entry, "scope");
    let eff = if raw.is_empty() { DEFAULT_OAUTH_SCOPE } else { raw };
    eff.split_whitespace().map(str::to_string).collect()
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
        "expiresAt": now + OAUTH_CODE_TTL_SEC,
    })
}

fn build_token_record(client_id: &str, access_tok: &str, refresh_tok: &str, scope: &str, now: f64) -> Value {
    json!({
        "accessToken": access_tok,
        "refreshToken": refresh_tok,
        "clientId": client_id,
        "scope": scope,
        "createdAt": now,
        "expiresAt": now + OAUTH_ACCESS_TTL_SEC,
    })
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
            guard.with_mcp_mut(|mcp| {
                let mut tokens: Vec<Value> = mcp.get("oauthTokens").and_then(|v| v.as_array()).cloned().unwrap_or_default()
                    .into_iter().filter(|t| token_is_active(t, now)).collect();
                tokens.insert(0, record);
                tokens.truncate(MAX_OAUTH_TOKENS);
                mcp.insert("oauthTokens".into(), Value::Array(tokens));
            });
            ((), true)
        });
        format_oauth_token_response(&access_tok, &refresh_tok, OAUTH_ACCESS_TTL_SEC as i64, final_scope)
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
            let current_ok = token_is_active(t, now) && constant_time_eq_str(cand, token_str_field(t, "accessToken"));
            let grace_ok = token_in_grace(t, now) && constant_time_eq_str(cand, token_str_field(t, "prevAccessToken"));
            if current_ok || grace_ok {
                return Some(parse_scope_vec(t));
            }
        }
        None
    }

    pub fn find_refresh_token_client_id(&self, refresh_token: &str) -> Option<String> {
        let ref_tok = refresh_token.trim();
        if ref_tok.is_empty() { return None; }
        let now = now_epoch_f64();
        let guard = self.lock_inner();
        let tokens = guard.mcp_obj().get("oauthTokens").and_then(|v| v.as_array())?;
        for t in tokens {
            let cur_match = constant_time_eq_str(ref_tok, token_str_field(t, "refreshToken"));
            let grace_match = token_in_grace(t, now) && constant_time_eq_str(ref_tok, token_str_field(t, "prevRefreshToken"));
            if cur_match || grace_match {
                return Some(token_str_field(t, "clientId").to_string());
            }
        }
        None
    }

    pub fn refresh_access_token(&self, refresh_token: &str, client_id: &str) -> Option<Value> {
        let ref_tok = refresh_token.trim();
        if ref_tok.is_empty() { return None; }
        let now = now_epoch_f64();
        let new_access = new_oauth_access_token();
        let new_refresh = new_oauth_refresh_token();

        self.mutate_and_save(|guard| {
            let outcome = guard.with_mcp_mut(|mcp| {
                let tokens = mcp.get_mut("oauthTokens").and_then(|v| v.as_array_mut())?;
                for t in tokens.iter_mut() {
                    let stored_ref = token_str_field(t, "refreshToken").to_string();
                    if constant_time_eq_str(ref_tok, &stored_ref) {
                        if !token_client_matches(t, client_id) {
                            return Some((None, false));
                        }
                        return Some((Some(rotate_token_entry(t, stored_ref, &new_access, &new_refresh, now)), true));
                    }
                    if token_in_grace(t, now) && constant_time_eq_str(ref_tok, token_str_field(t, "prevRefreshToken")) {
                        if !token_client_matches(t, client_id) {
                            return Some((None, false));
                        }
                        return Some((Some(grace_token_response(t, now)), false));
                    }
                }
                None
            }).flatten();
            outcome.unwrap_or((None, false))
        })
    }

    pub fn revoke_all_oauth(&self) -> usize {
        self.mutate_and_save(|guard| {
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
}
