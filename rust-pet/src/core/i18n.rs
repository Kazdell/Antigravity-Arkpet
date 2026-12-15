use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

pub struct I18nStore {
    locales: HashMap<String, Value>,
    recent: HashMap<String, Vec<String>>,
    rng: u64,
}

impl I18nStore {
    pub fn load(app_root: &Path) -> Self {
        let locales_dir = app_root.join("i18n").join("locales");
        let mut locales = HashMap::new();
        for lang in ["vi", "en", "zh"] {
            let p = locales_dir.join(format!("{lang}.json"));
            if let Ok(txt) = std::fs::read_to_string(&p) {
                if let Ok(val) = serde_json::from_str::<Value>(&txt) {
                    locales.insert(lang.to_string(), val);
                }
            }
        }
        Self {
            locales,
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

    pub fn pick_quote(&mut self, lang: &str, dot_key: &str, name: Option<&str>) -> String {
        let lc = Self::normalize_lang(lang);
        let chosen = match self.lookup(lc, dot_key) {
            Some(Value::Array(arr)) if !arr.is_empty() => {
                let items: Vec<String> = arr
                    .iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect();
                if items.is_empty() {
                    String::new()
                } else {
                    let bkey = format!("{lc}:{dot_key}");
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
}

pub fn find_app_root(rig_data: &Path) -> PathBuf {
    if let Some(parent) = rig_data.parent() {
        let cand = parent.join("app");
        if cand.join("i18n").is_dir() {
            return cand;
        }
    }
    PathBuf::from(r"D:\DesktopPet\app")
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
}
