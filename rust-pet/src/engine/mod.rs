pub mod catalog;
mod catalog_scan;
pub mod physics;
pub mod poses;
pub mod social_director;
pub mod spine;

use std::path::Path;

use poses::CustomPoseStore;
use spine::SpinePlayer;

/// Unified character renderer wrapping live Spine 3.8 skeletons (ArkPet / Custom Spine).
pub enum PetPlayer {
    None,
    Spine(Box<SpinePlayer>),
}

impl PetPlayer {
    pub fn load_by_id(
        pet_id: &str,
        cache_root: &Path,
        poses: &CustomPoseStore,
    ) -> Self {
        if let Some(ark) = pet_id.strip_prefix("ark:") {
            if let Ok(sp) = SpinePlayer::load(cache_root, ark, poses) {
                return Self::Spine(Box::new(sp));
            }
        }
        Self::None
    }

    pub fn id_label(&self) -> &str {
        match self {
            Self::None => "",
            Self::Spine(p) => &p.ark_key,
        }
    }

    pub fn has_clip(&self, clip: &str) -> bool {
        match self {
            Self::None => false,
            Self::Spine(p) => p.has_clip(clip),
        }
    }

    pub fn is_finishing_action(&self) -> bool {
        match self {
            Self::None => false,
            Self::Spine(p) => p.is_finishing_action(),
        }
    }

    pub fn is_seated(&self, clip: &str) -> bool {
        match self {
            Self::None => false,
            Self::Spine(p) => p.is_seated(clip),
        }
    }

    pub fn clip_duration(&self, clip: &str) -> f32 {
        match self {
            Self::None => 1.8,
            Self::Spine(p) => p.clip_duration(clip),
        }
    }

    pub fn resolve_transition_chain(&self, clip: &str) -> Vec<(String, f32)> {
        match self {
            Self::None => vec![(clip.to_string(), self.clip_duration(clip))],
            Self::Spine(p) => p.resolve_transition_chain(clip),
        }
    }

    pub fn wake_transition_clip(&self) -> Option<(String, f32)> {
        match self {
            Self::None => None,
            Self::Spine(p) => p.wake_transition_clip(),
        }
    }

    pub fn pick_touch_clip(&self, is_combo: bool, rand01: f32) -> String {
        match self {
            Self::None => if is_combo { "special" } else { "interact" }.to_string(),
            Self::Spine(p) => p.pick_touch_clip(is_combo, rand01),
        }
    }

    #[cfg(test)]
    pub fn available_actions(&self) -> Vec<(String, String, f32)> {
        match self {
            Self::None => Vec::new(),
            Self::Spine(p) => p.available_actions(),
        }
    }

    #[cfg(test)]
    pub fn ideal_aspect(&self) -> f32 {
        match self {
            Self::Spine(p) => p.ideal_aspect(),
            Self::None => 1.0,
        }
    }

    pub fn clip_aspect(&mut self, clip: &str) -> f32 {
        match self {
            Self::Spine(p) => p.clip_aspect(clip),
            Self::None => 1.0,
        }
    }

    pub fn set_grab_tilt_deg(&mut self, tilt_screen_deg: f32) {
        if let Self::Spine(p) = self {
            p.set_grab_tilt_deg(tilt_screen_deg);
        }
    }

    pub fn last_render_bbox(&self) -> Option<(usize, usize, usize, usize)> {
        match self {
            Self::Spine(p) => p.last_render_bbox(),
            Self::None => None,
        }
    }

    pub fn desktop_canvas_dims(&mut self, clip: &str, base_h: usize, max_w: usize, max_h: usize) -> (usize, usize) {
        match self {
            Self::Spine(p) => p.desktop_canvas_dims(clip, base_h, max_w, max_h),
            Self::None => (base_h.max(1).min(max_w.max(1)), base_h.max(1).min(max_h.max(1))),
        }
    }

    pub fn step_and_render_rgba(
        &mut self,
        clip: &str,
        dt: f32,
        flip_x: bool,
        w: usize,
        h: usize,
        out: &mut Vec<u8>,
    ) {
        self.step_and_render_rgba_capped(clip, dt, flip_x, true, 0, true, w, h, 1.05, out);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_and_render_rgba_capped(
        &mut self,
        clip: &str,
        dt: f32,
        flip_x: bool,
        loop_clip: bool,
        oneshot_seq: u64,
        urgent_interrupt: bool,
        w: usize,
        h: usize,
        max_vs_mul: f32,
        out: &mut Vec<u8>,
    ) {
        match self {
            Self::None => {
                let need = w * h * 4;
                if out.len() != need {
                    out.resize(need, 0);
                }
                out.fill(0);
            }
            Self::Spine(p) => p.step_and_render_rgba_capped(
                clip,
                dt,
                flip_x,
                loop_clip,
                oneshot_seq,
                urgent_interrupt,
                w,
                h,
                max_vs_mul,
                out,
            ),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_and_render_desktop_rgba(
        &mut self,
        clip: &str,
        dt: f32,
        flip_x: bool,
        loop_clip: bool,
        oneshot_seq: u64,
        urgent_interrupt: bool,
        base_h: usize,
        max_w: usize,
        max_h: usize,
        out: &mut Vec<u8>,
    ) -> (usize, usize) {
        match self {
            Self::None => {
                let w = base_h.max(1).min(max_w.max(1));
                let h = base_h.max(1).min(max_h.max(1));
                let need = w * h * 4;
                if out.len() != need {
                    out.resize(need, 0);
                }
                out.fill(0);
                (w, h)
            }
            Self::Spine(p) => p.step_and_render_desktop_rgba(
                clip,
                dt,
                flip_x,
                loop_clip,
                oneshot_seq,
                urgent_interrupt,
                base_h,
                max_w,
                max_h,
                out,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pet_player_none_defaults_cleanly() {
        let mut p = PetPlayer::None;
        assert_eq!(p.id_label(), "");
        assert!(!p.has_clip("idle"));
        assert!(!p.is_seated("sit"));
        assert_eq!(p.clip_duration("special"), 1.8);
        assert_eq!(p.pick_touch_clip(true, 0.2), "special");
        assert!(p.available_actions().is_empty());
        assert_eq!(p.ideal_aspect(), 1.0);
        let mut buf = Vec::new();
        p.step_and_render_rgba("idle", 0.016, false, 4, 4, &mut buf);
        assert_eq!(buf.len(), 64);
        assert!(buf.iter().all(|&b| b == 0));
    }
}
