//! Background Pet Chat bridge supporting Gemini API (BYOK via DPAPI/ENV) and local Ollama.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::core::constants::DEFAULT_USER_TITLE;
use crate::core::persona::{PersonaSpec, VoiceRegister};
use crate::core::settings::normalize_user_title;
use crate::core::{read_json_value, write_json_atomic};
use crate::platform::http_client::{
    dpapi_protect_str, dpapi_unprotect_str, get_json, post_json, validate_allowed_url,
};

const PET_CHAT_FILE: &str = "pet-chat.json";
const MAX_HISTORY_TURNS: usize = 10;
const MAX_PINNED_NOTES: usize = 5;
const CHAT_TIMEOUT_MS: u32 = 30_000;
const CHAT_MAX_RESP_BYTES: usize = 262_144;
const MODELS_MAX_RESP_BYTES: usize = 524_288;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum PetChatProvider {
    #[default]
    GeminiApi,
    Ollama,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PetChatConfig {
    pub provider: PetChatProvider,
    pub gemini_model: String,
    pub gemini_models: Vec<String>,
    pub ollama_url: String,
    pub ollama_model: String,
    pub ollama_models: Vec<String>,
    pub include_notes: bool,
    pub encrypted_api_key: String,
}

impl Default for PetChatConfig {
    fn default() -> Self {
        Self {
            provider: PetChatProvider::GeminiApi,
            gemini_model: String::new(),
            gemini_models: Vec::new(),
            ollama_url: "http://127.0.0.1:11434".to_string(),
            ollama_model: String::new(),
            ollama_models: Vec::new(),
            include_notes: true,
            encrypted_api_key: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PetChatTurn {
    pub from_user: bool,
    pub text: String,
}

#[derive(Debug, Clone)]
pub enum PetChatEvent {
    Done { text: String, model_label: String },
    Error(String),
}

/// Parameters for launching an asynchronous Pet Chat request.
#[derive(Debug, Clone)]
pub struct PetChatRequest {
    pub rt_dir: PathBuf,
    pub pet_name: String,
    pub user_title: String,
    pub persona: Option<PersonaSpec>,
    pub pinned_notes: Vec<String>,
    pub history: Vec<PetChatTurn>,
    pub prompt: String,
}

enum DispatchTarget {
    Gemini {
        url: String,
        api_key: String,
        body: String,
        model_label: String,
    },
    Ollama {
        url: String,
        body: String,
        model_label: String,
    },
}

impl DispatchTarget {
    fn model_label(&self) -> &str {
        match self {
            Self::Gemini { model_label, .. } | Self::Ollama { model_label, .. } => model_label,
        }
    }

    fn execute(self) -> PetChatEvent {
        match self {
            Self::Gemini {
                url,
                api_key,
                body,
                model_label,
            } => {
                let headers = [("x-goog-api-key", api_key.as_str())];
                match post_json(&url, &headers, &body, CHAT_TIMEOUT_MS, CHAT_MAX_RESP_BYTES) {
                    Ok((status, resp_body)) if (200..=299).contains(&status) => {
                        match parse_gemini_response_json(&resp_body) {
                            Ok(text) => PetChatEvent::Done { text, model_label },
                            Err(err) => PetChatEvent::Error(redact_secrets(&err, Some(&api_key))),
                        }
                    }
                    Ok((status, resp_body)) => {
                        let detail = parse_gemini_response_json(&resp_body)
                            .err()
                            .unwrap_or(resp_body);
                        let msg = format!("HTTP {status}: {detail}");
                        PetChatEvent::Error(redact_secrets(&msg, Some(&api_key)))
                    }
                    Err(err) => PetChatEvent::Error(redact_secrets(&err, Some(&api_key))),
                }
            }
            Self::Ollama {
                url,
                body,
                model_label,
            } => match post_json(&url, &[], &body, CHAT_TIMEOUT_MS, CHAT_MAX_RESP_BYTES) {
                Ok((status, resp_body)) if (200..=299).contains(&status) => {
                    match parse_ollama_response_json(&resp_body) {
                        Ok(text) => PetChatEvent::Done { text, model_label },
                        Err(err) => PetChatEvent::Error(redact_secrets(&err, None)),
                    }
                }
                Ok((status, resp_body)) => {
                    let detail = parse_ollama_response_json(&resp_body)
                        .err()
                        .unwrap_or(resp_body);
                    let msg = format!("HTTP {status}: {detail}");
                    PetChatEvent::Error(redact_secrets(&msg, None))
                }
                Err(err) => PetChatEvent::Error(redact_secrets(&err, None)),
            },
        }
    }
}

fn gemini_model_priority(name: &str) -> (u8, String) {
    let rank = if name == "gemini-2.5-flash" {
        0
    } else if name.starts_with("gemini-2.5-") {
        1
    } else if name.starts_with("gemini-2.0-") {
        2
    } else if name.starts_with("gemini-") {
        3
    } else {
        4
    };
    (rank, name.to_string())
}

/// Parse available Gemini models supporting `generateContent` from `v1beta/models`.
pub fn parse_gemini_models_json(body: &str) -> Result<Vec<String>, String> {
    let val: Value =
        serde_json::from_str(body).map_err(|e| format!("JSON danh sách model Gemini không hợp lệ: {e}"))?;
    if let Some(err_msg) = val
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
    {
        return Err(err_msg.to_string());
    }
    let Some(arr) = val.get("models").and_then(|m| m.as_array()) else {
        return Err("Phản hồi Gemini không có danh sách models.".to_string());
    };
    let mut models = Vec::new();
    for item in arr {
        let supports_chat = item
            .get("supportedGenerationMethods")
            .and_then(|m| m.as_array())
            .is_some_and(|methods| methods.iter().any(|x| x.as_str() == Some("generateContent")));
        if !supports_chat {
            continue;
        }
        let Some(raw_name) = item.get("name").and_then(|n| n.as_str()) else {
            continue;
        };
        let short = raw_name.strip_prefix("models/").unwrap_or(raw_name).trim();
        let lower = short.to_ascii_lowercase();
        if short.is_empty()
            || lower.contains("embedding")
            || lower.contains("imagen")
            || lower.contains("veo")
            || lower.contains("aqa")
            || lower.contains("-tts")
        {
            continue;
        }
        if !models.iter().any(|m: &String| m == short) {
            models.push(short.to_string());
        }
    }
    models.sort_by_key(|m| gemini_model_priority(m));
    if models.is_empty() {
        return Err("API Key hợp lệ nhưng không có model nào hỗ trợ generateContent.".to_string());
    }
    Ok(models)
}

/// Parse installed local models from Ollama `/api/tags`.
pub fn parse_ollama_models_json(body: &str) -> Result<Vec<String>, String> {
    let val: Value =
        serde_json::from_str(body).map_err(|e| format!("JSON danh sách model Ollama không hợp lệ: {e}"))?;
    if let Some(err_msg) = val.get("error").and_then(|e| e.as_str()) {
        return Err(err_msg.to_string());
    }
    let Some(arr) = val.get("models").and_then(|m| m.as_array()) else {
        return Err("Phản hồi Ollama /api/tags không có danh sách models.".to_string());
    };
    let mut models = Vec::new();
    for item in arr {
        let Some(name) = item.get("name").and_then(|n| n.as_str()).map(str::trim) else {
            continue;
        };
        if !name.is_empty() && !models.iter().any(|m: &String| m == name) {
            models.push(name.to_string());
        }
    }
    if models.is_empty() {
        return Err("Ollama Local chưa có model nào (hãy chạy `ollama pull ...`).".to_string());
    }
    Ok(models)
}

/// Query the active provider endpoint and persist discovered usable models in `pet-chat.json`.
pub fn refresh_available_models(rt_dir: &Path) -> Result<(PetChatProvider, Vec<String>), String> {
    let mut cfg = load_pet_chat_config(rt_dir);
    match cfg.provider {
        PetChatProvider::GeminiApi => {
            let (api_key, _) = resolve_gemini_api_key(&cfg)
                .ok_or_else(|| "Chưa có Gemini API Key. Dán Key trước khi kiểm tra model.".to_string())?;
            let url = "https://generativelanguage.googleapis.com/v1beta/models?pageSize=100";
            let headers = [("x-goog-api-key", api_key.as_str())];
            let (status, resp_body) = get_json(url, &headers, 15_000, MODELS_MAX_RESP_BYTES)
                .map_err(|e| redact_secrets(&e, Some(&api_key)))?;
            if !(200..=299).contains(&status) {
                let detail = parse_gemini_models_json(&resp_body)
                    .err()
                    .unwrap_or(resp_body);
                return Err(redact_secrets(&format!("HTTP {status}: {detail}"), Some(&api_key)));
            }
            let models = parse_gemini_models_json(&resp_body)
                .map_err(|e| redact_secrets(&e, Some(&api_key)))?;
            if cfg.gemini_model.trim().is_empty() || !models.iter().any(|m| m == &cfg.gemini_model) {
                cfg.gemini_model = models[0].clone();
            }
            cfg.gemini_models = models.clone();
            if !save_pet_chat_config(rt_dir, &cfg) {
                return Err("Không thể lưu danh sách model vào pet-chat.json.".to_string());
            }
            Ok((PetChatProvider::GeminiApi, models))
        }
        PetChatProvider::Ollama => {
            let base = cfg.ollama_url.trim().trim_end_matches('/');
            let base = if base.is_empty() { "http://127.0.0.1:11434" } else { base };
            let url = format!("{base}/api/tags");
            let (status, resp_body) = get_json(&url, &[], 8_000, MODELS_MAX_RESP_BYTES)?;
            if !(200..=299).contains(&status) {
                let detail = parse_ollama_models_json(&resp_body)
                    .err()
                    .unwrap_or(resp_body);
                return Err(format!("HTTP {status}: {detail}"));
            }
            let models = parse_ollama_models_json(&resp_body)?;
            if cfg.ollama_model.trim().is_empty() || !models.iter().any(|m| m == &cfg.ollama_model) {
                cfg.ollama_model = models[0].clone();
            }
            cfg.ollama_models = models.clone();
            if !save_pet_chat_config(rt_dir, &cfg) {
                return Err("Không thể lưu danh sách model Ollama vào pet-chat.json.".to_string());
            }
            Ok((PetChatProvider::Ollama, models))
        }
    }
}

fn build_dispatch_target(
    cfg: &PetChatConfig,
    system_prompt: &str,
    history: &[PetChatTurn],
    prompt: &str,
) -> Result<DispatchTarget, String> {
    match cfg.provider {
        PetChatProvider::GeminiApi => {
            let (api_key, _) = resolve_gemini_api_key(cfg).ok_or_else(|| {
                "Chưa có Gemini API Key. Mở Studio -> Cài đặt -> Pet Chat để dán Key hoặc chuyển Ollama.".to_string()
            })?;
            let raw_model = if !cfg.gemini_model.trim().is_empty() {
                cfg.gemini_model.as_str()
            } else if let Some(first) = cfg.gemini_models.first() {
                first.as_str()
            } else {
                return Err("Chưa kiểm tra Model khả dụng cho API Key này. Mở Studio -> Cài đặt -> Pet Chat -> Kiểm tra Model.".to_string());
            };
            let model = sanitize_gemini_model(raw_model);
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
            );
            let body = build_gemini_request_body(system_prompt, history, prompt);
            Ok(DispatchTarget::Gemini {
                url,
                api_key,
                body,
                model_label: model,
            })
        }
        PetChatProvider::Ollama => {
            let base = cfg.ollama_url.trim().trim_end_matches('/');
            let base = if base.is_empty() { "http://127.0.0.1:11434" } else { base };
            let url = format!("{base}/api/chat");
            validate_allowed_url(&url)?;
            let model = if !cfg.ollama_model.trim().is_empty() {
                cfg.ollama_model.trim().to_string()
            } else if let Some(first) = cfg.ollama_models.first() {
                first.trim().to_string()
            } else {
                return Err("Chưa kiểm tra Model Ollama Local. Mở Studio -> Cài đặt -> Pet Chat -> Kiểm tra Model.".to_string());
            };
            let body = build_ollama_request_body(&model, system_prompt, history, prompt);
            Ok(DispatchTarget::Ollama {
                url,
                body,
                model_label: format!("ollama:{model}"),
            })
        }
    }
}

pub fn spawn_pet_chat(
    req: PetChatRequest,
    tx: mpsc::Sender<PetChatEvent>,
    wake_hwnd_raw: isize,
    wake_msg: u32,
) -> Result<String, String> {
    let PetChatRequest {
        rt_dir,
        pet_name,
        user_title,
        persona,
        pinned_notes,
        history,
        prompt,
    } = req;
    let cfg = load_pet_chat_config(&rt_dir);
    let notes_slice: &[String] = if cfg.include_notes { &pinned_notes } else { &[] };
    let system_prompt = build_system_prompt(
        &pet_name,
        if user_title.trim().is_empty() { DEFAULT_USER_TITLE } else { &user_title },
        persona.as_ref(),
        notes_slice,
    );
    let target = build_dispatch_target(&cfg, &system_prompt, &history, &prompt)?;
    let model_label = target.model_label().to_string();

    std::thread::spawn(move || {
        let event = target.execute();
        let _ = tx.send(event);
        if wake_hwnd_raw != 0 {
            unsafe {
                PostMessageW(wake_hwnd_raw as HWND, wake_msg, 0, 0);
            }
        }
    });

    Ok(model_label)
}


pub mod banter;
mod config;
mod prompt;
#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub use self::banter::*;
pub use self::config::*;
pub use self::prompt::*;
