//! User configuration, stored as TOML.
//!
//! API keys are never written into the file by the app: each provider names
//! an environment variable (`api_key_env`). A literal `api_key` is accepted
//! for convenience but the environment variable wins when both are set.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SttProvider {
    /// Fish Audio `wss://…/v1/asr/realtime` (live preview while speaking).
    FishRealtime,
    /// Fish Audio `POST /v1/asr` (whole recording after you stop).
    Fish,
    /// Any OpenAI-compatible `POST {base_url}/audio/transcriptions` service.
    Openai,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub stt: SttConfig,
    pub tts: TtsConfig,
    pub fish: FishConfig,
    pub openai: OpenAiConfig,
    pub dictation: DictationConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SttConfig {
    pub provider: SttProvider,
    /// ISO 639-1 hint such as "en". Empty means auto-detect.
    pub language: String,
    /// Names and jargon to recognise (Dictionary Boost).
    pub terms: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TtsConfig {
    /// Only "fish" is implemented.
    pub provider: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FishConfig {
    pub base_url: String,
    pub realtime_url: String,
    pub api_key_env: String,
    pub api_key: Option<String>,
    /// Batch STT model header: `transcribe-1-pro` or `transcribe-1`.
    pub stt_model: String,
    /// Realtime STT model header.
    pub realtime_model: String,
    /// TTS model header, e.g. `s2.1-pro`, `s2.1-pro-free`, `drama-3`.
    pub tts_model: String,
    /// Voice model ID (`reference_id`). Empty uses Fish Audio's default voice.
    pub voice_id: String,
    /// `low`, `normal` or `balanced`.
    pub latency: String,
    pub tts_sample_rate: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenAiConfig {
    /// For example `https://api.openai.com/v1`, `https://api.groq.com/openai/v1`,
    /// `https://api.fish.audio/compat/v1`, or a local server such as
    /// `http://localhost:8000/v1`.
    pub base_url: String,
    /// Empty for servers that need no key.
    pub api_key_env: String,
    pub api_key: Option<String>,
    pub model: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HotkeyMode {
    /// Hold the hotkey to talk; release to transcribe.
    Hold,
    /// Press once to start, again to stop.
    Toggle,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DictationConfig {
    pub hotkey: String,
    pub hotkey_mode: HotkeyMode,
    /// Paste the text into the focused app (otherwise only copy it).
    pub paste: bool,
    /// Put the previous clipboard contents back after pasting.
    pub restore_clipboard: bool,
}

impl Default for SttConfig {
    fn default() -> Self {
        Self { provider: SttProvider::FishRealtime, language: String::new(), terms: vec![] }
    }
}

impl Default for TtsConfig {
    fn default() -> Self {
        Self { provider: "fish".into() }
    }
}

impl Default for FishConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.fish.audio".into(),
            realtime_url: "wss://api.fish.audio/v1/asr/realtime".into(),
            api_key_env: "FISH_API_KEY".into(),
            api_key: None,
            stt_model: "transcribe-1-pro".into(),
            realtime_model: "transcribe-stream-1".into(),
            tts_model: "s2.1-pro".into(),
            voice_id: String::new(),
            latency: "balanced".into(),
            tts_sample_rate: 44_100,
        }
    }
}

impl Default for OpenAiConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.openai.com/v1".into(),
            api_key_env: "OPENAI_API_KEY".into(),
            api_key: None,
            model: "gpt-4o-transcribe".into(),
        }
    }
}

impl Default for DictationConfig {
    fn default() -> Self {
        Self {
            hotkey: "Alt+Space".into(),
            hotkey_mode: HotkeyMode::Hold,
            paste: true,
            restore_clipboard: true,
        }
    }
}

fn resolve_key(env_name: &str, literal: &Option<String>) -> Option<String> {
    if !env_name.is_empty() {
        if let Ok(v) = std::env::var(env_name) {
            let v = v.trim().to_string();
            if !v.is_empty() {
                return Some(v);
            }
        }
    }
    literal.clone().filter(|s| !s.trim().is_empty())
}

impl FishConfig {
    pub fn api_key(&self) -> Result<String> {
        resolve_key(&self.api_key_env, &self.api_key).with_context(|| {
            format!("No Fish Audio API key: set the {} environment variable", self.api_key_env)
        })
    }
}

impl OpenAiConfig {
    /// `None` means send no Authorization header (local servers).
    pub fn api_key(&self) -> Option<String> {
        resolve_key(&self.api_key_env, &self.api_key)
    }
}

impl Config {
    pub fn default_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("whisperstream-rs")
            .join("config.toml")
    }

    /// Load from `path`, or defaults when the file does not exist.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(s) => toml::from_str(&s).with_context(|| format!("Invalid config {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("Cannot read {}", path.display())),
        }
    }

    pub fn to_toml(&self) -> Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_file_keeps_defaults() {
        let c: Config = toml::from_str("[stt]\nprovider = \"openai\"\n[openai]\nbase_url = \"http://x/v1\"\n").unwrap();
        assert_eq!(c.stt.provider, SttProvider::Openai);
        assert_eq!(c.openai.base_url, "http://x/v1");
        assert_eq!(c.openai.model, "gpt-4o-transcribe");
        assert_eq!(c.fish.tts_model, "s2.1-pro");
    }

    #[test]
    fn round_trip() {
        let c = Config::default();
        let back: Config = toml::from_str(&c.to_toml().unwrap()).unwrap();
        assert_eq!(back.stt.provider, SttProvider::FishRealtime);
        assert_eq!(back.dictation.hotkey_mode, HotkeyMode::Hold);
    }

    #[test]
    fn env_key_wins_over_literal() {
        std::env::set_var("WS_TEST_KEY_X", "from-env");
        let k = resolve_key("WS_TEST_KEY_X", &Some("literal".into()));
        assert_eq!(k.as_deref(), Some("from-env"));
        assert_eq!(resolve_key("WS_TEST_KEY_MISSING", &Some("lit".into())).as_deref(), Some("lit"));
        assert_eq!(resolve_key("", &None), None);
    }
}
