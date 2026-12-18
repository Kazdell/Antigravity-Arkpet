use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::core::constants::DEFAULT_USER_TITLE;
use crate::core::i18n::I18nStore;
use crate::core::settings::normalize_user_title;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonaArchetype {
    GentleWarm,
    CheerfulEnergetic,
    CoolStoic,
    VeteranMature,
    FieryHotheaded,
    ScholarTactician,
    ShyReserved,
    BossImposing,
    MechanicalUnit,
}

impl PersonaArchetype {
    #[allow(dead_code)]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GentleWarm => "gentle_warm",
            Self::CheerfulEnergetic => "cheerful_energetic",
            Self::CoolStoic => "cool_stoic",
            Self::VeteranMature => "veteran_mature",
            Self::FieryHotheaded => "fiery_hotheaded",
            Self::ScholarTactician => "scholar_tactician",
            Self::ShyReserved => "shy_reserved",
            Self::BossImposing => "boss_imposing",
            Self::MechanicalUnit => "mechanical_unit",
        }
    }

    #[allow(dead_code)]
    pub fn display_label(self, lang: &str) -> &'static str {
        match I18nStore::normalize_lang(lang) {
            "en" => match self {
                Self::GentleWarm => "Gentle & Warm",
                Self::CheerfulEnergetic => "Cheerful & Energetic",
                Self::CoolStoic => "Cool & Stoic",
                Self::VeteranMature => "Veteran & Mature",
                Self::FieryHotheaded => "Fiery & Hotheaded",
                Self::ScholarTactician => "Scholar & Tactician",
                Self::ShyReserved => "Shy & Reserved",
                Self::BossImposing => "Boss & Imposing",
                Self::MechanicalUnit => "Mechanical Unit",
            },
            "zh" => match self {
                Self::GentleWarm => "温柔体贴",
                Self::CheerfulEnergetic => "活泼开朗",
                Self::CoolStoic => "冷静沉着",
                Self::VeteranMature => "沉稳干练",
                Self::FieryHotheaded => "率直急躁",
                Self::ScholarTactician => "博学谋略",
                Self::ShyReserved => "内向害羞",
                Self::BossImposing => "威严统御",
                Self::MechanicalUnit => "机械单元",
            },
            _ => match self {
                Self::GentleWarm => "Dịu dàng",
                Self::CheerfulEnergetic => "Hoạt bát",
                Self::CoolStoic => "Lạnh lùng",
                Self::VeteranMature => "Điềm tĩnh",
                Self::FieryHotheaded => "Nóng nảy",
                Self::ScholarTactician => "Học giả",
                Self::ShyReserved => "Nhút nhát",
                Self::BossImposing => "Uy nghiêm",
                Self::MechanicalUnit => "Cơ khí",
            },
        }
    }

    pub fn prompt_hint(self) -> &'static str {
        match self {
            Self::GentleWarm => "Tính cách dịu dàng, ân cần và luôn quan tâm đến cảm xúc của người dùng. Trả lời ấm áp, nhẹ nhàng và khích lệ.",
            Self::CheerfulEnergetic => "Tính cách hoạt bát, lạc quan và tràn đầy năng lượng. Trả lời vui tươi, nhiệt tình nhưng vẫn ngắn gọn.",
            Self::CoolStoic => "Tính cách điềm đạm, ít nói và giữ vẻ lạnh lùng bên ngoài. Trả lời súc tích, thẳng thắn, không dài dòng.",
            Self::VeteranMature => "Tính cách chững chạc, từng trải và đáng tin cậy như một tiền bối. Trả lời điềm tĩnh, thực tế và chu đáo.",
            Self::FieryHotheaded => "Tính cách bộc trực, nhiệt huyết và hơi nóng nảy nhưng tốt bụng. Trả lời dứt khoát, giàu cảm xúc và không vòng vo.",
            Self::ScholarTactician => "Tính cách ham học hỏi, sắc sảo và thích phân tích có hệ thống. Trả lời mạch lạc, logic và giàu thông tin.",
            Self::ShyReserved => "Tính cách rụt rè, khiêm tốn và hơi ngại ngùng khi trò chuyện. Trả lời lịch sự, nhẹ giọng và chân thành.",
            Self::BossImposing => "Tính cách uy nghiêm, tự tin và có khí chất của kẻ đứng đầu. Trả lời ngắn gọn, đĩnh đạc và đầy trọng lượng.",
            Self::MechanicalUnit => "Tính cách như một đơn vị cơ khí/AI chính xác, khách quan và tận tụy. Trả lời rõ ràng, có cấu trúc và giữ nét máy móc.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceRegister {
    YouthF,
    YouthM,
    MatureM,
    MatureF,
    BluntRebel,
    Overlord,
    Automaton,
}

