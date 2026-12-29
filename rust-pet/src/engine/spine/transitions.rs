use super::*;

impl SpinePlayer {
    pub fn is_finishing_action(&self) -> bool {
        self.finishing_tail
    }

    pub fn has_clip(&self, clip: &str) -> bool {
        if let Some(raw) = clip.strip_prefix("raw:") {
            return self.raw_anim_names.iter().any(|n| n == raw);
        }
        self.custom_clips.contains_key(clip) || self.clip_map.contains_key(clip)
    }

    pub fn is_seated(&self, clip: &str) -> bool {
        if matches!(clip, "sit" | "sleep") {
            return true;
        }
        if self.custom_clips.contains_key(clip) {
            return false;
        }
        let raw_opt = clip.strip_prefix("raw:").or_else(|| self.clip_map.get(clip).map(String::as_str));
        raw_opt.is_some_and(|a| {
            let l = a.to_ascii_lowercase();
            l.contains("sit") || l.contains("sleep")
        })
    }

    pub fn clip_duration(&self, clip: &str) -> f32 {
        if let Some(spec) = self.custom_clips.get(clip) {
            return spec.duration.unwrap_or(1.4).max(0.05);
        }
        let raw_opt = clip
            .strip_prefix("raw:")
            .or_else(|| self.clip_map.get(clip).map(String::as_str))
            .or_else(|| self.clip_map.get("idle").map(String::as_str));
        let raw_dur = raw_opt
            .and_then(|anim| self.anim_durations.get(anim).copied())
            .unwrap_or(1.8);
        if raw_dur > MIN_VALID_ANIM_DUR_SECS {
            // Add tiny mix padding without imposing an artificial upper/lower ceiling.
            raw_dur + ONESHOT_END_MIX_PAD_SECS
        } else {
            FALLBACK_CLIP_DUR_SECS
        }
    }

    pub(super) fn loop_stage_duration(&self, anim_name: &str) -> f32 {
        let raw_dur = self.anim_durations.get(anim_name).copied().unwrap_or(FALLBACK_CLIP_DUR_SECS);
        if raw_dur > MIN_VALID_ANIM_DUR_SECS {
            let cycles = if raw_dur < LOOP_SHORT_CLIP_THRESHOLD_SECS {
                LOOP_SHORT_REPEAT_CYCLES
            } else {
                1.0
            };
            raw_dur * cycles + LOOP_END_EXTRA_PAD_SECS
        } else {
            FALLBACK_CLIP_DUR_SECS
        }
    }

    pub fn resolve_transition_chain(&self, clip: &str) -> Vec<(String, f32)> {
        let custom_seq = self
            .custom_transitions
            .get(clip)
            .or_else(|| clip.strip_prefix("raw:").and_then(|r| self.custom_transitions.get(r)));
        if let Some(steps) = custom_seq.filter(|s| !s.is_empty()) {
            let mut out = Vec::with_capacity(steps.len());
            for step in steps {
                let raw_candidate = step.strip_prefix("raw:").unwrap_or(step.as_str());
                if let Some(exact_raw) = self.raw_anim_names.iter().find(|n| n.as_str() == raw_candidate) {
                    let resolved = format!("raw:{exact_raw}");
                    let dur = if is_loop_stage_clip(&resolved) {
                        self.loop_stage_duration(exact_raw)
                    } else {
                        self.clip_duration(&resolved)
                    };
                    out.push((resolved, dur));
                } else if self.has_clip(step) {
                    let dur = if is_loop_stage_clip(step) {
                        self.clip_map
                            .get(step.as_str())
                            .map(|a| self.loop_stage_duration(a))
                            .unwrap_or_else(|| self.clip_duration(step))
                    } else {
                        self.clip_duration(step)
                    };
                    out.push((step.clone(), dur));
                }
            }
            if !out.is_empty() {
                return out;
            }
        }

        if !clip.starts_with("raw:") && self.custom_clips.contains_key(clip) {
            return vec![(clip.to_string(), self.clip_duration(clip))];
        }

        let start_anim = clip
            .strip_prefix("raw:")
            .or_else(|| self.clip_map.get(clip).map(String::as_str))
            .unwrap_or("");
        if !start_anim.is_empty() {
            if let Some((stem, suffix)) = split_begin_or_start(start_anim) {
                let loop_target = format!("{stem}Loop{suffix}");
                let end_target = format!("{stem}End{suffix}");
                let loop_opt = self
                    .raw_anim_names
                    .iter()
                    .find(|n| n.eq_ignore_ascii_case(&loop_target) && n.as_str() != start_anim);
                let end_opt = self
                    .raw_anim_names
                    .iter()
                    .find(|n| n.eq_ignore_ascii_case(&end_target) && n.as_str() != start_anim);
                if loop_opt.is_some() || end_opt.is_some() {
                    let start_clip = format!("raw:{start_anim}");
                    let mut chain = Vec::with_capacity(3);
                    chain.push((start_clip.clone(), self.clip_duration(&start_clip)));
                    if let Some(loop_anim) = loop_opt {
                        chain.push((
                            format!("raw:{loop_anim}"),
                            self.loop_stage_duration(loop_anim),
                        ));
                    }
                    if let Some(end_anim) = end_opt {
                        let end_clip = format!("raw:{end_anim}");
                        chain.push((end_clip.clone(), self.clip_duration(&end_clip)));
                    }
                    return chain;
                }
            }
        }

        vec![(clip.to_string(), self.clip_duration(clip))]
    }

