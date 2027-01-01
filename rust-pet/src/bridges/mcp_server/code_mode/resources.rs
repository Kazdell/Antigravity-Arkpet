//! P02: MCP Read-Only Resources (`resources/list` and `resources/read`).

use serde_json::{json, Value};

use super::super::tools::has_tool_scope;
use super::super::McpState;

pub(super) fn list_resources_json() -> Value {
    json!({
        "resources": [
            {
                "uri": "pet://workspace/active",
                "name": "Active Workspace",
                "description": "Currently selected workspace roots and auto-run permissions.",
                "mimeType": "application/json"
            },
            {
                "uri": "pet://mcp/diagnostics",
                "name": "MCP Diagnostics (Redacted)",
                "description": "Redacted recent diagnostics, worker pool, and probe telemetry.",
                "mimeType": "application/json"
            },
            {
                "uri": "pet://jobs/active",
                "name": "Active Background Jobs",
                "description": "List of running and recent workspace background jobs.",
                "mimeType": "application/json"
            },
            {
                "uri": "pet://notes/pinned",
                "name": "Pinned Pet Notes",
                "description": "Pinned notes stored in the local Desktop Pet assistant.",
                "mimeType": "application/json"
            },
            {
                "uri": "pet://swarm/state",
                "name": "Shared Swarm State Board",
                "description": "Live multi-agent task claims and claimed files from swarm_state.json.",
                "mimeType": "application/json"
            }
        ]
    })
}

pub(super) fn read_resource(state: &McpState, uri: &str, scopes: &[String], session_id: &str) -> Result<Value, (i64, String)> {
    // B2-#58 + M1 (L4-26): Dedicated least-privilege tool mapping per resource URI.
    let required_tool = match uri {
        "pet://workspace/active" => "ws_project_info",
        "pet://jobs/active" => "ws_job_list",
        "pet://mcp/diagnostics" => "ws_project_info",
        "pet://notes/pinned" => "list_notes",
        "pet://swarm/state" => "bridge_swarm_state",
        _ => return Err((-32602, format!("Unknown resource URI: {uri}"))),
    };
    if !has_tool_scope(required_tool, scopes) {
        return Err((-32001, format!("ACCESS_DENIED: missing required scope for resource '{uri}'")));
    }

    let payload: Value = match uri {
        "pet://workspace/active" => match state.store.active_workspace() {
            Some(w) => json!({
                "id": w.id,
                "name": w.name,
                "roots": w.roots,
                "allowWrite": w.allow_workspace_write,
                "allowShell": w.allow_workspace_shell,
            }),
            None => json!({ "active": false }),
        },
        "pet://mcp/diagnostics" => {
            let diags: Vec<String> = crate::core::diagnostic_logs()
                .into_iter()
                .map(|s| crate::core::redact_diagnostic_secrets(&s))
                .collect();
            let recent: Vec<Value> = state
                .recent_structured_logs(20)
                .iter()
                .filter_map(|r| serde_json::to_value(r).ok())
                .collect();
            json!({
                "activeSseStreams": state.sse_streams.load(std::sync::atomic::Ordering::Relaxed),
                "lastPublicProbeOk": state.last_public_probe_ok.load(std::sync::atomic::Ordering::Acquire),
                "lastPublicProbeMs": state.last_public_probe_ms.load(std::sync::atomic::Ordering::Acquire),
                "consecutivePublicFails": state.consecutive_public_fails.load(std::sync::atomic::Ordering::Acquire),
                "lastPublicProbeError": crate::bridges::mcp_server::lock_mutex(&state.last_public_probe_error).clone(),
                "lastPublicProbeIp": crate::bridges::mcp_server::lock_mutex(&state.last_public_probe_ip).clone(),
                "diagnostics": diags,
                "recentRequests": recent,
                "latencySummary": state.trace_summary_json(),
                "resourceGuard": super::guard::resource_guard_snapshot(state),
            })
        }
        "pet://jobs/active" => redact_jobs_payload(state.job_manager.list_jobs_for_session(session_id)),
        "pet://notes/pinned" => {
            let notes: Vec<Value> = state
                .store
                .list_notes(50)
                .into_iter()
                .filter(|n| n.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false))
                .collect();
            json!({ "count": notes.len(), "notes": notes })
        }
        "pet://swarm/state" => state.store.swarm_snapshot_json(),
        _ => return Err((-32602, format!("Unknown resource URI: {uri}"))),
    };

    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
    Ok(json!({
        "contents": [
            {
                "uri": uri,
                "mimeType": "application/json",
                "text": text
            }
        ]
    }))
}

