//! Squad formation, companion slot configuration, and preset settings (Sprint 4.0).
#![allow(dead_code)] // Wave B FE APIs (Sprint 4)

use serde::{Deserialize, Serialize};

pub const DEFAULT_FORMATION_SPACING_PX: f32 = 120.0;
pub const MIN_FORMATION_SPACING_PX: f32 = 60.0;
pub const MAX_FORMATION_SPACING_PX: f32 = 260.0;
pub const MIN_SLOT_SCALE_OVERRIDE: f32 = 0.5;
pub const MAX_SLOT_SCALE_OVERRIDE: f32 = 1.5;
pub const MAX_SQUAD_PRESETS: usize = 8;
pub const MAX_SQUAD_PRESET_NAME_CHARS: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompanionBehavior {
    #[default]
    Follow,
    Roam,
    Guard,
    Rest,
}

impl CompanionBehavior {
    pub fn next(self) -> Self {
        match self {
            Self::Follow => Self::Roam,
            Self::Roam => Self::Guard,
            Self::Guard => Self::Rest,
            Self::Rest => Self::Follow,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FormationMode {
    #[default]
    Free,
    Line,
    VFormation,
    Orbit,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompanionSlotConfig {
    pub pet_id: String,
    pub mode: CompanionBehavior,
    #[serde(deserialize_with = "deserialize_opt_slot_scale")]
    pub scale_override: Option<f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SquadPreset {
    pub name: String,
    pub main_pet: String,
    pub companions: Vec<CompanionSlotConfig>,
    pub formation: FormationMode,
    #[serde(deserialize_with = "deserialize_formation_spacing")]
    pub spacing_px: f32,
    pub swarm_on: bool,
}

impl Default for SquadPreset {
    fn default() -> Self {
        Self {
            name: String::new(),
            main_pet: String::new(),
            companions: Vec::new(),
            formation: FormationMode::Free,
            spacing_px: DEFAULT_FORMATION_SPACING_PX,
            swarm_on: false,
        }
    }
}

/// NaN/Inf-safe clamp for formation spacing (60.0..=260.0, fallback 120.0).
#[inline]
pub fn clamp_formation_spacing(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(MIN_FORMATION_SPACING_PX, MAX_FORMATION_SPACING_PX)
    } else {
        DEFAULT_FORMATION_SPACING_PX
    }
}

/// NaN/Inf-safe clamp for per-slot scale override (0.5..=1.5).
#[inline]
pub fn clamp_slot_scale_override(v: Option<f32>) -> Option<f32> {
    v.filter(|x| x.is_finite())
        .map(|x| x.clamp(MIN_SLOT_SCALE_OVERRIDE, MAX_SLOT_SCALE_OVERRIDE))
}

pub(super) fn default_formation_spacing_px() -> f32 {
    DEFAULT_FORMATION_SPACING_PX
}

pub(super) fn deserialize_formation_spacing<'de, D>(de: D) -> Result<f32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = f32::deserialize(de)?;
    Ok(clamp_formation_spacing(raw))
}

fn deserialize_opt_slot_scale<'de, D>(de: D) -> Result<Option<f32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<f32>::deserialize(de)?;
    Ok(clamp_slot_scale_override(raw))
}

/// Synchronizes `companion_configs` with `companion_pets`:
/// preserves existing behavior/scale for matching `pet_id`, deduplicates IDs,
/// removes any entry colliding with `main_pet`, and clamps `scale_override`.
pub fn sync_companion_configs(
    main_pet: &str,
    companion_pets: &[String],
    existing: &mut Vec<CompanionSlotConfig>,
) {
    let mut synced = Vec::with_capacity(companion_pets.len());
    for raw_id in companion_pets {
        let id = raw_id.trim();
        if id.is_empty() || id == main_pet || synced.iter().any(|c: &CompanionSlotConfig| c.pet_id == id) {
            continue;
        }
        if let Some(prev) = existing.iter().find(|c| c.pet_id == id) {
            synced.push(CompanionSlotConfig {
                pet_id: id.to_string(),
                mode: prev.mode,
                scale_override: clamp_slot_scale_override(prev.scale_override),
            });
        } else {
            synced.push(CompanionSlotConfig {
                pet_id: id.to_string(),
                mode: CompanionBehavior::Follow,
                scale_override: None,
            });
        }
    }
    *existing = synced;
}

/// Trims preset name, falls back to `"Đội hình #<N>"` when empty, and caps at 32 UTF-8 chars.
pub fn sanitize_squad_preset_name(raw: &str, fallback_index: usize) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_SQUAD_PRESET_NAME_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        format!("Đội hình #{}", fallback_index.max(1))
    } else {
        trimmed.to_string()
    }
}

