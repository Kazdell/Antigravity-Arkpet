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

pub(super) fn read_resource(state: &McpState, uri: &str, scopes: &[String]) -> Result<Value, (i64, String)> {
    let required_tool = match uri {
        "pet://workspace/active" | "pet://jobs/active" => "ws_project_info",
        "pet://mcp/diagnostics" | "pet://notes/pinned" => "get_pet_status",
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
                "diagnostics": diags,
                "recentRequests": recent,
            })
        }
        "pet://jobs/active" => state.job_manager.list_jobs(),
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

        // pet:read can read diagnostics & pinned notes, NOT workspace/active
        let read_only = vec!["pet:read".to_string()];
        assert!(read_resource(&state, "pet://mcp/diagnostics", &read_only).is_ok());
        assert!(read_resource(&state, "pet://notes/pinned", &read_only).is_ok());
        assert!(read_resource(&state, "pet://workspace/active", &read_only).is_err());

        // pet:write can read all 5 resources
        let full = vec!["pet:write".to_string()];
        assert!(read_resource(&state, "pet://workspace/active", &full).is_ok());
        assert!(read_resource(&state, "pet://jobs/active", &full).is_ok());
        assert!(read_resource(&state, "pet://swarm/state", &full).is_ok());
        assert!(read_resource(&state, "pet://unknown/uri", &full).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