    pub fn wake_transition_clip(&self) -> Option<(String, f32)> {
        let sleep_anim = self.clip_map.get("sleep")?;
        if sleep_anim.is_empty() {
            return None;
        }
        let target = format!("{sleep_anim}_End");
        let end_anim = self
            .raw_anim_names
            .iter()
            .find(|n| n.eq_ignore_ascii_case(&target))?;
        let clip = format!("raw:{end_anim}");
        Some((clip.clone(), self.clip_duration(&clip)))
    }

    pub fn pick_touch_clip(&self, is_combo: bool, rand01: f32) -> String {
        let r = rand01.clamp(0.0, 0.999_999);
        if is_combo {
            let combat_pool: Vec<&str> = self
                .special_touch_anims
                .iter()
                .map(String::as_str)
                .filter(|n| {
                    let l = n.to_ascii_lowercase();
                    !l.contains("interact") || self.special_touch_anims.len() == 1
                })
                .collect();
            let pool = if combat_pool.is_empty() {
                self.special_touch_anims.iter().map(String::as_str).collect::<Vec<_>>()
            } else {
                combat_pool
            };
            if !pool.is_empty() {
                let idx = ((r * pool.len() as f32) as usize).min(pool.len() - 1);
                return format!("raw:{}", pool[idx]);
            }
            return if self.has_clip("attack") && r < 0.5 {
                "attack".to_string()
            } else {
                "special".to_string()
            };
        }
        if !self.special_touch_anims.is_empty() {
            if r < TOUCH_NORMAL_INTERACT_SPLIT {
                return "interact".to_string();
            }
            let frac = ((r - TOUCH_NORMAL_INTERACT_SPLIT) / (1.0 - TOUCH_NORMAL_INTERACT_SPLIT))
                .clamp(0.0, 0.999_999);
            let idx = ((frac * self.special_touch_anims.len() as f32) as usize)
                .min(self.special_touch_anims.len() - 1);
            return format!("raw:{}", self.special_touch_anims[idx]);
        }
        if r < 0.7 {
            "interact".to_string()
        } else {
            "special".to_string()
        }
    }

    /// Returns `(clip_id, raw_anim_name, duration_sec)` for all distinct animations on this Spine rig.
    #[cfg(test)]
    pub fn available_actions(&self) -> Vec<(String, String, f32)> {
        let mut out = Vec::new();
        let mut covered_raw: Vec<String> = Vec::new();
        for key in ["idle", "move", "sit", "sleep", "interact", "special"] {
            if let Some(raw) = self.clip_map.get(key) {
                if !raw.is_empty() {
                    covered_raw.push(raw.clone());
                    out.push((key.to_string(), raw.clone(), self.clip_duration(key)));
                }
            }
        }
        for raw in &self.raw_anim_names {
            if raw.is_empty() || covered_raw.iter().any(|c| c == raw) {
                continue;
            }
            let id = format!("raw:{raw}");
            let dur = self.clip_duration(&id);
            out.push((id, raw.clone(), dur));
        }
        for key in ["grab", "fall"] {
            if self.has_clip(key) {
                let raw = self.clip_map.get(key).cloned().unwrap_or_else(|| key.to_string());
                out.push((key.to_string(), raw, self.clip_duration(key)));
            }
        }
        out
    }
}

pub(super) fn is_action_clip(clip: &str, raw_anim: &str) -> bool {
    if matches!(clip, "work" | "special" | "interact" | "attack") {
        return true;
    }
    clip.strip_prefix("raw:").is_some_and(is_special_touch_anim_name)
        || (!matches!(clip, "idle" | "move" | "sit" | "sleep" | "grab" | "fall")
            && is_special_touch_anim_name(raw_anim))
}

pub(super) fn should_finish_current_action(urgent: bool, is_action: bool, dur: f32, elapsed: f32) -> bool {
    !urgent
        && is_action
        && dur > ACTION_FINISH_MIN_DUR_SECS
        && elapsed > ACTION_FINISH_EDGE_SECS
        && elapsed < (dur - ACTION_FINISH_EDGE_SECS)
}

pub(super) fn is_special_touch_anim_name(name: &str) -> bool {
    let l = name.trim().to_ascii_lowercase();
    if l.is_empty() {
        return false;
    }
    const EXCLUDE: &[&str] = &[
        "idle", "relax", "default", "stand", "move", "walk", "run", "sit", "sleep", "drag", "grab",
        "lift", "pick", "fall", "drop", "air", "die", "dead",
    ];
    !EXCLUDE.iter().any(|p| {
        l == *p
            || l.starts_with(&format!("{p}_"))
            || l.contains("idle")
            || l.contains("move")
            || l.contains("walk")
            || l.contains("sit")
            || l.contains("sleep")
    })
}

pub(super) fn collect_special_touch_anims(names: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for n in names {
        if is_special_touch_anim_name(n) && !out.iter().any(|x: &String| x == n) {
            out.push(n.clone());
        }
    }
    out
}
