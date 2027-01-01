//! Exclusive floating overlay state, viewport clamping, and grouped transient UI state.

use std::time::Instant;

use crate::platform::gfx::RectI;
use super::super::HitCmd;

#[derive(Debug, Clone)]
pub(in crate::ui::studio) struct HitZone {
    pub rect: RectI,
    pub cmd: HitCmd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::studio) enum ScrollTarget {
    CatalogGrid,
    Assistant,
    BridgeRelay,
    McpLogs,
    WorkspaceList,
    WorkspaceRight,
    Quota,
    System,
    Settings,
    SquadChem,
}

#[derive(Debug, Clone, Copy)]
pub(in crate::ui::studio) struct ScrollbarHit {
    pub target: ScrollTarget,
    pub track: RectI,
    pub thumb: RectI,
    pub max_scroll: i32,
}

#[derive(Debug, Clone, Copy)]
pub(in crate::ui::studio) struct ScrollDrag {
    pub target: ScrollTarget,
    pub track: RectI,
    pub thumb_h: i32,
    pub grab_off_y: i32,
    pub max_scroll: i32,
}

use super::status_badge::BadgeTone;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::ui::studio) struct PickerCandidate {
    pub pet_id: String,
    pub display_name: String,
    /// 2 = 3-Pet Circle synergy, 1 = 2-Pet Pair synergy, 0 = standard
    pub synergy_tier: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::ui::studio) struct ToastMsg {
    pub tone: BadgeTone,
    pub text: String,
    pub expires_at: Instant,
}

/// Single source of truth for all mutually exclusive Studio overlays.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(in crate::ui::studio) enum ActiveOverlay {
    #[default]
    None,
    ThemeDropdown {
        anchor: RectI,
    },
    PresetPopover {
        anchor: RectI,
    },
    CmdPalette,
    QuotaConvPopover {
        anchor: RectI,
    },
    ModelPopover {
        anchor: RectI,
    },
    ContextMenu {
        anchor: RectI,
        pet_id: String,
        group_idx: usize,
    },
    CompanionPicker {
        slot: usize,
        anchor: RectI,
    },
    SquadPresets {
        anchor: RectI,
    },
}

impl super::super::StudioWindow {
    pub(in crate::ui::studio) fn overlay_is_open(ov: &ActiveOverlay) -> bool {
        !matches!(ov, ActiveOverlay::None)
    }

    pub(in crate::ui::studio) fn overlay_is_blocking(ov: &ActiveOverlay) -> bool {
        !matches!(ov, ActiveOverlay::None)
    }

    pub(in crate::ui::studio) fn overlay_is_scrollable(ov: &ActiveOverlay) -> bool {
        matches!(
            ov,
            ActiveOverlay::QuotaConvPopover { .. }
                | ActiveOverlay::ModelPopover { .. }
                | ActiveOverlay::CompanionPicker { .. }
                | ActiveOverlay::SquadPresets { .. }
        )
    }

    pub(in crate::ui::studio) fn overlay_toggle(ov: &mut ActiveOverlay, next: ActiveOverlay) {
        if std::mem::discriminant(ov) == std::mem::discriminant(&next) {
            *ov = ActiveOverlay::None;
        } else {
            *ov = next;
        }
    }

    pub(in crate::ui::studio) fn overlay_should_dismiss_on_wheel(
        ov: &ActiveOverlay,
        pt: (i32, i32),
        last_rect: Option<RectI>,
    ) -> bool {
        if !Self::overlay_is_blocking(ov) {
            return false;
        }
        !matches!(last_rect, Some(r) if r.w > 0 && r.h > 0 && r.contains(pt.0, pt.1))
    }
}

/// Groups overlay, command-palette, toast, and native-edit caches out of `StudioWindow`.
#[derive(Default)]
pub(in crate::ui::studio) struct OverlayUiState {
    pub active: ActiveOverlay,
    pub last_overlay_rect: Option<RectI>,
    pub cmd_palette_query: String,
    pub cmd_palette_sel: usize,
    pub theme_btn_rect: RectI,
    pub preset_btn_rect: RectI,
    pub conv_popover_rect: RectI,
    pub model_popover_rect: RectI,
    pub pending_delete_ws: Option<(String, Instant)>,
    pub pending_delete_preset: Option<(String, Instant)>,
    pub squad_presets_btn_rect: RectI,
    pub picker_query: String,
    pub picker_chem_only: bool,
    pub picker_sel: usize,
    pub picker_candidates: Vec<PickerCandidate>,
    pub bonds_vm: super::view_model::RevisionedViewModel<crate::core::affinity::DynamicBondStore>,
    pub last_edit_state: [(RectI, bool); 5],
    pub toasts: Vec<ToastMsg>,
    pub sidebar_tooltip: Option<(RectI, String)>,
}

