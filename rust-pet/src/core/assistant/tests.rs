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
