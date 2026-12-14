pub mod catalog;
pub mod physics;
pub mod poses;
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

    pub fn is_seated(&self, clip: &str) -> bool {
        match self {
            Self::None => false,
            Self::Spine(p) => p.is_seated(clip),
        }
    }

    pub fn ideal_aspect(&self) -> f32 {
        match self {
            Self::Spine(p) => p.ideal_aspect(),
            Self::None => 1.0,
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
        match self {
            Self::None => {
                let need = w * h * 4;
                if out.len() != need {
                    out.resize(need, 0);
                }
                out.fill(0);
            }
            Self::Spine(p) => p.step_and_render_rgba(clip, dt, flip_x, w, h, out),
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
        assert_eq!(p.ideal_aspect(), 1.0);
        let mut buf = Vec::new();
        p.step_and_render_rgba("idle", 0.016, false, 4, 4, &mut buf);
        assert_eq!(buf.len(), 64);
        assert!(buf.iter().all(|&b| b == 0));
    }
}