impl super::super::StudioWindow {
/// Position a popover relative to `anchor` while guaranteeing it stays within `vp`.
/// Prefers opening below `anchor`; flips above if space below is insufficient; always clamps.
pub(in crate::ui::studio) fn clamp_popover(
    anchor: RectI,
    pop_w: i32,
    pop_h: i32,
    vp: RectI,
    margin: i32,
) -> RectI {
    let m = margin.max(0);
    let max_w = (vp.w - m * 2).max(1);
    let max_h = (vp.h - m * 2).max(1);
    let w = pop_w.clamp(1, max_w);
    let h = pop_h.clamp(1, max_h);

    let min_x = vp.x + m;
    let max_x = (vp.x + vp.w - w - m).max(min_x);
    let x = anchor.x.clamp(min_x, max_x);

    let min_y = vp.y + m;
    let max_y = (vp.y + vp.h - h - m).max(min_y);
    let gap = 4;
    let below_y = anchor.y + anchor.h + gap;
    let y = if below_y + h <= vp.y + vp.h - m {
        below_y
    } else {
        let above_y = anchor.y - h - gap;
        if above_y >= min_y {
            above_y
        } else {
            below_y.clamp(min_y, max_y)
        }
    };
    RectI::new(x, y, w, h)
}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_overlay_toggle_replaces_and_closes() {
        use super::super::super::StudioWindow as Sw;
        let mut ov = ActiveOverlay::None;
        let a = RectI::new(10, 10, 80, 28);
        Sw::overlay_toggle(&mut ov, ActiveOverlay::ThemeDropdown { anchor: a });
        assert!(Sw::overlay_is_open(&ov));
        assert!(Sw::overlay_is_blocking(&ov));

        Sw::overlay_toggle(&mut ov, ActiveOverlay::PresetPopover { anchor: a });
        assert!(matches!(ov, ActiveOverlay::PresetPopover { .. }));

        Sw::overlay_toggle(&mut ov, ActiveOverlay::ContextMenu {
            anchor: a,
            pet_id: "amiya".to_string(),
            group_idx: 0,
        });
        assert!(matches!(ov, ActiveOverlay::ContextMenu { .. }));

        Sw::overlay_toggle(&mut ov, ActiveOverlay::CompanionPicker { slot: 1, anchor: a });
        assert!(matches!(ov, ActiveOverlay::CompanionPicker { slot: 1, .. }));

        Sw::overlay_toggle(&mut ov, ActiveOverlay::CompanionPicker { slot: 2, anchor: a });
        assert_eq!(ov, ActiveOverlay::None);
    }

    #[test]
    fn clamp_popover_handles_edges_flip_and_small_viewport() {
        let vp = RectI::new(0, 0, 800, 600);
        // Right edge clamp
        let r1 = super::super::super::StudioWindow::clamp_popover(RectI::new(760, 40, 30, 28), 260, 200, vp, 8);
        assert_eq!(r1.x + r1.w, 792);
        assert_eq!(r1.y, 72);

        // Bottom edge flip above anchor
        let r2 = super::super::super::StudioWindow::clamp_popover(RectI::new(100, 520, 100, 28), 220, 200, vp, 8);
        assert_eq!(r2.y, 520 - 200 - 4);
        assert!(r2.y >= 8);

        // Small viewport never produces negative coords
        let tiny = RectI::new(0, 0, 200, 140);
        let r3 = super::super::super::StudioWindow::clamp_popover(RectI::new(150, 100, 30, 24), 320, 260, tiny, 8);
        assert!(r3.x >= 8 && r3.y >= 8);
        assert!(r3.x + r3.w <= 192 && r3.y + r3.h <= 132);
    }

    #[test]
    fn wheel_hit_check_respects_last_overlay_rect() {
        let rect = RectI::new(100, 100, 240, 180);
        let ov = ActiveOverlay::QuotaConvPopover {
            anchor: RectI::new(100, 70, 120, 26),
        };
        use super::super::super::StudioWindow as Sw;
        assert!(!Sw::overlay_should_dismiss_on_wheel(&ov, (150, 150), Some(rect)));
        assert!(Sw::overlay_should_dismiss_on_wheel(&ov, (20, 20), Some(rect)));
        assert!(!Sw::overlay_should_dismiss_on_wheel(&ActiveOverlay::None, (20, 20), None));
    }
}