/// Upserts a squad preset: case-insensitive name match overwrites in-place (even at 8/8),
/// while a 9th distinct name is rejected. Clamps spacing and slot scales, and drops `main_pet` overlap.
pub fn upsert_squad_preset(
    presets: &mut Vec<SquadPreset>,
    mut preset: SquadPreset,
) -> Result<(), &'static str> {
    preset.name = sanitize_squad_preset_name(&preset.name, presets.len().saturating_add(1));
    preset.spacing_px = clamp_formation_spacing(preset.spacing_px);
    let mut deduped = Vec::with_capacity(preset.companions.len());
    for mut slot in preset.companions {
        let id = slot.pet_id.trim().to_string();
        if id.is_empty()
            || id == preset.main_pet
            || deduped.iter().any(|c: &CompanionSlotConfig| c.pet_id == id)
        {
            continue;
        }
        slot.pet_id = id;
        slot.scale_override = clamp_slot_scale_override(slot.scale_override);
        deduped.push(slot);
    }
    preset.companions = deduped;

    if let Some(pos) = presets
        .iter()
        .position(|p| p.name.to_lowercase() == preset.name.to_lowercase())
    {
        presets[pos] = preset;
        return Ok(());
    }
    if presets.len() >= MAX_SQUAD_PRESETS {
        return Err("squad_presets_full");
    }
    presets.push(preset);
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn test_nan_inf_and_bounds_clamps() {
        assert_eq!(clamp_formation_spacing(f32::NAN), DEFAULT_FORMATION_SPACING_PX);
        assert_eq!(clamp_formation_spacing(f32::INFINITY), DEFAULT_FORMATION_SPACING_PX);
        assert_eq!(clamp_formation_spacing(f32::NEG_INFINITY), DEFAULT_FORMATION_SPACING_PX);
        assert_eq!(clamp_formation_spacing(10.0), MIN_FORMATION_SPACING_PX);
        assert_eq!(clamp_formation_spacing(999.0), MAX_FORMATION_SPACING_PX);
        assert_eq!(clamp_formation_spacing(150.0), 150.0);

        assert_eq!(clamp_slot_scale_override(Some(f32::NAN)), None);
        assert_eq!(clamp_slot_scale_override(Some(f32::INFINITY)), None);
        assert_eq!(clamp_slot_scale_override(Some(0.1)), Some(0.5));
        assert_eq!(clamp_slot_scale_override(Some(3.0)), Some(1.5));
        assert_eq!(clamp_slot_scale_override(Some(1.1)), Some(1.1));
    }

    #[test]
    fn test_sync_companion_configs_dedup_and_exclude_main() {
        let mut existing = vec![
            CompanionSlotConfig {
                pet_id: "p2".into(),
                mode: CompanionBehavior::Guard,
                scale_override: Some(2.4),
            },
            CompanionSlotConfig {
                pet_id: "stale".into(),
                mode: CompanionBehavior::Rest,
                scale_override: None,
            },
        ];
        let desired = vec![
            "main_p".into(),
            "p2".into(),
            "p2".into(),
            "p3".into(),
            "  ".into(),
        ];
        sync_companion_configs("main_p", &desired, &mut existing);
        assert_eq!(existing.len(), 2);
        assert_eq!(existing[0].pet_id, "p2");
        assert_eq!(existing[0].mode, CompanionBehavior::Guard);
        assert_eq!(existing[0].scale_override, Some(1.5));
        assert_eq!(existing[1].pet_id, "p3");
        assert_eq!(existing[1].mode, CompanionBehavior::Follow);
        assert_eq!(existing[1].scale_override, None);
    }

    #[test]
    fn test_preset_crud_vietnamese_utf8_and_cap_8() {
        let long_vn = "Đội hình chiến đấu siêu cấp vũ trụ Rhodes Island 12345";
        let sanitized = sanitize_squad_preset_name(long_vn, 1);
        assert!(sanitized.chars().count() <= MAX_SQUAD_PRESET_NAME_CHARS);
        assert_eq!(sanitize_squad_preset_name("   ", 3), "Đội hình #3");

        let mut presets = Vec::new();
        for i in 1..=MAX_SQUAD_PRESETS {
            let res = upsert_squad_preset(
                &mut presets,
                SquadPreset {
                    name: format!("Squad {i}"),
                    main_pet: "amiya".into(),
                    spacing_px: 500.0,
                    ..SquadPreset::default()
                },
            );
            assert!(res.is_ok());
        }
        assert_eq!(presets.len(), MAX_SQUAD_PRESETS);
        assert_eq!(presets[0].spacing_px, MAX_FORMATION_SPACING_PX);

        // Overwrite case-insensitive at 8/8 succeeds
        let overwrite = upsert_squad_preset(
            &mut presets,
            SquadPreset {
                name: "squad 1".into(),
                main_pet: "kalts".into(),
                spacing_px: f32::NAN,
                ..SquadPreset::default()
            },
        );
        assert!(overwrite.is_ok());
        assert_eq!(presets.len(), MAX_SQUAD_PRESETS);
        assert_eq!(presets[0].main_pet, "kalts");
        assert_eq!(presets[0].spacing_px, DEFAULT_FORMATION_SPACING_PX);

        // 9th distinct name rejected
        let ninth = upsert_squad_preset(
            &mut presets,
            SquadPreset {
                name: "Squad 9".into(),
                ..SquadPreset::default()
            },
        );
        assert!(ninth.is_err());
        assert_eq!(presets.len(), MAX_SQUAD_PRESETS);
    }

    #[test]
    fn test_snooze_and_squad_settings_serde_compat() {
        use super::super::PetSettings;
        let old: PetSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.snooze_alerts_until_epoch, 0);
        assert!(old.companion_configs.is_empty());
        assert_eq!(old.formation_mode, FormationMode::Free);
        assert_eq!(old.formation_spacing_px, DEFAULT_FORMATION_SPACING_PX);
        assert!(old.squad_presets.is_empty());

        let snake: PetSettings = serde_json::from_str(
            r#"{"snooze_alerts_until_epoch":1700000000,"formation_mode":"Orbit","formation_spacing_px":999.0}"#,
        ).unwrap();
        assert_eq!(snake.snooze_alerts_until_epoch, 1700000000);
        assert_eq!(snake.formation_mode, FormationMode::Orbit);
        assert_eq!(snake.formation_spacing_px, MAX_FORMATION_SPACING_PX);

        let camel: PetSettings = serde_json::from_str(
            r#"{"snoozeAlertsUntilEpoch":1800000000,"formationMode":"VFormation","formationSpacingPx":20.0}"#,
        ).unwrap();
        assert_eq!(camel.snooze_alerts_until_epoch, 1800000000);
        assert_eq!(camel.formation_mode, FormationMode::VFormation);
        assert_eq!(camel.formation_spacing_px, MIN_FORMATION_SPACING_PX);
    }
}