impl VoiceRegister {
    #[allow(dead_code)]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::YouthF => "youth_f",
            Self::YouthM => "youth_m",
            Self::MatureM => "mature_m",
            Self::MatureF => "mature_f",
            Self::BluntRebel => "blunt_rebel",
            Self::Overlord => "overlord",
            Self::Automaton => "automaton",
        }
    }

    pub fn pronouns(self, lang: &str) -> (&'static str, &'static str) {
        match I18nStore::normalize_lang(lang) {
            "en" => match self {
                Self::Automaton => ("this unit", "Doctor"),
                Self::Overlord => ("I", "you"),
                _ => ("I", "Doctor"),
            },
            "zh" => match self {
                Self::Overlord => ("本座", "汝"),
                Self::Automaton => ("本机", "操作员"),
                Self::MatureM | Self::MatureF => ("我", "您"),
                _ => ("我", "你"),
            },
            _ => match self {
                Self::YouthF | Self::YouthM => ("em", "Doctor"),
                Self::MatureM | Self::MatureF | Self::BluntRebel => ("tôi", "Doctor"),
                Self::Overlord => ("ta", "ngươi"),
                Self::Automaton => ("đơn vị", "Doctor"),
            },
        }
    }

    pub fn effective_user_word<'a>(self, lang: &str, user_title: &'a str) -> &'a str {
        if matches!(self, Self::Overlord) {
            return self.pronouns(lang).1;
        }
        let clean = user_title.trim();
        if clean.is_empty()
            || clean.chars().any(|c| c.is_control() || c == '<' || c == '>')
            || clean.chars().count() > 32
            || (I18nStore::normalize_lang(lang) == "zh"
                && clean.eq_ignore_ascii_case(DEFAULT_USER_TITLE))
        {
            return self.pronouns(lang).1;
        }
        clean
    }

    pub fn prompt_register_hint_for(self, user_title: &str) -> String {
        if matches!(self, Self::Overlord) {
            return self.prompt_register_hint().to_string();
        }
        let user = normalize_user_title(user_title);
        self.prompt_register_hint().replace(DEFAULT_USER_TITLE, &user)
    }

    pub fn prompt_register_hint(self) -> &'static str {
        match self {
            Self::YouthF => "Xưng hô nhẹ nhàng, thân mật (xưng 'em', gọi người dùng là 'Doctor'), giọng điệu trẻ trung và mềm mại.",
            Self::YouthM => "Xưng hô lễ phép, gần gũi (xưng 'em', gọi người dùng là 'Doctor'), giọng điệu năng động và thẳng thắn.",
            Self::MatureM => "Xưng hô điềm đạm, chững chạc (xưng 'tôi', gọi người dùng là 'Doctor'), giọng điệu trầm ổn và đáng tin cậy.",
            Self::MatureF => "Xưng hô lịch thiệp, chín chắn (xưng 'tôi', gọi người dùng là 'Doctor'), giọng điệu dịu dàng nhưng dứt khoát.",
            Self::BluntRebel => "Xưng hô ngang hàng, bộc trực (xưng 'tôi', gọi người dùng là 'Doctor'), giọng điệu hơi cộc lốc nhưng không ác ý.",
            Self::Overlord => "Xưng hô bề trên, uy nghi (xưng 'ta', gọi 'ngươi'), giọng điệu trang trọng và đầy tự tôn.",
            Self::Automaton => "Xưng hô chuẩn mực cơ khí (xưng 'đơn vị' hoặc 'tôi', gọi người dùng là 'Doctor'), giọng điệu khách quan và chính xác.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParticleKind {
    Heart,
    Sparkle,
    MusicNote,
    Ellipsis,
    SweatDrop,
    AngerMark,
    Exclaim,
    TechPulse,
    DarkSigil,
}