fn redact_jobs_payload(mut val: Value) -> Value {
    if let Some(jobs) = val.get_mut("jobs").and_then(Value::as_array_mut) {
        for job in jobs {
            let Some(obj) = job.as_object_mut() else {
                continue;
            };
            if let Some(cmd) = obj.get("command").and_then(Value::as_str) {
                let redacted = redact_command_preview(cmd);
                obj.insert("command".into(), Value::String(redacted));
            }
        }
    }
    val
}

fn redact_url_credentials(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find("://") {
        let after_scheme = pos + 3;
        out.push_str(&rest[..after_scheme]);
        let tail = &rest[after_scheme..];
        let auth_end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '"' | '\''))
            .unwrap_or(tail.len());
        let authority = &tail[..auth_end];
        if let Some(at_idx) = authority.rfind('@') {
            if authority[..at_idx].contains(':') {
                out.push_str("[REDACTED]@");
                out.push_str(&authority[at_idx + 1..]);
                rest = &tail[auth_end..];
                continue;
            }
        }
        out.push_str(authority);
        rest = &tail[auth_end..];
    }
    out.push_str(rest);
    out
}

fn consume_secret_value(bytes: &[u8], start: usize) -> usize {
    let mut j = start;
    if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
        let q = bytes[j];
        j += 1;
        while j < bytes.len() && bytes[j] != q {
            j += 1;
        }
        if j < bytes.len() {
            j += 1;
        }
    } else {
        while j < bytes.len()
            && !bytes[j].is_ascii_whitespace()
            && !matches!(bytes[j], b'"' | b'\'' | b';' | b'&' | b'|')
        {
            j += 1;
        }
    }
    j
}

