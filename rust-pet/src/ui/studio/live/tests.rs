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
