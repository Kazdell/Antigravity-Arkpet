use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::core::persona::{render_quote_template_with_user, PersonaSpec};

pub struct I18nStore {
    locales: HashMap<String, Value>,
    personas: HashMap<String, Value>,
    recent: HashMap<String, Vec<String>>,
    rng: u64,
}

fn load_lang_json_dir(dir: &Path) -> HashMap<String, Value> {
    let mut map = HashMap::new();
    for lang in ["vi", "en", "zh"] {
        let p = dir.join(format!("{lang}.json"));
        if let Ok(txt) = std::fs::read_to_string(&p) {
            if let Ok(val) = serde_json::from_str::<Value>(&txt) {
                map.insert(lang.to_string(), val);
            }
        }
    }
    map
}

impl I18nStore {
    pub fn load(app_root: &Path) -> Self {
        let i18n_dir = app_root.join("i18n");
        let locales = load_lang_json_dir(&i18n_dir.join("locales"));
        let personas = load_lang_json_dir(&i18n_dir.join("personas"));
        Self {
            locales,
            personas,
            recent: HashMap::new(),
            rng: 0x517C_C1B7_2722_0A95,
        }
    }

    pub fn normalize_lang(lang: &str) -> &'static str {
        let l = lang.to_ascii_lowercase();
        if l.starts_with("zh") {
            "zh"
        } else if l.starts_with("en") {
            "en"
        } else {
            "vi"
        }
    }

    /// Zero-allocation static UI string selector (`vi` | `en` | `zh`).
    pub fn tr(lang: &str, vi: &'static str, en: &'static str, zh: &'static str) -> &'static str {
        match Self::normalize_lang(lang) {
            "en" => en,
            "zh" => zh,
            _ => vi,
        }
    }

    /// Localized label for 1-click Settings presets (`focus_gaming` | `lively_squad` | `eco_laptop`).
    pub fn preset_label(lang: &str, key: &str) -> &'static str {
        match key {
            "focus_gaming" => Self::tr(lang, "Tập trung", "Focus / Game", "专注/游戏"),
            "lively_squad" => Self::tr(lang, "Sôi động", "Lively Squad", "热闹小队"),
            "eco_laptop" => Self::tr(lang, "Tiết kiệm pin", "Eco Laptop", "省电模式"),
            _ => "",
        }
    }

    fn get_path<'a>(&'a self, lang: &str, dot_key: &str) -> Option<&'a Value> {
        let mut cur = self.locales.get(lang)?;
        for part in dot_key.split('.') {
            cur = cur.get(part)?;
        }
        Some(cur)
    }

    fn lookup<'a>(&'a self, lang: &str, dot_key: &str) -> Option<&'a Value> {
        let lc = Self::normalize_lang(lang);
        self.get_path(lc, dot_key)
            .or_else(|| self.get_path("en", dot_key))
            .or_else(|| self.get_path("vi", dot_key))
    }

    #[allow(dead_code)]
    pub fn t(&self, lang: &str, dot_key: &str) -> String {
        match self.lookup(lang, dot_key) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(arr)) => arr
                .first()
                .and_then(|v| v.as_str())
                .unwrap_or(dot_key)
                .to_string(),
            _ => dot_key.to_string(),
        }
    }

    fn pick_from_items(&mut self, bkey: String, items: &[String]) -> String {
        if items.is_empty() {
            return String::new();
        }
        let keep = items.len().saturating_sub(1).clamp(1, 5);
        let recent = self.recent.entry(bkey).or_default();
        let pool: Vec<&String> = items.iter().filter(|s| !recent.contains(s)).collect();
        let list: Vec<&String> = if pool.is_empty() {
            items.iter().collect()
        } else {
            pool
        };
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        let idx = (self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D) as usize) % list.len();
        let pick = list[idx].clone();
        recent.push(pick.clone());
        if recent.len() > keep {
            let drain = recent.len() - keep;
            recent.drain(0..drain);
        }
        pick
    }

    fn extract_items(val: Option<&Value>) -> Option<Vec<String>> {
        match val {
            Some(Value::Array(arr)) if !arr.is_empty() => {
                let items: Vec<String> = arr
                    .iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect();
                if items.is_empty() {
                    None
                } else {
                    Some(items)
                }
            }
            Some(Value::String(s)) if !s.is_empty() => Some(vec![s.clone()]),
            _ => None,
        }
    }

    fn lookup_persona_items(&self, lang: &str, arch_key: &str, event_key: &str) -> Option<Vec<String>> {
        self.personas
            .get(lang)
            .and_then(|root| root.get(arch_key))
            .and_then(|arch| arch.get(event_key))
            .and_then(|v| Self::extract_items(Some(v)))
    }

    #[allow(dead_code)]
    pub fn pick_quote(&mut self, lang: &str, dot_key: &str, name: Option<&str>) -> String {
        let lc = Self::normalize_lang(lang);
        let chosen = match self.lookup(lc, dot_key) {
            Some(Value::Array(arr)) if !arr.is_empty() => {
                let items: Vec<String> = arr
                    .iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect();
                self.pick_from_items(format!("{lc}:{dot_key}"), &items)
            }
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        };
        if let Some(n) = name {
            chosen.replace("{name}", n)
        } else {
            chosen
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn pick_persona_quote(
        &mut self,
        lang: &str,
        spec: &PersonaSpec,
        event_key: &str,
        name: &str,
        combo: u32,
        target: Option<&str>,
        hero_quotes: Option<&[String]>,
        user_title: &str,
    ) -> String {
        let lc = Self::normalize_lang(lang);
        let arch_key = spec.archetype.as_str();

        let (bkey, items) = if let Some(hq) = hero_quotes.filter(|q| !q.is_empty()) {
            (format!("hero:{lc}:{}:{event_key}", spec.base_key), hq.to_vec())
        } else if let Some(list) = self
            .lookup_persona_items(lc, arch_key, event_key)
            .or_else(|| self.lookup_persona_items("en", arch_key, event_key))
            .or_else(|| self.lookup_persona_items("vi", arch_key, event_key))
        {
            (format!("persona:{lc}:{arch_key}:{event_key}"), list)
        } else if let Some(list) =
            Self::extract_items(self.lookup(lc, &format!("bubble.{event_key}")))
        {
            (format!("locale:{lc}:bubble.{event_key}"), list)
        } else {
            return String::new();
        };

        let tmpl = self.pick_from_items(bkey, &items);
        if tmpl.is_empty() {
            return String::new();
        }
        render_quote_template_with_user(
            &tmpl,
            name,
            spec.register,
            lc,
            combo,
            target,
            Some(user_title),
        )
    }
}

pub fn find_app_root(rig_data: &Path) -> PathBuf {
    if let Some(parent) = rig_data.parent() {
        let cand = parent.join("app");
        if cand.join("i18n").is_dir() {
            return cand;
        }
    }
    PathBuf::from(crate::core::constants::DEFAULT_APP_DIR)
}

/// Shorthand for `I18nStore::tr`.
#[inline]
pub fn tr(lang: &str, vi: &'static str, en: &'static str, zh: &'static str) -> &'static str {
    I18nStore::tr(lang, vi, en, zh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tr_selects_expected_language() {
        assert_eq!(tr("vi", "Xin chào", "Hello", "你好"), "Xin chào");
        assert_eq!(tr("en", "Xin chào", "Hello", "你好"), "Hello");
        assert_eq!(tr("EN-US", "Xin chào", "Hello", "你好"), "Hello");
        assert_eq!(tr("zh", "Xin chào", "Hello", "你好"), "你好");
        assert_eq!(tr("zh-CN", "Xin chào", "Hello", "你好"), "你好");
        assert_eq!(tr("", "Xin chào", "Hello", "你好"), "Xin chào");
    }

    #[test]
    fn pick_persona_quote_follows_fallback_and_anti_repeat() {
        use crate::core::persona::{ParticleKind, PersonaArchetype, VoiceRegister};

        let dir = std::env::temp_dir().join(format!("rust_pet_i18n_persona_{}", std::process::id()));
        let locales_dir = dir.join("i18n").join("locales");
        let personas_dir = dir.join("i18n").join("personas");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&locales_dir).unwrap();
        std::fs::create_dir_all(&personas_dir).unwrap();

        std::fs::write(
            locales_dir.join("vi.json"),
            r#"{"bubble":{"fallback_evt":["{name} nói fallback!"]}}"#,
        )
        .unwrap();
        std::fs::write(
            personas_dir.join("vi.json"),
            r#"{"gentle_warm":{"greet":["{self} chào {user} từ vi!"]}}"#,
        )
        .unwrap();
        std::fs::write(
            personas_dir.join("en.json"),
            r#"{"gentle_warm":{"en_only":["{self} greet {user} from en!"]}}"#,
        )
        .unwrap();

        let mut store = I18nStore::load(&dir);
        let spec = PersonaSpec {
            archetype: PersonaArchetype::GentleWarm,
            register: VoiceRegister::YouthF,
            particle: ParticleKind::Heart,
            base_key: "002_amiya".to_string(),
        };

        // 1. Hero override wins and anti-repeat cycles through items
        let hero = vec![
            "{self} hero 1 ({combo})".to_string(),
            "{self} hero 2 ({target})".to_string(),
        ];
        let q1 = store.pick_persona_quote("vi", &spec, "greet", "Amiya", 2, Some("đầu"), Some(&hero), "Doctor");
        let q2 = store.pick_persona_quote("vi", &spec, "greet", "Amiya", 2, Some("đầu"), Some(&hero), "Doctor");
        assert_ne!(q1, q2);
        assert!(q1.starts_with("Em hero "));

        // 2. Persona lang match
        let q_vi = store.pick_persona_quote("vi", &spec, "greet", "Amiya", 1, None, None, "Doctor");
        assert_eq!(q_vi, "Em chào Doctor từ vi!");

        // 3. Fallback to en persona when vi missing
        let q_en_fb = store.pick_persona_quote("vi", &spec, "en_only", "Amiya", 1, None, None, "Doctor");
        assert_eq!(q_en_fb, "Em greet Doctor from en!");

        // 4. Fallback to locales[lang].bubble.<event_key>
        let q_loc = store.pick_persona_quote("vi", &spec, "fallback_evt", "Amiya", 1, None, None, "Doctor");
        assert_eq!(q_loc, "Amiya nói fallback!");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