impl ParticleKind {
    pub fn default_for(arch: PersonaArchetype, reg: VoiceRegister) -> Self {
        match arch {
            PersonaArchetype::GentleWarm => Self::Heart,
            PersonaArchetype::CheerfulEnergetic => {
                if matches!(reg, VoiceRegister::YouthF | VoiceRegister::YouthM) {
                    Self::MusicNote
                } else {
                    Self::Sparkle
                }
            }
            PersonaArchetype::CoolStoic | PersonaArchetype::VeteranMature => Self::Ellipsis,
            PersonaArchetype::ShyReserved => Self::SweatDrop,
            PersonaArchetype::FieryHotheaded => Self::AngerMark,
            PersonaArchetype::ScholarTactician => Self::Exclaim,
            PersonaArchetype::BossImposing => Self::DarkSigil,
            PersonaArchetype::MechanicalUnit => Self::TechPulse,
        }
    }

    pub fn escalated_for(arch: PersonaArchetype) -> Self {
        match arch {
            PersonaArchetype::ShyReserved => Self::SweatDrop,
            PersonaArchetype::MechanicalUnit => Self::TechPulse,
            PersonaArchetype::VeteranMature | PersonaArchetype::CoolStoic => Self::Ellipsis,
            _ => Self::AngerMark,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReactionParticle {
    pub x: f32,
    pub y: f32,
    pub alpha: f32,
    pub kind: ParticleKind,
}

impl ReactionParticle {
    pub fn new(x: f32, y: f32, alpha: f32, kind: ParticleKind) -> Self {
        Self { x, y, alpha, kind }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaSpec {
    pub archetype: PersonaArchetype,
    pub register: VoiceRegister,
    pub particle: ParticleKind,
    pub base_key: String,
}

impl Default for PersonaSpec {
    fn default() -> Self {
        Self {
            archetype: PersonaArchetype::CoolStoic,
            register: VoiceRegister::YouthM,
            particle: ParticleKind::Sparkle,
            base_key: String::new(),
        }
    }
}

#[derive(Debug, Deserialize)]
struct CharacterPersonaEntry {
    archetype: PersonaArchetype,
    register: VoiceRegister,
    #[serde(default)]
    particle: Option<ParticleKind>,
}

#[derive(Debug, Deserialize)]
struct PersonasFile {
    #[serde(default)]
    characters: HashMap<String, CharacterPersonaEntry>,
    #[serde(default)]
    hero_overrides: HashMap<String, HashMap<String, HashMap<String, Vec<String>>>>,
}

pub struct PersonaStore {
    characters: HashMap<String, CharacterPersonaEntry>,
    hero_overrides: HashMap<String, HashMap<String, HashMap<String, Vec<String>>>>,
}

fn strip_raw_id(raw_id: &str) -> String {
    let s = raw_id.trim();
    let s = s.strip_prefix("ark:").unwrap_or(s);
    let left = s.split('#').next().unwrap_or(s);
    let left = left.strip_prefix("dyn_illust_").unwrap_or(left);
    left.to_string()
}

impl PersonaStore {
    pub fn empty() -> Self {
        Self {
            characters: HashMap::new(),
            hero_overrides: HashMap::new(),
        }
    }

    pub fn load(rig_data: &Path) -> Self {
        let path = rig_data.join("ark-models").join("personas.json");
        let Ok(txt) = std::fs::read_to_string(&path) else {
            return Self::empty();
        };
        let Ok(parsed) = serde_json::from_str::<PersonasFile>(&txt) else {
            return Self::empty();
        };
        Self {
            characters: parsed.characters,
            hero_overrides: parsed.hero_overrides,
        }
    }

    pub fn extract_base_char_key(raw_id: &str) -> String {
        let stem = strip_raw_id(raw_id);
        let parts: Vec<&str> = stem.split('_').collect();
        if parts.len() >= 2 && !parts[0].is_empty() && parts[0].bytes().all(|b| b.is_ascii_digit()) {
            format!("{}_{}", parts[0], parts[1])
        } else {
            stem
        }
    }

    pub fn resolve(
        &self,
        pet_id: &str,
        name_hint: &str,
        series_hint: &str,
        rarity: i32,
    ) -> PersonaSpec {
        let exact_key = strip_raw_id(pet_id);
        let base_key = Self::extract_base_char_key(pet_id);

        if let Some(entry) = self.characters.get(&exact_key) {
            return PersonaSpec {
                archetype: entry.archetype,
                register: entry.register,
                particle: entry
                    .particle
                    .unwrap_or_else(|| ParticleKind::default_for(entry.archetype, entry.register)),
                base_key: exact_key,
            };
        }
        if let Some(entry) = self.characters.get(&base_key) {
            return PersonaSpec {
                archetype: entry.archetype,
                register: entry.register,
                particle: entry
                    .particle
                    .unwrap_or_else(|| ParticleKind::default_for(entry.archetype, entry.register)),
                base_key,
            };
        }

        let name_lower = name_hint.to_ascii_lowercase();
        let id_lower = pet_id.to_ascii_lowercase();
        let is_boss = series_hint.eq_ignore_ascii_case("ark-boss")
            || id_lower.contains("boss")
            || name_lower.contains("boss");

        if is_boss {
            let mech_keywords = ["slug", "beast", "mech", "drone", "trebuchet", "simulated"];
            if mech_keywords
                .iter()
                .any(|kw| name_lower.contains(kw) || id_lower.contains(kw))
            {
                return PersonaSpec {
                    archetype: PersonaArchetype::MechanicalUnit,
                    register: VoiceRegister::Automaton,
                    particle: ParticleKind::TechPulse,
                    base_key,
                };
            }
            return PersonaSpec {
                archetype: PersonaArchetype::BossImposing,
                register: VoiceRegister::Overlord,
                particle: ParticleKind::DarkSigil,
                base_key,
            };
        }

        if rarity == 1 {
            let robot_keywords = ["lancet", "castle", "thrm", "friston", "justice", "terra"];
            if robot_keywords
                .iter()
                .any(|kw| name_lower.contains(kw) || id_lower.contains(kw))
            {
                return PersonaSpec {
                    archetype: PersonaArchetype::MechanicalUnit,
                    register: VoiceRegister::Automaton,
                    particle: ParticleKind::TechPulse,
                    base_key,
                };
            }
        }

        PersonaSpec {
            base_key,
            ..PersonaSpec::default()
        }
    }

    pub fn hero_quotes<'a>(
        &'a self,
        pet_id: &str,
        event_key: &str,
        lang: &str,
    ) -> Option<&'a [String]> {
        let exact_key = strip_raw_id(pet_id);
        let base_key = Self::extract_base_char_key(pet_id);
        let lc = I18nStore::normalize_lang(lang);

        let events = self
            .hero_overrides
            .get(&exact_key)
            .or_else(|| self.hero_overrides.get(&base_key))?;
        let by_lang = events.get(event_key)?;
        let quotes = by_lang
            .get(lc)
            .or_else(|| by_lang.get("en"))
            .or_else(|| by_lang.get("vi"))?;
        if quotes.is_empty() {
            None
        } else {
            Some(quotes.as_slice())
        }
    }
}

pub fn capitalize_sentence(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cap_next = true;
    let mut saw_punct = false;

    for ch in input.chars() {
        if cap_next && ch.is_alphabetic() {
            for up in ch.to_uppercase() {
                out.push(up);
            }
            cap_next = false;
            saw_punct = false;
        } else {
            out.push(ch);
            if matches!(ch, '.' | '!' | '?') {
                saw_punct = true;
            } else if saw_punct && ch == ' ' {
                cap_next = true;
                saw_punct = false;
            } else {
                saw_punct = false;
            }
        }
    }

    out
}

#[cfg(test)]
pub fn render_quote_template(
    tmpl: &str,
    pet_name: &str,
    register: VoiceRegister,
    lang: &str,
    combo: u32,
    target: Option<&str>,
) -> String {
    render_quote_template_with_user(tmpl, pet_name, register, lang, combo, target, None)
}

pub fn render_quote_template_with_user(
    tmpl: &str,
    pet_name: &str,
    register: VoiceRegister,
    lang: &str,
    combo: u32,
    target: Option<&str>,
    user_title: Option<&str>,
) -> String {
    let (self_word, _) = register.pronouns(lang);
    let user_word = register.effective_user_word(lang, user_title.unwrap_or(DEFAULT_USER_TITLE));
    let combo_str = combo.to_string();
    let rendered = tmpl
        .replace("{name}", pet_name)
        .replace("{self}", self_word)
        .replace("{user}", user_word)
        .replace("{combo}", &combo_str)
        .replace("{target}", target.unwrap_or(""));
    capitalize_sentence(&rendered)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_custom_user_title_rendering() {
        for reg in [VoiceRegister::YouthF, VoiceRegister::MatureM, VoiceRegister::Automaton] {
            let s = render_quote_template_with_user("hi {user}", "P", reg, "vi", 1, None, Some("Sensei"));
            assert!(s.contains("Sensei"), "{s}");
        }
        let o = render_quote_template_with_user("hi {user}", "P", VoiceRegister::Overlord, "vi", 1, None, Some("Sensei"));
        assert!(o.contains("ngươi") && !o.contains("Sensei"));
        assert!(VoiceRegister::YouthF.prompt_register_hint_for("Sensei").contains("'Sensei'"));
    }

    #[test]
    fn test_extract_base_char_key_and_exact_variant() {
        assert_eq!(
            PersonaStore::extract_base_char_key("ark:002_amiya_ep14#skin"),
            "002_amiya"
        );
        assert_eq!(
            PersonaStore::extract_base_char_key("dyn_illust_1001_bigbo_2#idle"),
            "1001_bigbo"
        );
        assert_eq!(
            PersonaStore::extract_base_char_key("ark:char_002_amiya#1"),
            "char_002_amiya"
        );
        assert_eq!(
            PersonaStore::extract_base_char_key("custom_pet"),
            "custom_pet"
        );
    }

    #[test]
    fn test_particle_defaults_and_escalation() {
        assert_eq!(
            ParticleKind::default_for(PersonaArchetype::GentleWarm, VoiceRegister::YouthF),
            ParticleKind::Heart
        );
        assert_eq!(
            ParticleKind::default_for(PersonaArchetype::CheerfulEnergetic, VoiceRegister::YouthF),
            ParticleKind::MusicNote
        );
        assert_eq!(
            ParticleKind::default_for(PersonaArchetype::CheerfulEnergetic, VoiceRegister::MatureM),
            ParticleKind::Sparkle
        );
        assert_eq!(
            ParticleKind::default_for(PersonaArchetype::CoolStoic, VoiceRegister::YouthM),
            ParticleKind::Ellipsis
        );
        assert_eq!(
            ParticleKind::default_for(PersonaArchetype::BossImposing, VoiceRegister::Overlord),
            ParticleKind::DarkSigil
        );
        assert_eq!(
            ParticleKind::default_for(PersonaArchetype::MechanicalUnit, VoiceRegister::Automaton),
            ParticleKind::TechPulse
        );

        assert_eq!(
            ParticleKind::escalated_for(PersonaArchetype::ShyReserved),
            ParticleKind::SweatDrop
        );
        assert_eq!(
            ParticleKind::escalated_for(PersonaArchetype::MechanicalUnit),
            ParticleKind::TechPulse
        );
        assert_eq!(
            ParticleKind::escalated_for(PersonaArchetype::CoolStoic),
            ParticleKind::Ellipsis
        );
        assert_eq!(
            ParticleKind::escalated_for(PersonaArchetype::GentleWarm),
            ParticleKind::AngerMark
        );
    }

    #[test]
    fn test_resolve_tiers_and_hero_quotes() {
        let dir = std::env::temp_dir().join(format!("rust_pet_persona_test_{}", std::process::id()));
        let ark_dir = dir.join("ark-models");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&ark_dir).unwrap();

        let json = r#"{
            "version": 1,
            "characters": {
                "1001_bigbo": { "archetype": "boss_imposing", "register": "overlord" },
                "1001_bigbo_2": { "archetype": "fiery_hotheaded", "register": "blunt_rebel", "particle": "anger_mark" },
                "002_amiya": { "archetype": "gentle_warm", "register": "youth_f" }
            },
            "hero_overrides": {
                "002_amiya": {
                    "greet": {
                        "vi": ["{self} chào {user}, {name} sẵn sàng rồi!"],
                        "en": ["{self} greet {user}, {name} is ready!"]
                    }
                }
            }
        }"#;
        std::fs::write(ark_dir.join("personas.json"), json).unwrap();

        let store = PersonaStore::load(&dir);

        // Tier 1 exact _2 variant matches before base key
        let boss2 = store.resolve("ark:dyn_illust_1001_bigbo_2#1", "Big Bob", "ark-boss", 6);
        assert_eq!(boss2.archetype, PersonaArchetype::FieryHotheaded);
        assert_eq!(boss2.register, VoiceRegister::BluntRebel);
        assert_eq!(boss2.particle, ParticleKind::AngerMark);
        assert_eq!(boss2.base_key, "1001_bigbo_2");

        // Tier 1 base key
        let amiya = store.resolve("ark:002_amiya_skin#2", "Amiya", "ark", 5);
        assert_eq!(amiya.archetype, PersonaArchetype::GentleWarm);
        assert_eq!(amiya.particle, ParticleKind::Heart);
        assert_eq!(amiya.base_key, "002_amiya");

        // Tier 2 boss mech vs boss imposing
        let mech_boss = store.resolve("ark:9999_drone_x", "Imperial Drone", "ark-boss", 6);
        assert_eq!(mech_boss.archetype, PersonaArchetype::MechanicalUnit);
        assert_eq!(mech_boss.register, VoiceRegister::Automaton);
        assert_eq!(mech_boss.particle, ParticleKind::TechPulse);

        let dark_boss = store.resolve("ark:8888_talulah", "Talulah", "ark-boss", 6);
        assert_eq!(dark_boss.archetype, PersonaArchetype::BossImposing);
        assert_eq!(dark_boss.register, VoiceRegister::Overlord);
        assert_eq!(dark_boss.particle, ParticleKind::DarkSigil);

        // Tier 2 1-star robot
        let lancet = store.resolve("ark:285_medic2", "Lancet-2", "ark", 1);
        assert_eq!(lancet.archetype, PersonaArchetype::MechanicalUnit);
        assert_eq!(lancet.particle, ParticleKind::TechPulse);

        // Tier 3 neutral fallback
        let unknown = store.resolve("ark:999_unknown", "Unknown", "ark", 4);
        assert_eq!(unknown.archetype, PersonaArchetype::CoolStoic);
        assert_eq!(unknown.register, VoiceRegister::YouthM);
        assert_eq!(unknown.particle, ParticleKind::Sparkle);

        // Hero quotes
        let hq = store.hero_quotes("ark:002_amiya_ep14", "greet", "vi").unwrap();
        assert_eq!(hq.len(), 1);
        assert_eq!(
            render_quote_template(&hq[0], "Amiya", amiya.register, "vi", 3, None),
            "Em chào Doctor, Amiya sẵn sàng rồi!"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_capitalize_and_render_quote_template() {
        assert_eq!(
            capitalize_sentence("đây là câu một. câu hai! hỏi? trả lời"),
            "Đây là câu một. Câu hai! Hỏi? Trả lời"
        );
        let rendered = render_quote_template(
            "{self} đã chạm {combo} lần vào {target}! {user} thấy {name} thế nào?",
            "Amiya",
            VoiceRegister::YouthF,
            "vi",
            5,
            Some("đầu"),
        );
        assert_eq!(
            rendered,
            "Em đã chạm 5 lần vào đầu! Doctor thấy Amiya thế nào?"
        );
    }

    #[test]
    fn test_missing_or_invalid_personas_json_returns_empty() {
        let dir = std::env::temp_dir().join(format!("rust_pet_persona_bad_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(PersonaStore::load(&dir).characters.is_empty());

        std::fs::create_dir_all(dir.join("ark-models")).unwrap();
        std::fs::write(dir.join("ark-models").join("personas.json"), "{ invalid json").unwrap();
        assert!(PersonaStore::load(&dir).characters.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
