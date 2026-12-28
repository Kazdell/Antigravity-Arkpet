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
    // Wave 8: previous access token remains valid during the 60s grace window
    assert!(store.verify_bearer_token(at).is_some());
    assert!(store.verify_bearer_token(new_at).is_some());
    assert_eq!(store.revoke_all_oauth(), 1);
    assert_eq!(store.oauth_connected_count(), 0);
    // Revoke immediately invalidates both current and grace-window tokens
    assert!(store.verify_bearer_token(at).is_none());
    assert!(store.verify_bearer_token(new_at).is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_oauth_5_thread_refresh_race_and_grace_expiry() {
    use std::sync::Barrier;

    let dir = temp_dir("oauth_race");
    let store = Arc::new(AssistantStore::load(&dir));
    let pair = store.create_token_pair("pet_cli_race", "pet:read pet:write");
    let at1 = pair["access_token"].as_str().unwrap().to_string();
    let rt1 = pair["refresh_token"].as_str().unwrap().to_string();

    let barrier = Arc::new(Barrier::new(5));
    let mut handles = Vec::new();
    for _ in 0..5 {
        let st = Arc::clone(&store);
        let b = Arc::clone(&barrier);
        let rt = rt1.clone();
        handles.push(std::thread::spawn(move || {
            b.wait();
            assert_eq!(st.find_refresh_token_client_id(&rt).as_deref(), Some("pet_cli_race"));
            st.refresh_access_token(&rt, "pet_cli_race")
        }));
    }

    let results: Vec<Value> = handles
        .into_iter()
        .map(|h| h.join().unwrap().expect("all 5 concurrent refreshes must succeed"))
        .collect();

    let first_at2 = results[0]["access_token"].as_str().unwrap().to_string();
    let first_rt2 = results[0]["refresh_token"].as_str().unwrap().to_string();
    assert_ne!(first_at2, at1);
    assert_ne!(first_rt2, rt1);
    for r in &results {
        assert_eq!(r["access_token"].as_str().unwrap(), first_at2);
        assert_eq!(r["refresh_token"].as_str().unwrap(), first_rt2);
    }

    // Both old and new access tokens work during grace window
    assert!(store.verify_bearer_token(&at1).is_some());
    assert!(store.verify_bearer_token(&first_at2).is_some());
    assert_eq!(store.find_refresh_token_client_id(&rt1).as_deref(), Some("pet_cli_race"));

    // Simulate grace expiry by setting prevGraceUntil in the past
    store.mutate_and_save(|guard| {
        guard.with_mcp_mut(|mcp| {
            if let Some(arr) = mcp.get_mut("oauthTokens").and_then(|v| v.as_array_mut()) {
                for t in arr.iter_mut() {
                    t["prevGraceUntil"] = json!(now_epoch_f64() - 1.0);
                }
            }
        });
        ((), true)
    });
    assert!(store.find_refresh_token_client_id(&rt1).is_none());
    assert!(store.refresh_access_token(&rt1, "pet_cli_race").is_none());
    assert!(store.verify_bearer_token(&at1).is_none());
    assert!(store.verify_bearer_token(&first_at2).is_some());

    // rotateToken clears all OAuth tokens including grace records
    let rotated_again = store.refresh_access_token(&first_rt2, "pet_cli_race").unwrap();
    let at3 = rotated_again["access_token"].as_str().unwrap().to_string();
    assert!(store.verify_bearer_token(&first_at2).is_some());
    store.update_mcp_config(&json!({ "rotateToken": true }));
    assert!(store.verify_bearer_token(&first_at2).is_none());
    assert!(store.verify_bearer_token(&at3).is_none());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_store_concurrent_reads_and_mutate_and_save_no_deadlock_or_corrupt_json() {
    let dir = temp_dir("lock_contention");
    let store = Arc::new(AssistantStore::load(&dir));
    let master_tok = store.get_mcp_config()["token"].as_str().unwrap().to_string();

    let mut handles = Vec::new();
    for _ in 0..10 {
        let st = Arc::clone(&store);
        let tok = master_tok.clone();
        handles.push(std::thread::spawn(move || {
            for _ in 0..40 {
                assert!(st.verify_bearer_token(&tok).is_some());
                let _ = st.active_workspace();
            }
        }));
    }
    for w in 0..5 {
        let st = Arc::clone(&store);
        handles.push(std::thread::spawn(move || {
            for i in 0..15 {
                st.record_mcp_session(&format!("sess_{w}_{i}"));
                let _ = st.add_note(&format!("note {w}-{i}"));
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    let raw = fs::read_to_string(dir.join("assistant.json")).unwrap();
    let parsed: Value = serde_json::from_str(&raw).expect("assistant.json must be valid JSON");
    assert!(parsed["notes"].as_array().unwrap().len() >= 5);
    let sess_raw = fs::read_to_string(dir.join("mcp_sessions.json")).unwrap();
    let sess_parsed: Value = serde_json::from_str(&sess_raw).expect("mcp_sessions.json must be valid JSON");
    assert!(sess_parsed.as_object().unwrap().len() >= 5);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_store_backward_compat_and_tunnel_desired_persistence() {
    let dir = temp_dir("tunnel_persist");
    // Write legacy assistant.json without tunnelDesired / lastTailscaleDns
    let legacy = json!({
        "version": 1,
        "notes": [],
        "reminders": [],
        "mcp": { "enabled": true, "port": 37918, "token": "legacy_tok_1234567890" }
    });
    fs::write(dir.join("assistant.json"), serde_json::to_string_pretty(&legacy).unwrap()).unwrap();

    let store = AssistantStore::load(&dir);
    assert!(!store.get_tunnel_desired());
    assert_eq!(store.get_last_tailscale_dns(), "");

    store.set_tunnel_desired(true);
    store.set_last_tailscale_dns("mybox.tailnet.ts.net");

    let reloaded = AssistantStore::load(&dir);
    assert!(reloaded.get_tunnel_desired());
    assert_eq!(reloaded.get_last_tailscale_dns(), "mybox.tailnet.ts.net");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_w9_2_secret_file_denylist_and_template_whitelist() {
    let denied = [
        r"C:\project\.env",
        r"C:\project\.env.local",
        r"C:\project\prod.env",
        r"C:\project\subdir\server.pem",
        r"C:\project\cert.key",
        r"C:\project\wallet.p12",
        r"C:\project\cert.pfx",
        r"C:\project\subdir\id_rsa",
        r"C:\project\id_ed25519",
        r"C:\project\id_ecdsa",
    ];
    for p in denied {
        assert!(path_is_hard_denied(Path::new(p)), "expected denied: {p}");
    }
    let allowed = [
        r"C:\project\.env.example",
        r"C:\project\.env.sample",
        r"C:\project\.env.template",
        r"C:\project\.env.dist",
        r"C:\project\.env.defaults",
        r"C:\project\prod.env.example",
        r"C:\project\id_rsa.pub",
        r"C:\project\id_rsa_test.rs",
    ];
    for p in allowed {
        assert!(!path_is_hard_denied(Path::new(p)), "expected allowed: {p}");
    }
}

#[test]
fn test_w9_6_mcp_stateless_fallback_default_and_persist() {
    let dir = temp_dir("stateless_fallback");
    let store = AssistantStore::load(&dir);
    assert!(store.mcp_stateless_fallback());
    assert_eq!(store.get_mcp_config()["mcpStatelessFallback"], true);

    let updated = store.update_mcp_config(&json!({ "mcpStatelessFallback": false }));
    assert_eq!(updated["mcpStatelessFallback"], false);
    assert!(!store.mcp_stateless_fallback());

    let reloaded = AssistantStore::load(&dir);
    assert!(!reloaded.mcp_stateless_fallback());
    let _ = fs::remove_dir_all(&dir);
}
