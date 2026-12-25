/// Pair-drop capture radius (px) when dragging Pet A onto Pet B.
pub const PAIR_DROP_RADIUS_PX: f32 = 90.0;

/// Total duration (seconds) of the Swarm subagent completion handoff sequence.
pub const SWARM_HANDOFF_DURATION_SECS: f32 = 3.5;

/// Horizontal target offset (px) from Main Pet during Swarm handoff approach.
pub const SWARM_HANDOFF_APPROACH_DIST_PX: f32 = 80.0;

/// Maximum length (in Unicode scalar values) for a 1-line Swarm handoff report bubble.
pub const SWARM_HANDOFF_REPORT_MAX_CHARS: usize = 60;

#[derive(Debug, Clone)]
pub struct PairCandidate {
    pub actor_id: String,
    pub center: (f32, f32),
    pub is_busy: bool,
}

/// Finds the closest non-busy candidate actor within `radius_px` of `dragged_center`,
/// excluding `dragged_id` itself.
pub fn find_pair_drop_target(
    dragged_id: &str,
    dragged_center: (f32, f32),
    candidates: &[PairCandidate],
    radius_px: f32,
) -> Option<String> {
    let max_d = radius_px.max(0.0);
    let mut best: Option<(f32, &str)> = None;
    for c in candidates {
        if c.is_busy || c.actor_id == dragged_id {
            continue;
        }
        let dx = c.center.0 - dragged_center.0;
        let dy = c.center.1 - dragged_center.1;
        let dist = dx.hypot(dy);
        if dist <= max_d && best.is_none_or(|(bd, _)| dist < bd) {
            best = Some((dist, c.actor_id.as_str()));
        }
    }
    best.map(|(_, id)| id.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffPhase {
    Approaching,
    Reporting,
    Fading,
    Done,
}

/// State machine for a completed Swarm subagent reporting back to Main Pet before closing.
#[derive(Debug, Clone)]
pub struct SwarmHandoff {
    pub elapsed: f32,
    pub duration: f32,
    pub report_text: String,
    pub particle_emitted: bool,
}

impl SwarmHandoff {
    pub fn new(badge_label: &str) -> Self {
        let label = badge_label.trim();
        let raw = if label.is_empty() {
            "✓ Subagent hoàn tất!".to_string()
        } else {
            format!("✓ {label} xong!")
        };
        let report_text = truncate_chars(&raw, SWARM_HANDOFF_REPORT_MAX_CHARS);
        Self {
            elapsed: 0.0,
            duration: SWARM_HANDOFF_DURATION_SECS,
            report_text,
            particle_emitted: false,
        }
    }

    pub fn phase(&self) -> HandoffPhase {
        if self.elapsed >= self.duration {
            HandoffPhase::Done
        } else if self.elapsed >= (self.duration - 0.7).max(0.0) {
            HandoffPhase::Fading
        } else if self.elapsed >= 1.1 {
            HandoffPhase::Reporting
        } else {
            HandoffPhase::Approaching
        }
    }

    pub fn alpha_mul(&self) -> f32 {
        match self.phase() {
            HandoffPhase::Approaching | HandoffPhase::Reporting => 1.0,
            HandoffPhase::Fading => {
                let rem = (self.duration - self.elapsed).max(0.0);
                (rem / 0.7).clamp(0.0, 1.0)
            }
            HandoffPhase::Done => 0.0,
        }
    }

    pub fn step(&mut self, dt: f32) -> HandoffPhase {
        self.elapsed += dt.max(0.0);
        self.phase()
    }

    /// Computes target window X positioned ~80px beside `main_center_x`.
    pub fn target_x_near_main(main_center_x: f32, slot_center_x: f32, slot_win_w: i32) -> f32 {
        let sign = if slot_center_x < main_center_x { -1.0 } else { 1.0 };
        main_center_x + sign * SWARM_HANDOFF_APPROACH_DIST_PX - (slot_win_w as f32) * 0.5
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = s.chars().take(keep).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(id: &str, x: f32, y: f32, is_busy: bool) -> PairCandidate {
        PairCandidate { actor_id: id.to_string(), center: (x, y), is_busy }
    }

    #[test]
    fn test_find_pair_drop_target_within_and_outside_radius() {
        let cands = [
            cand("comp:a", 200.0, 200.0, false),
            cand("comp:b", 260.0, 200.0, false),
        ];
        // 50px from comp:a, 110px from comp:b -> picks comp:a
        let hit = find_pair_drop_target("main", (150.0, 200.0), &cands, PAIR_DROP_RADIUS_PX);
        assert_eq!(hit.as_deref(), Some("comp:a"));

        // 120px from nearest -> None
        let miss = find_pair_drop_target("main", (80.0, 200.0), &cands, PAIR_DROP_RADIUS_PX);
        assert!(miss.is_none());
    }

    #[test]
    fn test_find_pair_drop_target_skips_busy_and_self() {
        let cands = [
            cand("main", 100.0, 100.0, false),
            cand("swarm:1", 110.0, 100.0, true),
            cand("comp:free", 160.0, 100.0, false),
        ];
        let hit = find_pair_drop_target("main", (105.0, 100.0), &cands, PAIR_DROP_RADIUS_PX);
        assert_eq!(hit.as_deref(), Some("comp:free"));
    }

    #[test]
    fn test_swarm_handoff_state_machine_and_report_cap() {
        let long_name = "a".repeat(80);
        let mut h = SwarmHandoff::new(&long_name);
        assert!(h.report_text.chars().count() <= SWARM_HANDOFF_REPORT_MAX_CHARS);
        assert_eq!(h.phase(), HandoffPhase::Approaching);
        assert!((h.alpha_mul() - 1.0).abs() < 1e-4);

        assert_eq!(h.step(1.2), HandoffPhase::Reporting);
        assert!((h.alpha_mul() - 1.0).abs() < 1e-4);

        assert_eq!(h.step(1.8), HandoffPhase::Fading);
        assert!(h.alpha_mul() > 0.0 && h.alpha_mul() < 1.0);

        assert_eq!(h.step(1.0), HandoffPhase::Done);
        assert_eq!(h.alpha_mul(), 0.0);
    }
}