pub(in crate::bridges::mcp_server) fn redact_command_preview(cmd: &str) -> String {
    const EXTRA_SECRET_KEYS: &[&str] = &[
        "api_key",
        "apikey",
        "api-key",
        "secret",
        "password",
        "passwd",
        "pwd",
        "token",
        "key",
    ];
    const SPACE_VALUE_FLAGS: &[&str] = &[
        "--password",
        "--passwd",
        "--token",
        "--secret",
        "--api-key",
        "--apikey",
        "bearer",
    ];
    let pass0 = redact_url_credentials(cmd);
    let pass1 = crate::core::redact_diagnostic_secrets(&pass0);
    let bytes = pass1.as_bytes();
    let mut out = String::with_capacity(pass1.len());
    let mut i = 0;
    while i < bytes.len() {
        let mut matched = false;
        let at_boundary = i == 0
            || (!bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_' && bytes[i - 1] != b'-');
        if at_boundary {
            for &flag in SPACE_VALUE_FLAGS {
                let flen = flag.len();
                if i + flen < bytes.len()
                    && bytes[i..i + flen].eq_ignore_ascii_case(flag.as_bytes())
                    && bytes[i + flen].is_ascii_whitespace()
                {
                    let mut j = i + flen;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    let val_start = j;
                    let val_end = consume_secret_value(bytes, val_start);
                    if val_end > val_start {
                        out.push_str(&pass1[i..val_start]);
                        out.push_str("[REDACTED]");
                        i = val_end;
                        matched = true;
                        break;
                    }
                }
            }
        }
        if !matched && (i == 0 || (!bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_')) {
            for &kw in EXTRA_SECRET_KEYS {
                let klen = kw.len();
                if i + klen < bytes.len()
                    && bytes[i..i + klen].eq_ignore_ascii_case(kw.as_bytes())
                {
                    let mut j = i + klen;
                    while j < bytes.len() && bytes[j] == b' ' {
                        j += 1;
                    }
                    if j < bytes.len() && (bytes[j] == b'=' || bytes[j] == b':') {
                        j += 1;
                        while j < bytes.len() && bytes[j] == b' ' {
                            j += 1;
                        }
                        let val_start = j;
                        let val_end = consume_secret_value(bytes, val_start);
                        if val_end > val_start {
                            out.push_str(&pass1[i..val_start]);
                            out.push_str("[REDACTED]");
                            i = val_end;
                            matched = true;
                            break;
                        }
                    }
                }
            }
        }
        if !matched {
            let Some(ch) = pass1[i..].chars().next() else {
                break;
            };
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::assistant::AssistantStore;
    use std::sync::{mpsc, Arc};

    #[test]
    fn test_p02_resources_list_and_read_with_scope_enforcement() {
        let dir = std::env::temp_dir().join(format!("rust_pet_p02_res_{}", crate::core::assistant::new_id("r")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(store, tx);

        let list = list_resources_json();
        assert_eq!(list["resources"].as_array().map(|a| a.len()), Some(5));

        // pet:read can read diagnostics & pinned notes, NOT workspace/active or jobs/active
        let read_only = vec!["pet:read".to_string()];
        assert!(read_resource(&state, "pet://mcp/diagnostics", &read_only, "sess_test").is_err());
        let diag_res = read_resource(&state, "pet://mcp/diagnostics", &["ws:read".to_string()], "sess_test").expect("diagnostics resource");
        let diag_txt = diag_res["contents"][0]["text"].as_str().unwrap_or("");
        assert!(diag_txt.contains("latencySummary"));
        assert!(diag_txt.contains("resourceGuard"));
        assert!(read_resource(&state, "pet://notes/pinned", &read_only, "sess_test").is_ok());
        assert!(read_resource(&state, "pet://workspace/active", &read_only, "sess_test").is_err());
        assert!(read_resource(&state, "pet://jobs/active", &read_only, "sess_test").is_err());

        // B2-#58: ws:read can read workspace/active and jobs/active, NOT notes/pinned
        let ws_read = vec!["ws:read".to_string()];
        assert!(read_resource(&state, "pet://jobs/active", &ws_read, "sess_test").is_ok());
        assert!(read_resource(&state, "pet://workspace/active", &ws_read, "sess_test").is_ok());
        assert!(read_resource(&state, "pet://notes/pinned", &ws_read, "sess_test").is_err());

        // desktop:read cannot read jobs/active or notes/pinned
        let desktop_read = vec!["desktop:read".to_string()];
        assert!(read_resource(&state, "pet://jobs/active", &desktop_read, "sess_test").is_err());
        assert!(read_resource(&state, "pet://notes/pinned", &desktop_read, "sess_test").is_err());

        // full OAuth scope can read all 5 resources
        let full: Vec<String> = crate::core::assistant::AssistantStore::full_mcp_oauth_scope().split_whitespace().map(str::to_string).collect();
        assert!(read_resource(&state, "pet://workspace/active", &full, "sess_test").is_ok());
        assert!(read_resource(&state, "pet://jobs/active", &full, "sess_test").is_ok());
        assert!(read_resource(&state, "pet://swarm/state", &full, "sess_test").is_ok());
        assert!(read_resource(&state, "pet://unknown/uri", &full, "sess_test").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_b2_58_jobs_active_redacts_command_secrets() {
        let raw = json!({
            "ok": true,
            "count": 2,
            "jobs": [
                {
                    "jobId": "job_1",
                    "command": "curl -H 'Authorization: Bearer super_secret_tok_999' https://example.com?api_key=abc123xyz",
                    "status": "running"
                },
                {
                    "jobId": "job_2",
                    "command": "cargo test --lib",
                    "status": "completed"
                }
            ]
        });
        let redacted = redact_jobs_payload(raw);
        let cmd0 = redacted["jobs"][0]["command"].as_str().unwrap_or("");
        assert!(!cmd0.contains("super_secret_tok_999"), "Bearer secret leaked: {cmd0}");
        assert!(!cmd0.contains("abc123xyz"), "api_key secret leaked: {cmd0}");
        assert!(cmd0.contains("[REDACTED]"), "Expected [REDACTED] marker: {cmd0}");
        assert_eq!(redacted["jobs"][1]["command"], "cargo test --lib");
    }
}
