//! Phase C split: OAuth/CSRF and principal/token verification methods on McpState
//! extracted from bridges/mcp_server/mod.rs into oauth/ (keeping bridges/mcp_server/ at 15/15).

use crate::core::assistant::{now_epoch_f64, random_urlsafe_token};

use super::super::http_transport::HttpRequest;
use super::super::{
    is_pure_loopback_request, lock_mutex, read_rwlock, write_rwlock, McpState, RequestAuth, SessionSecurityState,
    OAUTH_CSRF_TTL_SEC,
};

impl McpState {
    pub(in crate::bridges::mcp_server) fn issue_csrf(&self) -> String {
        const MAX_CSRF_NONCES: usize = 256;
        let now = now_epoch_f64();
        let nonce = random_urlsafe_token(20);
        let mut g = lock_mutex(&self.csrf_nonces);
        g.retain(|_, exp| *exp > now);
        while g.len() >= MAX_CSRF_NONCES {
            if let Some(oldest_key) = g
                .iter()
                .min_by(|(_, a), (_, b)| a.total_cmp(b))
                .map(|(k, _)| k.clone())
            {
                g.remove(&oldest_key);
            } else {
                break;
            }
        }
        g.insert(nonce.clone(), now + OAUTH_CSRF_TTL_SEC);
        nonce
    }

    pub(in crate::bridges::mcp_server) fn consume_csrf(&self, nonce: &str) -> bool {
        let now = now_epoch_f64();
        lock_mutex(&self.csrf_nonces).remove(nonce.trim()).is_some_and(|exp| exp > now)
    }


    /// M1 (`L5-01`): Stable non-reversible principal key derived from caller credential.
    pub(in crate::bridges::mcp_server) fn request_principal_id(&self, req: &HttpRequest) -> String {
        use sha2::{Digest, Sha256};
        let pure_loopback = is_pure_loopback_request(
            req.peer_ip(),
            &req.header("X-Forwarded-For"),
            &req.header("Forwarded"),
            &req.header("CF-Connecting-IP"),
            &req.header("Tailscale-Funnel-Request"),
            &req.header("X-ArkPet-Relay"),
        );
        let mut raw = String::new();
        for (k, v) in req.headers() {
            if k.eq_ignore_ascii_case("Authorization") {
                let val = v.trim();
                if val.len() > 7 && val[..7].eq_ignore_ascii_case("bearer ") {
                    raw = val[7..].trim().to_string();
                    break;
                }
            } else if k.eq_ignore_ascii_case("X-API-Key") && pure_loopback && raw.is_empty() {
                raw = v.trim().to_string();
            }
        }
        if !raw.is_empty() {
            if let Some(stable) = self.store.resolve_bearer_principal(&raw) {
                return stable;
            }
        }
        let digest = Sha256::digest(raw.as_bytes());
        format!("{:x}", digest)[..16].to_string()
    }

    /// M1 (`L5-01`): Composite `(principal_id, session_id)` binding prevents cross-principal hijacking.
    pub(in crate::bridges::mcp_server) fn verify_or_bind_session_principal(&self, session_id: &str, principal_id: &str) -> bool {
        let sid = session_id.trim();
        if sid.is_empty() || principal_id.is_empty() {
            return true;
        }
        {
            let sec = read_rwlock(&self.session_security);
            if let Some(owner) = sec.session_principals.get(sid) {
                return owner == principal_id;
            }
        }
        let mut sec = write_rwlock(&self.session_security);
        if let Some(owner) = sec.session_principals.get(sid) {
            return owner == principal_id;
        }
        if sec.session_principals.len() >= 1024 {
            let now = now_epoch_f64();
            let SessionSecurityState {
                ref active_sessions,
                ref mut session_principals,
                ..
            } = *sec;
            session_principals.retain(|k, _| active_sessions.get(k).is_some_and(|exp| *exp > now));
        }
        sec.session_principals.insert(sid.to_string(), principal_id.to_string());
        true
    }

    /// Read-only check verifying `principal_id` owns an already-bound session without binding.
    /// Allows unbound sessions (e.g., restored from disk after restart before first POST/GET)
    /// while still rejecting mismatched bound principals (`403`).
    pub(in crate::bridges::mcp_server) fn verify_existing_session_principal(&self, session_id: &str, principal_id: &str) -> bool {
        let sid = session_id.trim();
        if sid.is_empty() || principal_id.is_empty() {
            return false;
        }
        let now = now_epoch_f64();
        let sec = read_rwlock(&self.session_security);
        match sec.session_principals.get(sid) {
            Some(owner) => owner == principal_id,
            None => sec.active_sessions.contains_key(sid)
                || !sec.revoked_sessions.get(sid).is_some_and(|&exp| exp > now),
        }
    }

    pub(in crate::bridges::mcp_server) fn verify_request_token(&self, req: &HttpRequest) -> RequestAuth {
        let mut bearer_cand: Option<String> = None;
        let mut api_key_cand: Option<String> = None;
        for (k, v) in req.headers() {
            if k.eq_ignore_ascii_case("Authorization") {
                let val = v.trim();
                if val.len() > 7 && val[..7].eq_ignore_ascii_case("bearer ") {
                    let tok = val[7..].trim();
                    if !tok.is_empty() {
                        bearer_cand = Some(tok.to_string());
                        break;
                    }
                }
            } else if k.eq_ignore_ascii_case("X-API-Key") && api_key_cand.is_none() {
                let tok = v.trim();
                if !tok.is_empty() {
                    api_key_cand = Some(tok.to_string());
                }
            }
        }
        if let Some(cand) = bearer_cand {
            return match self.store.verify_bearer_token(&cand) {
                Some(scopes) => RequestAuth::Authorized(scopes),
                None => RequestAuth::InvalidToken,
            };
        }
        if let Some(api_key) = api_key_cand {
            let pure_loopback = is_pure_loopback_request(
                req.peer_ip(),
                &req.header("X-Forwarded-For"),
                &req.header("Forwarded"),
                &req.header("CF-Connecting-IP"),
                &req.header("Tailscale-Funnel-Request"),
                &req.header("X-ArkPet-Relay"),
            );
            if !pure_loopback {
                return RequestAuth::InvalidToken;
            }
            return match self.store.verify_bearer_token(&api_key) {
                Some(scopes) => RequestAuth::Authorized(scopes),
                None => RequestAuth::InvalidToken,
            };
        }
        RequestAuth::MissingToken
    }

}
