    use super::*;

    #[test]
    fn test_hotkey_formatting_and_vk_mapping() {
        assert_eq!(vk_to_hotkey_name(0x20).as_deref(), Some("Space"));
        assert_eq!(vk_to_hotkey_name(0x50).as_deref(), Some("P"));
        assert_eq!(vk_to_hotkey_name(0x70).as_deref(), Some("F1"));
        assert_eq!(vk_to_hotkey_name(0x10), None);

        assert_eq!(
            format_hotkey_combo(false, true, false, false, "Space"),
            "Alt+Space"
        );
        assert_eq!(
            format_hotkey_combo(true, false, true, false, "P"),
            "Ctrl+Shift+P"
        );
    }

    #[test]
    fn test_merge_active_swarm_workers_dedups_and_filters() {
        use crate::core::settings::ActiveAgentInfo;
        let m = SnapshotMetrics {
            active_swarms: vec![("w1".into(), "Worker 1".into(), "running".into())],
            active_agents: vec![
                ActiveAgentInfo {
                    id: "w1".into(),
                    title: "Dup".into(),
                    is_subagent: true,
                    status: "coding".into(),
                    ..Default::default()
                },
                ActiveAgentInfo {
                    id: "w2".into(),
                    title: "Reviewer".into(),
                    is_subagent: true,
                    status: "thinking".into(),
                    ..Default::default()
                },
                ActiveAgentInfo {
                    id: "w3".into(),
                    title: "".into(),
                    is_subagent: true,
                    status: "working".into(),
                    ..Default::default()
                },
                ActiveAgentInfo {
                    id: "w4".into(),
                    title: "Done".into(),
                    is_subagent: true,
                    status: "completed".into(),
                    ..Default::default()
                },
                ActiveAgentInfo {
                    id: "main".into(),
                    title: "Main".into(),
                    is_subagent: false,
                    status: "running".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let merged = crate::ui::studio::preview::merge_active_swarm_workers(&m);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0], ("w1".into(), "Worker 1".into(), "running".into()));
        assert_eq!(merged[1], ("w2".into(), "Reviewer".into(), "thinking".into()));
        assert_eq!(merged[2], ("w3".into(), "w3".into(), "working".into()));
    }

    #[test]
    fn test_visible_tabs_and_dev_mode_fallback() {
        let basic = StudioWindow::visible_tabs_for(false);
        assert_eq!(
            basic,
            vec![
                StudioTab::Catalog,
                StudioTab::Companions,
                StudioTab::Assistant,
                StudioTab::System,
                StudioTab::Settings,
            ]
        );
        let dev = StudioWindow::visible_tabs_for(true);
        assert_eq!(
            dev,
            vec![
                StudioTab::Catalog,
                StudioTab::Companions,
                StudioTab::Assistant,
                StudioTab::System,
                StudioTab::Mcp,
                StudioTab::Workspaces,
                StudioTab::Quota,
                StudioTab::Settings,
            ]
        );
        assert_eq!(StudioWindow::dev_mode_fallback_tab(false, StudioTab::Mcp), StudioTab::Catalog);
        assert_eq!(StudioWindow::dev_mode_fallback_tab(false, StudioTab::Workspaces), StudioTab::Catalog);
        assert_eq!(StudioWindow::dev_mode_fallback_tab(false, StudioTab::Quota), StudioTab::Catalog);
        assert_eq!(StudioWindow::dev_mode_fallback_tab(false, StudioTab::System), StudioTab::System);
        assert_eq!(StudioWindow::dev_mode_fallback_tab(true, StudioTab::Mcp), StudioTab::Mcp);
    }

    #[test]
    fn test_esc_priority_and_palette_bounds() {
        use crate::ui::studio::input::EscAction;
        assert_eq!(
            StudioWindow::resolve_esc_action(true, true, true, true, true, true, true),
            EscAction::CloseCtxMenu
        );
        assert_eq!(
            StudioWindow::resolve_esc_action(false, true, true, true, true, true, true),
            EscAction::CloseThemeDropdown
        );
        assert_eq!(
            StudioWindow::resolve_esc_action(false, false, true, true, true, true, true),
            EscAction::CloseCmdPalette
        );
        assert_eq!(
            StudioWindow::resolve_esc_action(false, false, false, true, true, true, true),
            EscAction::CloseConvPopover
        );
        assert_eq!(
            StudioWindow::resolve_esc_action(false, false, false, false, true, true, true),
            EscAction::CloseModelPopover
        );
        assert_eq!(
            StudioWindow::resolve_esc_action(false, false, false, false, false, true, true),
            EscAction::CancelPickCompanion
        );
        assert_eq!(
            StudioWindow::resolve_esc_action(false, false, false, false, false, false, true),
            EscAction::ClearSearch
        );
        assert_eq!(
            StudioWindow::resolve_esc_action(false, false, false, false, false, false, false),
            EscAction::CloseWindow
        );

        assert_eq!(StudioWindow::move_palette_sel(0, 0, true), 0);
        assert_eq!(StudioWindow::move_palette_sel(0, 0, false), 0);
        assert_eq!(StudioWindow::move_palette_sel(0, 3, false), 0);
        assert_eq!(StudioWindow::move_palette_sel(0, 3, true), 1);
        assert_eq!(StudioWindow::move_palette_sel(2, 3, true), 2);
        assert_eq!(StudioWindow::move_palette_sel(9, 3, false), 1);
    }
