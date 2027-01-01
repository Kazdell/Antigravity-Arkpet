use super::*;
use crate::bridges::mcp_server::http_transport::is_valid_mcp_host;

fn mk_store(tag: &str) -> (std::path::PathBuf, Arc<AssistantStore>) {
    let dir = std::env::temp_dir().join(format!(
        "rust_pet_tunnel_test_{tag}_{}",
        crate::core::assistant::new_id("t")
    ));
    let _ = std::fs::create_dir_all(&dir);
    (dir.clone(), Arc::new(AssistantStore::load(&dir)))
}

#[test]
fn test_tailscale_stale_cache_preserves_active_state_during_refresh() {
    let (dir, store) = mk_store("stale");
    let mgr = TailscaleFunnelManager::new(store, Arc::new(AtomicU64::new(1)), Arc::new(AtomicBool::new(false)));
    {
        let mut g = lock_mutex(&mgr.inner);
        g.cache_port = 37918;
        g.last_dns_name = "mybox.tailnet.ts.net".to_string();
        g.last_funnel_active = true;
        g.cached = None;
    }
    let st = mgr.stale_or_empty(37918).unwrap();
    assert_eq!(st["state"], "running");
    assert_eq!(st["dnsName"], "mybox.tailnet.ts.net");
    assert_eq!(st["publicOrigin"], "https://mybox.tailnet.ts.net");
    {
        let mut g = lock_mutex(&mgr.inner);
        g.last_funnel_active = false;
    }
    let st2 = mgr.stale_or_empty(37918).unwrap();
    assert_eq!(st2["state"], "stopped");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_tailscale_stop_clears_intent_and_active_immediately() {
    let (dir, store) = mk_store("stop");
    store.set_tunnel_desired(true);
    let mgr = TailscaleFunnelManager::new(Arc::clone(&store), Arc::new(AtomicU64::new(1)), Arc::new(AtomicBool::new(false)));
    assert!(mgr.user_desired_funnel.load(Ordering::Acquire));
    {
        let mut g = lock_mutex(&mgr.inner);
        g.last_dns_name = "mybox.tailnet.ts.net".to_string();
        g.last_funnel_active = true;
        g.consecutive_failures = 2;
    }
    mgr.reset_state_on_stop();
    assert!(!mgr.user_desired_funnel.load(Ordering::Acquire));
    assert!(!store.get_tunnel_desired());
    assert!(!lock_mutex(&mgr.inner).last_funnel_active);
    assert_eq!(lock_mutex(&mgr.inner).consecutive_failures, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_on_app_exit_preserves_tunnel_desired_while_user_stop_clears_it() {
    let (dir, store) = mk_store("persist_exit");
    store.set_tunnel_desired(true);
    store.set_last_tailscale_dns("mybox.tailnet.ts.net");
    let tunnel = PublicTunnelManager::new(Arc::clone(&store), Arc::new(AtomicU64::new(1)), Arc::new(AtomicBool::new(false)));
    assert!(tunnel.tailscale.user_desired_funnel.load(Ordering::Acquire));

    let _ = tunnel.stop(37918, None, true);
    assert!(!tunnel.tailscale.user_desired_funnel.load(Ordering::Acquire));
    assert!(store.get_tunnel_desired(), "on_app_exit must preserve tunnelDesired=true in store");
    let reloaded = AssistantStore::load(&dir);
    assert!(reloaded.get_tunnel_desired(), "on_app_exit must preserve tunnelDesired=true on disk");

    let tunnel2 = PublicTunnelManager::new(Arc::clone(&store), Arc::new(AtomicU64::new(1)), Arc::new(AtomicBool::new(false)));
    tunnel2.tailscale.reset_state_on_stop();
    assert!(!store.get_tunnel_desired());
    let reloaded2 = AssistantStore::load(&dir);
    assert!(!reloaded2.get_tunnel_desired());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_cold_start_403_prevented_when_tunnel_desired_and_dns_persisted() {
    let (dir, store) = mk_store("cold_403");
    store.set_tunnel_desired(true);
    store.set_last_tailscale_dns("mybox.tailnet.ts.net");
    let tunnel = PublicTunnelManager::new(Arc::clone(&store), Arc::new(AtomicU64::new(1)), Arc::new(AtomicBool::new(false)));
    assert!(lock_mutex(&tunnel.tailscale.inner).cached.is_none());

    let allow = tunnel.is_any_tunnel_allowed(37918);
    let hosts = tunnel.allowed_public_hosts(37918);
    assert!(allow, "is_any_tunnel_allowed must be true on cold-start");
    assert!(
        is_valid_mcp_host("mybox.tailnet.ts.net", allow, &hosts),
        "Host validation must pass on cold-start without 403"
    );
    assert!(!is_valid_mcp_host("evil.example.com", allow, &hosts));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_warmup_restores_tunnel_desired_after_stop_restart_in_same_session() {
    let (dir, store) = mk_store("warmup_restore");
    store.set_tunnel_desired(true);
    let tunnel = PublicTunnelManager::new(Arc::clone(&store), Arc::new(AtomicU64::new(1)), Arc::new(AtomicBool::new(false)));
    assert!(tunnel.tailscale.user_desired_funnel.load(Ordering::Acquire));

    let _ = tunnel.stop(37918, None, true);
    assert!(!tunnel.tailscale.user_desired_funnel.load(Ordering::Acquire));
    assert!(store.get_tunnel_desired());

    tunnel.tailscale.sync_intent_from_store();
    assert!(
        tunnel.tailscale.user_desired_funnel.load(Ordering::Acquire),
        "warmup must restore user_desired_funnel from persisted store"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_s0_default_relay_url_base62_and_warmup_restores_relay() {
    let (dir, store) = mk_store("s0_relay_warmup");
    assert_eq!(store.get_relay_url(), "https://arkpet-relay.arkpet.workers.dev");
    let id = crate::core::assistant::encode_base62_128([0xAB; 16]);
    assert_eq!(id.len(), 22);
    assert!(id.chars().all(|c| c.is_ascii_alphanumeric()));

    store.update_mcp_config(&serde_json::json!({
        "tunnelProvider": "relay",
        "tunnelDesired": true,
        "relayUrl": ""
    }));
    let tunnel = PublicTunnelManager::new(
        Arc::clone(&store),
        Arc::new(AtomicU64::new(1)),
        Arc::new(AtomicBool::new(false)),
    );
    tunnel.warmup(37918, false);
    assert!(tunnel.relay.is_desired_or_active(), "warmup must restore relay when desired");
    let _ = tunnel.stop(37918, None, true);
    let _ = std::fs::remove_dir_all(&dir);
}
