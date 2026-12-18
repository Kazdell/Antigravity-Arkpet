    use super::*;

    #[test]
    fn test_hud_cache_fp_detects_state_changes() {
        let settings = PetSettings::default();
        let metrics = SnapshotMetrics {
            quota_label: "Gem".into(),
            quota_pct: Some(80.0),
            ..Default::default()
        };

        let ctx1 = HudRenderCtx {
            csize: (220, 240),
            cx: 110.0,
            head_y: 80.0,
            foot_off: 200,
            pet_size: 152,
            standing_on_bar: false,
            show_metrics: true,
            scale: DpiScale::DEFAULT,
            ghost_alt_ring: false,
            bubble: Some("hi"),
            metrics: &metrics,
            settings: &settings,
            desktop_badge: None,
        };
        let fp1 = compute_hud_cache_fp(&ctx1);
        assert_eq!(fp1, compute_hud_cache_fp(&ctx1));

        let ctx_bub = HudRenderCtx { bubble: Some("bye"), ..ctx1 };
        assert_ne!(fp1, compute_hud_cache_fp(&ctx_bub));

        let ctx_alt = HudRenderCtx { ghost_alt_ring: true, ..ctx1 };
        assert_ne!(fp1, compute_hud_cache_fp(&ctx_alt));

        let ctx_dpi = HudRenderCtx { scale: DpiScale(1.5), ..ctx1 };
        assert_ne!(fp1, compute_hud_cache_fp(&ctx_dpi));

        let mut metrics2 = metrics.clone();
        metrics2.quota_pct = Some(79.0);
        let ctx_q = HudRenderCtx { metrics: &metrics2, ..ctx1 };
        assert_ne!(fp1, compute_hud_cache_fp(&ctx_q));
    }

    #[test]
    fn test_wrap_bubble_lines_balanced_and_truncated() {
        let measure = |s: &str| (s.chars().count() as i32) * 8;
        let trunc = |s: &str, mw: i32| {
            let max_chars = ((mw / 8) - 3).max(1) as usize;
            let taken: String = s.chars().take(max_chars).collect();
            format!("{taken}...")
        };

        assert!(wrap_bubble_lines_measured("   ", 120, measure, trunc).is_empty());

        let short = wrap_bubble_lines_measured("Hello Doctor", 120, measure, trunc);
        assert_eq!(short, vec!["Hello Doctor"]);

        // 4 words -> balanced 2+2 instead of 3+1
        let balanced = wrap_bubble_lines_measured("one two three four", 96, measure, trunc);
        assert_eq!(balanced, vec!["one two", "three four"]);

        // Overflow on line 2 truncates with "..."
        let overflow = wrap_bubble_lines_measured(
            "alpha beta gamma delta epsilon zeta eta",
            96,
            measure,
            trunc,
        );
        assert_eq!(overflow.len(), 2);
        assert!(overflow[1].ends_with("..."));
    }
