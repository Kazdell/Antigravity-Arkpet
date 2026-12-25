use serde_json::{json, Value};

use super::{
    constant_time_eq_str, now_epoch_f64, random_urlsafe_token, AssistantStore, MAX_OAUTH_TOKENS,
    OAUTH_ACCESS_TTL_SEC, OAUTH_CODE_TTL_SEC,
};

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
