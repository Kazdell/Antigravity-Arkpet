use std::collections::HashMap;
use std::path::Path;
use serde::Deserialize;

use crate::core::safe_ark_key;

#[derive(Debug, Clone, Deserialize)]
pub struct TransformMixSpec {
    pub rot: Option<f32>,
    pub tr: Option<f32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BoneModSpec {
    pub mode: Option<String>,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub rot: Option<f32>,
    pub sx: Option<f32>,
    pub sy: Option<f32>,
    pub dx: Option<f32>,
    pub dy: Option<f32>,
    pub drot: Option<f32>,
    pub dsx: Option<f32>,
    pub dsy: Option<f32>,
    #[serde(rename = "setSx")]
    pub set_sx: Option<f32>,
    #[serde(rename = "setSy")]
    pub set_sy: Option<f32>,
    #[serde(rename = "oscX")]
    pub osc_x: Option<Vec<f32>>,
    #[serde(rename = "oscY")]
    pub osc_y: Option<Vec<f32>>,
    #[serde(rename = "oscRot")]
    pub osc_rot: Option<Vec<f32>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CustomClipSpec {
    #[serde(rename = "baseAnim")]
    pub base_anim: Option<String>,
    #[serde(rename = "baseTimeStart")]
    pub base_time_start: Option<f32>,
    #[serde(rename = "baseTimeSpeed")]
    pub base_time_speed: Option<f32>,
    pub duration: Option<f32>,
    #[serde(rename = "ikMix")]
    pub ik_mix: Option<HashMap<String, f32>>,
    #[serde(rename = "transformMix")]
    pub transform_mix: Option<HashMap<String, TransformMixSpec>>,
    pub bones: Option<HashMap<String, BoneModSpec>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CustomProfile {
    pub label: Option<String>,
    pub extends: Option<String>,
    pub clips: Option<HashMap<String, CustomClipSpec>>,
}

#[derive(Debug, Default, Deserialize)]
struct CustomPosesFile {
    profiles: Option<HashMap<String, CustomProfile>>,
}

pub struct CustomPoseStore {
    profiles: HashMap<String, CustomProfile>,
}

impl CustomPoseStore {
    pub fn load(path: &Path) -> Self {
        let Ok(txt) = std::fs::read_to_string(path) else {
            return Self { profiles: HashMap::new() };
        };
        let parsed: CustomPosesFile = serde_json::from_str(&txt).unwrap_or_default();
        Self {
            profiles: parsed.profiles.unwrap_or_default(),
        }
    }

    pub fn profile_keys(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self
            .profiles
            .iter()
            .map(|(k, v)| (k.clone(), v.label.clone().unwrap_or_else(|| k.clone())))
            .collect();
        out.sort_by(|a, b| a.1.cmp(&b.1));
        out
    }

    fn merge_clip_spec(
        merged: &mut HashMap<String, CustomClipSpec>,
        ck: &str,
        cv: &CustomClipSpec,
    ) {
        let Some(existing) = merged.get_mut(ck) else {
            merged.insert(ck.to_string(), cv.clone());
            return;
        };
        if let Some(new_bones) = &cv.bones {
            let bmap = existing.bones.get_or_insert_with(HashMap::new);
            for (bk, bv) in new_bones {
                bmap.insert(bk.clone(), bv.clone());
            }
        }
        if cv.base_anim.is_some() {
            existing.base_anim = cv.base_anim.clone();
        }
        if cv.duration.is_some() {
            existing.duration = cv.duration;
        }
    }

    pub fn clips_for(&self, ark_key: &str) -> HashMap<String, CustomClipSpec> {
        let skey = safe_ark_key(ark_key);
        let Some(prof) = self.profiles.get(ark_key).or_else(|| self.profiles.get(&skey)) else {
            return HashMap::new();
        };
        let mut merged = HashMap::new();
        if let Some(pclips) = prof
            .extends
            .as_ref()
            .and_then(|pk| self.profiles.get(pk))
            .and_then(|p| p.clips.as_ref())
        {
            merged.extend(pclips.clone());
        }
        if let Some(clips) = &prof.clips {
            for (ck, cv) in clips {
                Self::merge_clip_spec(&mut merged, ck, cv);
            }
        }
        merged
    }
}
