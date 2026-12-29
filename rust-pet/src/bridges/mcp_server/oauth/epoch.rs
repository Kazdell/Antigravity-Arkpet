//! M4-2 / M4-3 wire renegotiation constants and HTTP error helpers.

use std::net::TcpStream;

use serde_json::json;

use crate::core::assistant::AssistantStore;

use super::super::http_transport::{public_origin, send_json, HttpRequest};
use super::super::McpState;

pub(in crate::bridges::mcp_server) const AUTH_EPOCH_HEADER: &str = "X-ArkPet-Auth-Epoch";
pub(in crate::bridges::mcp_server) const AUTH_EPOCH_VALUE: &str = "2";
const MIN_PROTOCOL_HEADER: &str = "X-ArkPet-Min-Protocol";
const MIN_PROTOCOL_VALUE: &str = "2025-06-18";
const SUPPORTED_VERSIONS_HEADER: &str = "X-ArkPet-Supported-Versions";
const SUPPORTED_VERSIONS_VALUE: &str = "2025-11-25,2025-06-18";
const RECONNECT_HEADER: &str = "X-ArkPet-Reconnect";
const RECONNECT_VALUE: &str = "reinitialize";
const PROTOCOL_VERSION_HEADER: &str = "X-ArkPet-Protocol-Version";

pub(in crate::bridges::mcp_server) fn wire_error_headers(stale_session: bool) -> [(&'static str, &'static str); 3] {
    if stale_session {
        [
            (AUTH_EPOCH_HEADER, AUTH_EPOCH_VALUE),
            (PROTOCOL_VERSION_HEADER, MIN_PROTOCOL_VALUE),
            (RECONNECT_HEADER, RECONNECT_VALUE),
        ]
    } else {
        [
            (MIN_PROTOCOL_HEADER, MIN_PROTOCOL_VALUE),
            (SUPPORTED_VERSIONS_HEADER, SUPPORTED_VERSIONS_VALUE),
            (RECONNECT_HEADER, RECONNECT_VALUE),
        ]
    }
}

pub(in crate::bridges::mcp_server) fn send_unauthorized_epoch(
    req: HttpRequest,
    state: &McpState,
    bound_port: u16,
    invalid_token: bool,
    origin_hdr: &str,
    extra_origins: &[String],
) -> Option<TcpStream> {
    let prm = format!(
        "{}/.well-known/oauth-protected-resource",
        public_origin(&req, state, bound_port)
    );
    let scope = AssistantStore::full_mcp_oauth_scope();
    let www_auth = if invalid_token {
        format!("Bearer error=\"invalid_token\", resource_metadata=\"{prm}\", scope=\"{scope}\"")
    } else {
        format!("Bearer resource_metadata=\"{prm}\", scope=\"{scope}\"")
    };
    let desc = if invalid_token {
        "Token invalid or authEpoch expired; re-authorization required"
    } else {
        "OAuth Bearer token required"
    };
    let body = json!({ "error": "invalid_token", "error_description": desc });
    send_json(
        req,
        401,
        &body,
        origin_hdr,
        extra_origins,
        &[
            ("WWW-Authenticate", www_auth.as_str()),
            (AUTH_EPOCH_HEADER, AUTH_EPOCH_VALUE),
        ],
    )
}

pub(in crate::bridges::mcp_server) fn send_insufficient_scope(
    req: HttpRequest,
    state: &McpState,
    bound_port: u16,
    required_scope: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> Option<TcpStream> {
    let prm = format!(
        "{}/.well-known/oauth-protected-resource",
        public_origin(&req, state, bound_port)
    );
    let www_auth = format!(
        "Bearer error=\"insufficient_scope\", scope=\"{required_scope}\", resource_metadata=\"{prm}\""
    );
    let body = json!({
        "error": "insufficient_scope",
        "error_description": format!("Required OAuth scope: {required_scope}"),
    });
    send_json(
        req,
        403,
        &body,
        origin_hdr,
        extra_origins,
        &[
            ("WWW-Authenticate", www_auth.as_str()),
            (AUTH_EPOCH_HEADER, AUTH_EPOCH_VALUE),
        ],
    )
}

pub(in crate::bridges::mcp_server) fn send_refresh_epoch_expired(
    req: HttpRequest,
    origin_hdr: &str,
    extra_origins: &[String],
) -> Option<TcpStream> {
    send_json(
        req,
        400,
        &json!({
            "error": "invalid_grant",
            "error_description": "auth_epoch expired; re-authorization required"
        }),
        origin_hdr,
        extra_origins,
        &[(AUTH_EPOCH_HEADER, AUTH_EPOCH_VALUE)],
    )
}
