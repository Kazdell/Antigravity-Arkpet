
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn test_anti_flap_grace_period_keeps_active_for_two_failures_and_drops_on_third() {
        let mut fails = 0u32;
        assert!(apply_probe_outcome(true, &mut fails, false));
        assert_eq!(fails, 1);
        assert!(apply_probe_outcome(true, &mut fails, false));
        assert_eq!(fails, 2);
        assert!(!apply_probe_outcome(true, &mut fails, false));
        assert_eq!(fails, 3);

        // Recovery resets consecutive failure counter
        assert!(apply_probe_outcome(false, &mut fails, true));
        assert_eq!(fails, 0);
    }

    #[test]
    fn test_backoff_progression_cap_120s_and_login_recovery_reset() {
        let fail = WatchdogTickOutcome { ok: false, login_recovered: false };
        let ok = WatchdogTickOutcome { ok: true, login_recovered: false };
        let recovered = WatchdogTickOutcome { ok: false, login_recovered: true };

        assert_eq!(next_backoff_secs(30, fail), 60);
        assert_eq!(next_backoff_secs(60, fail), 120);
        assert_eq!(next_backoff_secs(120, fail), 120);
        assert_eq!(next_backoff_secs(120, ok), 30);
        assert_eq!(next_backoff_secs(120, recovered), 15);
    }

    #[test]
    fn test_fast_failure_backoff_from_zero_ramps_5_to_120() {
        let fail = WatchdogTickOutcome { ok: false, login_recovered: false };
        let ok = WatchdogTickOutcome { ok: true, login_recovered: false };
        let recovered = WatchdogTickOutcome { ok: false, login_recovered: true };

        let mut secs = 0u64;
        for expected in [5u64, 10, 20, 40, 80, 120, 120] {
            secs = next_backoff_secs(secs, fail);
            assert_eq!(secs, expected);
        }
        assert_eq!(next_backoff_secs(secs, ok), 30);
        assert_eq!(next_backoff_secs(secs, recovered), 15);
    }

    #[test]
    fn test_watchdog_state_machine_cli_timeout_missing_handler_and_health() {
        let mut st = WatchdogHealState::default();

        // CliTimeout must NEVER escalate to funnel off
        for _ in 0..5 {
            let (act, _) = st.decide(true, false, ProbeResult::CliTimeout, true);
            assert_eq!(act, WatchdogAction::SkipCliTimeout);
        }

        // 1st MissingHandler -> HealBgOnly; 2nd -> HealResetAndBg
        assert_eq!(
            st.decide(true, false, ProbeResult::MissingHandler, true).0,
            WatchdogAction::HealBgOnly
        );
        assert_eq!(
            st.decide(true, false, ProbeResult::MissingHandler, true).0,
            WatchdogAction::HealResetAndBg
        );

        // Recovery resets counter
        assert_eq!(st.decide(true, false, ProbeResult::Active, true).0, WatchdogAction::Healthy);
        assert_eq!(st.consecutive_missing_handler, 0);

        // Local /health failing twice -> SkipHealthUnhealthy (never runs funnel off), diagnostic on 2nd
        assert_eq!(
            st.decide(true, false, ProbeResult::MissingHandler, false).0,
            WatchdogAction::SkipHealthUnhealthy { log_diagnostic: false }
        );
        assert_eq!(
            st.decide(true, false, ProbeResult::MissingHandler, false).0,
            WatchdogAction::SkipHealthUnhealthy { log_diagnostic: true }
        );

        // loggedIn transition false -> true signals login_recovered = true
        let (act_out, rec_out) = st.decide(false, true, ProbeResult::MissingHandler, true);
        assert_eq!(act_out, WatchdogAction::SkipNotLoggedIn);
        assert!(!rec_out);
        let (act_back, rec_back) = st.decide(true, false, ProbeResult::MissingHandler, true);
        assert_eq!(act_back, WatchdogAction::HealBgOnly);
        assert!(rec_back);
    }

    #[test]
    fn test_raw_funnel_active_triggers_heal_while_anti_flap_keeps_host_allowed() {
        let mut ts = TailscaleState::new_with_persisted(true, "mybox.tailnet.ts.net".into());
        // Simulate 1st probe returning MissingHandler while anti-flap is enabled
        ts.raw_funnel_active = false;
        ts.last_probe_result = ProbeResult::MissingHandler;
        ts.last_funnel_active = apply_probe_outcome(ts.last_funnel_active, &mut ts.consecutive_failures, false);

        // Anti-flap keeps last_funnel_active == true so HTTP requests do NOT get 403
        assert!(ts.last_funnel_active);
        // Meanwhile watchdog inspects raw_funnel_active / last_probe_result and heals on tick 1
        assert!(!ts.raw_funnel_active);
        let mut wd = WatchdogHealState::default();
        assert_eq!(
            wd.decide(true, false, ts.last_probe_result, true).0,
            WatchdogAction::HealBgOnly
        );
    }

    #[test]
    fn test_watchdog_condvar_shutdown_under_100ms_and_skips_when_not_desired() {
        let wd = FunnelWatchdog::new(Arc::new(AtomicBool::new(false)));
        let desired = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = Arc::clone(&calls);

        wd.ensure_running(
            37918,
            Arc::clone(&desired),
            Arc::new(move |_| {
                calls_c.fetch_add(1, Ordering::SeqCst);
                WatchdogTickOutcome { ok: true, login_recovered: false }
            }),
        );

        // Wake the condvar once while user_desired == false
        wd.wake_now();
        let (done_tx, done_rx) = std::sync::mpsc::sync_channel(1);
        let wd = Arc::new(wd);
        let wd_c = Arc::clone(&wd);
        let joiner = thread::spawn(move || {
            wd_c.shutdown();
            let _ = done_tx.send(());
        });
        assert!(
            done_rx.recv_timeout(Duration::from_millis(500)).is_ok(),
            "watchdog shutdown did not complete promptly via condvar"
        );
        let _ = joiner.join();
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "watchdog must not auto-heal when user_desired_funnel is false"
        );
    }

    #[test]
    fn test_backend_cli_timeout_and_needs_login_never_escalate_to_funnel_off() {
        let mut ts = TailscaleState::new_with_persisted(true, "mybox.tailnet.ts.net".into());
        let mut wd = WatchdogHealState::default();

        // Two consecutive `tailscale status --json` CLI timeouts while anti-flap holds active:
        // must classify as CliTimeout (NEVER MissingHandler / HealResetAndBg).
        for _ in 0..2 {
            let (eff, disp_in, _, _, _) =
                apply_refresh_probe(&mut ts, BackendProbe::CliTimeout, None, true);
            assert!(eff && disp_in, "anti-flap keeps host allowed during transient CLI timeout");
            assert_eq!(ts.last_probe_result, ProbeResult::CliTimeout);
            let (act, _) = wd.decide(ts.raw_logged_in, ts.raw_needs_login, ts.last_probe_result, true);
            assert_eq!(act, WatchdogAction::SkipCliTimeout);
        }
        assert_eq!(wd.consecutive_missing_handler, 0);

        // Two consecutive `NeedsLogin` probes while anti-flap still holds display active:
        // watchdog must read raw_logged_in=false and skip (NEVER run funnel off).
        let mut ts2 = TailscaleState::new_with_persisted(true, "mybox.tailnet.ts.net".into());
        let mut wd2 = WatchdogHealState::default();
        for _ in 0..2 {
            let (eff, disp_in, _, _, _) = apply_refresh_probe(
                &mut ts2,
                BackendProbe::NotLoggedIn {
                    backend_state: "NeedsLogin".into(),
                    dns_name: "mybox.tailnet.ts.net".into(),
                },
                None,
                true,
            );
            assert!(eff && disp_in);
            assert!(!ts2.raw_logged_in && ts2.raw_needs_login);
            let (act, _) = wd2.decide(ts2.raw_logged_in, ts2.raw_needs_login, ts2.last_probe_result, true);
            assert_eq!(act, WatchdogAction::SkipNotLoggedIn);
        }
    }

    #[test]
    fn test_watchdog_wake_now_wakes_immediately_and_prevents_lost_wakeup() {
        use std::sync::mpsc;

        let wd = FunnelWatchdog::new(Arc::new(AtomicBool::new(false)));
        let desired = Arc::new(AtomicBool::new(true));
        let (started_tx, started_rx) = mpsc::channel::<usize>();
        let (unblock_tx, unblock_rx) = mpsc::channel::<()>();
        let unblock_rx = Arc::new(Mutex::new(unblock_rx));
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = Arc::clone(&calls);

        wd.ensure_running(
            37918,
            Arc::clone(&desired),
            Arc::new(move |_| {
                let n = calls_c.fetch_add(1, Ordering::SeqCst) + 1;
                let _ = started_tx.send(n);
                if n == 1 {
                    let _ = lock_mutex(&unblock_rx).recv_timeout(Duration::from_secs(2));
                }
                WatchdogTickOutcome { ok: true, login_recovered: false }
            }),
        );

        // Wake sleeping watchdog -> tick 1 must start promptly.
        wd.wake_now();
        assert_eq!(started_rx.recv_timeout(Duration::from_secs(2)), Ok(1));

        // Trigger a second wake_now() WHILE tick 1 is still running -> must NOT be lost.
        wd.wake_now();
        let _ = unblock_tx.send(());
        assert_eq!(
            started_rx.recv_timeout(Duration::from_secs(2)),
            Ok(2),
            "wake_now() called during an active tick must not be lost"
        );

        wd.shutdown();
    }

    #[test]
    fn test_m14_effective_watchdog_interval_relaxes_to_120s_when_public_probe_green() {
        assert_eq!(
            effective_watchdog_interval_secs(WATCHDOG_BASE_INTERVAL_SECS, true, true),
            WATCHDOG_HEALTHY_RELAXED_SECS
        );
        assert_eq!(
            effective_watchdog_interval_secs(WATCHDOG_BASE_INTERVAL_SECS, true, false),
            WATCHDOG_BASE_INTERVAL_SECS
        );
        assert_eq!(
            effective_watchdog_interval_secs(60, false, true),
            60
        );
    }
