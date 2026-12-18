use std::sync::{mpsc, Arc};

use serde_json::{json, Map};

use super::super::{lock_mutex, McpState};
use super::schema::mcp_tools_schema_ref;
use super::{execute_tool, has_tool_scope, mcp_tools_schema};
use crate::core::assistant::{new_id, AssistantStore};

fn mk_state() -> McpState {
    let dir = std::env::temp_dir().join(format!("rust_pet_tools_test_{}", new_id("t")));
    let _ = std::fs::create_dir_all(&dir);
    let (tx, _rx) = mpsc::channel();
    McpState::new_for_test(Arc::new(AssistantStore::load(&dir)), tx)
}

#[test]
fn test_compact_schema_returns_three_core_tools() {
    let full = mcp_tools_schema_ref().as_array().unwrap().len();
    assert!(full >= 24);
    let thin = mcp_tools_schema(true);
    let names: Vec<&str> = thin
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(names, ["mcp_batch", "ws_read_batch", "bridge_list_tasks"]);
}

#[test]
fn test_mcp_batch_chaining_and_guards() {
    let state = mk_state();
    let scopes = vec!["pet:read".to_string(), "pet:write".to_string()];
    let mut args = Map::new();
    args.insert(
        "steps".into(),
        json!([
            { "tool": "add_note", "args": { "text": "hello batch", "tag": "test" } },
            { "tool": "list_notes", "args": { "query": "$0.note.text" } },
            { "tool": "delete_note", "args": { "id": "${0.note.id}" } }
        ]),
    );
    let out = execute_tool(&state, "mcp_batch", &args, &scopes);
    assert_eq!(out["ok"], true);
    assert_eq!(out["succeeded"], 3);
    assert_eq!(out["results"][1]["count"], 1);
    assert_eq!(out["results"][2]["ok"], true);

    // Nested mcp_batch is rejected and stop_on_error halts execution cleanly
    let mut nested = Map::new();
    nested.insert(
        "steps".into(),
        json!([
            { "tool": "mcp_batch", "args": { "steps": [] } },
            { "tool": "get_pet_status" }
        ]),
    );
    let out2 = execute_tool(&state, "mcp_batch", &nested, &scopes);
    assert_eq!(out2["ok"], false);
    assert_eq!(out2["executed"], 1);
    assert_eq!(out2["skipped"], 1);

    // Read scope cannot run mutating steps inside mcp_batch
    let ro = vec!["pet:read".to_string()];
    let mut denied_batch = Map::new();
    denied_batch.insert("steps".into(), json!([{ "tool": "add_note", "args": { "text": "x" } }]));
    let out3 = execute_tool(&state, "mcp_batch", &denied_batch, &ro);
    assert_eq!(out3["ok"], false);
    assert!(out3["results"][0]["error"].as_str().unwrap_or("").contains("ACCESS_DENIED"));
    assert!(!lock_mutex(&state.tool_logs).is_empty());
}

#[test]
fn test_has_tool_scope_classification() {
    let ro = vec!["pet:read".to_string()];
    let rw = vec!["pet:write".to_string()];
    assert!(has_tool_scope("desktop_observe", &ro));
    assert!(has_tool_scope("desktop_session", &ro));
    assert!(!has_tool_scope("desktop_act", &ro));
    assert!(has_tool_scope("desktop_act", &rw));
}
