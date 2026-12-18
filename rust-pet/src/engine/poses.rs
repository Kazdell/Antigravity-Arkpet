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
    pub extends: Option<String>,
    pub clips: Option<HashMap<String, CustomClipSpec>>,
    pub transitions: Option<HashMap<String, Vec<String>>>,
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
        if cv.base_time_start.is_some() {
            existing.base_time_start = cv.base_time_start;
        }
        if cv.base_time_speed.is_some() {
            existing.base_time_speed = cv.base_time_speed;
        }
        if cv.duration.is_some() {
            existing.duration = cv.duration;
        }
        if let Some(new_ik) = &cv.ik_mix {
            let ikmap = existing.ik_mix.get_or_insert_with(HashMap::new);
            for (k, v) in new_ik {
                ikmap.insert(k.clone(), *v);
            }
        }
        if let Some(new_tr) = &cv.transform_mix {
            let trmap = existing.transform_mix.get_or_insert_with(HashMap::new);
            for (k, v) in new_tr {
                trmap.insert(k.clone(), v.clone());
            }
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

    pub fn transitions_for(&self, ark_key: &str) -> HashMap<String, Vec<String>> {
        let skey = safe_ark_key(ark_key);
        let Some(prof) = self.profiles.get(ark_key).or_else(|| self.profiles.get(&skey)) else {
            return HashMap::new();
        };
        let mut merged = HashMap::new();
        if let Some(ptrans) = prof
            .extends
            .as_ref()
            .and_then(|pk| self.profiles.get(pk))
            .and_then(|p| p.transitions.as_ref())
        {
            merged.extend(ptrans.clone());
        }
        if let Some(trans) = &prof.transitions {
            for (k, v) in trans {
                merged.insert(k.clone(), v.clone());
            }
        }
        merged
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_bone(mode: &str, x: f32) -> BoneModSpec {
        BoneModSpec {
            mode: Some(mode.to_string()),
            x: Some(x),
            y: None,
            rot: None,
            sx: None,
            sy: None,
            dx: None,
            dy: None,
            drot: None,
            dsx: None,
            dsy: None,
            set_sx: None,
            set_sy: None,
            osc_x: None,
            osc_y: None,
            osc_rot: None,
        }
    }

    #[test]
    fn test_merge_clip_spec_merges_all_override_fields() {
        let mut profiles = HashMap::new();
        let mut parent_clips = HashMap::new();
        parent_clips.insert(
            "sit".to_string(),
            CustomClipSpec {
                base_anim: Some("Relax".to_string()),
                base_time_start: Some(0.15),
                base_time_speed: Some(0.20),
                duration: Some(1.5),
                ik_mix: Some(HashMap::from([
                    ("ik_leg_l".to_string(), 0.8),
                    ("ik_leg_r".to_string(), 0.8),
                ])),
                transform_mix: Some(HashMap::from([
                    ("tr_hip".to_string(), TransformMixSpec { rot: Some(0.5), tr: Some(0.25) }),
                    ("tr_head".to_string(), TransformMixSpec { rot: Some(0.3), tr: None }),
                ])),
                bones: Some(HashMap::from([
                    ("thigh_l".to_string(), make_bone("set", 10.0)),
                    ("thigh_r".to_string(), make_bone("set", -10.0)),
                ])),
            },
        );
        profiles.insert(
            "base_sit".to_string(),
            CustomProfile {
                extends: None,
                clips: Some(parent_clips),
                transitions: None,
            },
        );

        let mut child_clips = HashMap::new();
        child_clips.insert(
            "sit".to_string(),
            CustomClipSpec {
                base_anim: Some("Idle".to_string()),
                base_time_start: Some(0.42),
                base_time_speed: Some(0.65),
                duration: Some(2.2),
                ik_mix: Some(HashMap::from([
                    ("ik_leg_r".to_string(), 0.15),
                    ("ik_arm".to_string(), 0.9),
                ])),
                transform_mix: Some(HashMap::from([
                    ("tr_head".to_string(), TransformMixSpec { rot: Some(0.9), tr: Some(0.4) }),
                    ("tr_cape".to_string(), TransformMixSpec { rot: None, tr: Some(0.7) }),
                ])),
                bones: Some(HashMap::from([
                    ("thigh_r".to_string(), make_bone("set", -22.0)),
                    ("foot_l".to_string(), make_bone("add", 5.0)),
                ])),
            },
        );
        profiles.insert(
            "child_op".to_string(),
            CustomProfile {
                extends: Some("base_sit".to_string()),
                clips: Some(child_clips),
                transitions: None,
            },
        );

        let store = CustomPoseStore { profiles };
        let merged = store.clips_for("child_op");
        let sit = merged.get("sit").expect("merged sit clip");

        assert_eq!(sit.base_anim.as_deref(), Some("Idle"));
        assert_eq!(sit.base_time_start, Some(0.42));
        assert_eq!(sit.base_time_speed, Some(0.65));
        assert_eq!(sit.duration, Some(2.2));

        let ik = sit.ik_mix.as_ref().expect("ik_mix");
        assert_eq!(ik.get("ik_leg_l").copied(), Some(0.8));
        assert_eq!(ik.get("ik_leg_r").copied(), Some(0.15));
        assert_eq!(ik.get("ik_arm").copied(), Some(0.9));

        let tr = sit.transform_mix.as_ref().expect("transform_mix");
        assert_eq!(tr.get("tr_hip").and_then(|v| v.rot), Some(0.5));
        assert_eq!(tr.get("tr_hip").and_then(|v| v.tr), Some(0.25));
        assert_eq!(tr.get("tr_head").and_then(|v| v.rot), Some(0.9));
        assert_eq!(tr.get("tr_head").and_then(|v| v.tr), Some(0.4));
        assert_eq!(tr.get("tr_cape").and_then(|v| v.tr), Some(0.7));

        let bones = sit.bones.as_ref().expect("bones");
        assert_eq!(bones.get("thigh_l").and_then(|b| b.x), Some(10.0));
        assert_eq!(bones.get("thigh_r").and_then(|b| b.x), Some(-22.0));
        assert_eq!(bones.get("foot_l").and_then(|b| b.x), Some(5.0));
    }

    #[test]
    fn test_merge_clip_spec_preserves_parent_when_override_fields_are_none() {
        let mut merged = HashMap::new();
        merged.insert(
            "sit".to_string(),
            CustomClipSpec {
                base_anim: Some("Relax".to_string()),
                base_time_start: Some(0.3),
                base_time_speed: Some(0.5),
                duration: Some(1.8),
                ik_mix: None,
                transform_mix: None,
                bones: None,
            },
        );
        let override_spec = CustomClipSpec {
            base_anim: None,
            base_time_start: None,
            base_time_speed: None,
            duration: None,
            ik_mix: Some(HashMap::from([("ik_a".to_string(), 0.4)])),
            transform_mix: None,
            bones: None,
        };
        CustomPoseStore::merge_clip_spec(&mut merged, "sit", &override_spec);
        let sit = merged.get("sit").unwrap();
        assert_eq!(sit.base_anim.as_deref(), Some("Relax"));
        assert_eq!(sit.base_time_start, Some(0.3));
        assert_eq!(sit.base_time_speed, Some(0.5));
        assert_eq!(sit.duration, Some(1.8));
        assert_eq!(sit.ik_mix.as_ref().and_then(|m| m.get("ik_a")).copied(), Some(0.4));
    }

    #[test]
    fn test_transitions_for_merges_extends_and_handles_missing_field() {
        let legacy_json = r#"{
            "profiles": {
                "legacy_op": {
                    "clips": {
                        "sit": { "baseAnim": "Relax" }
                    }
                }
            }
        }"#;
        let parsed: CustomPosesFile = serde_json::from_str(legacy_json).expect("legacy json");
        let legacy_store = CustomPoseStore {
            profiles: parsed.profiles.unwrap_or_default(),
        };
        assert!(legacy_store.transitions_for("legacy_op").is_empty());

        let trans_json = r#"{
            "profiles": {
                "base_boss": {
                    "transitions": {
                        "Skill_Begin": ["Skill_Begin", "Skill_Loop", "Skill_End"],
                        "Sleep": ["Sleep", "Sleep_End"]
                    }
                },
                "child_boss": {
                    "extends": "base_boss",
                    "transitions": {
                        "Skill_Begin": ["Skill_Begin", "Skill_End"],
                        "Interact": ["Interact"]
                    }
                }
            }
        }"#;
        let parsed_t: CustomPosesFile = serde_json::from_str(trans_json).expect("transitions json");
        let store = CustomPoseStore {
            profiles: parsed_t.profiles.unwrap_or_default(),
        };
        let merged = store.transitions_for("child_boss");
        assert_eq!(
            merged.get("Skill_Begin"),
            Some(&vec![
                "Skill_Begin".to_string(),
                "Skill_End".to_string()
            ])
        );
        assert_eq!(
            merged.get("Sleep"),
            Some(&vec!["Sleep".to_string(), "Sleep_End".to_string()])
        );
        assert_eq!(
            merged.get("Interact"),
            Some(&vec!["Interact".to_string()])
        );
    }
}
