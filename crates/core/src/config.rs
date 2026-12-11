//! User configuration, stored as TOML.
//!
//! API keys are never written into the file by the app: they are saved in the system's
//! credential store (see [`crate::keys`]). Each provider also names an environment variable
//! (`api_key_env`), which wins when set; a literal `api_key` in the file is the last resort.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SttProvider {
    #[default]
    /// Fish Audio `wss://…/v1/asr/realtime` (live preview while speaking).
    FishRealtime,
    /// Fish Audio `POST /v1/asr` (whole recording after you stop).
    Fish,
    /// Any OpenAI-compatible `POST {base_url}/audio/transcriptions` service.
    Openai,
    /// Codex App Server with an audio-capable model.
    Codex,
    /// On this computer, with a downloaded model (see [`crate::models`]).
    Local,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub cleanup: CleanupConfig,
    pub stt: SttConfig,
    pub tts: TtsConfig,
    pub fish: FishConfig,
    pub openai: OpenAiConfig,
    pub local: LocalConfig,
    pub dictation: DictationConfig,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CleanupConfig {
    pub provider: CleanupProvider,
    /// Optional Codex model override.
    pub model: String,
    /// Optional formatting instructions for Codex transcript cleanup.
    pub prompt: String,
    pub s1_mini: S1MiniCleanup,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct S1MiniCleanup {
    pub styling: S1Styling,
    pub structure: S1Structure,
    pub context: S1Context,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum S1Styling {
    Casual,
    SemiCasual,
    #[default]
    SemiFormal,
    Formal,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum S1Structure {
    #[default]
    Prose,
    Lists,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum S1Context {
    #[default]
    General,
    Email,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CleanupProvider {
    #[default]
    Off,
    Codex,
    S1Mini,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalConfig {
    /// A model ID from the catalog, or "auto" (empty) to pick one for the language.
    pub model: String,
    /// Where models are kept. Empty uses the app's data folder.
    pub models_dir: String,
    /// Recognition threads. 0 uses the original's defaults (4, or 6 for Cohere).
    pub threads: u32,
}

impl LocalConfig {
    pub fn models_dir(&self) -> PathBuf {
        if self.models_dir.trim().is_empty() {
            dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("whisperstream").join("models")
        } else {
            PathBuf::from(self.models_dir.trim())
        }
    }

    pub fn is_auto(&self) -> bool {
        matches!(self.model.trim(), "" | "auto")
    }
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
    /// Show the recording indicator at the top of the screen.
    pub show_overlay: bool,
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
            hotkey: default_hotkey().into(),
            hotkey_mode: HotkeyMode::Hold,
            paste: true,
            restore_clipboard: true,
            show_overlay: true,
        }
    }
}

/// The default dictation shortcut: Right Shift on its own, as in the original Whisperstream.
pub fn default_hotkey() -> &'static str {
    crate::hold::RIGHT_SHIFT
}

/// The key from the environment variable, else the one saved in the credential store, else the
/// literal from the file.
fn resolve_key(env_name: &str, stored: impl FnOnce() -> Option<String>, literal: &Option<String>) -> Option<String> {
    if !env_name.is_empty() {
        if let Ok(v) = std::env::var(env_name) {
            let v = v.trim().to_string();
            if !v.is_empty() {
                return Some(v);
            }
        }
    }
    stored().or_else(|| literal.clone().filter(|s| !s.trim().is_empty()))
}

impl FishConfig {
    pub fn api_key(&self) -> Result<String> {
        resolve_key(&self.api_key_env, || crate::keys::get(crate::keys::Service::Fish), &self.api_key).with_context(|| {
            format!("No Fish Audio API key. Add one in Settings, API keys (or set {}).", self.api_key_env)
        })
    }
}

impl OpenAiConfig {
    /// `None` means send no Authorization header (local servers).
    pub fn api_key(&self) -> Option<String> {
        resolve_key(&self.api_key_env, || crate::keys::get(crate::keys::Service::OpenAi), &self.api_key)
    }
}

impl Config {
    pub fn default_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("whisperstream")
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

    /// Write the settings to `path`, creating its folder. Writes a temporary file first so a
    /// crash never leaves half a file.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("Cannot create {}", dir.display()))?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, self.to_toml()?).with_context(|| format!("Cannot write {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("Cannot write {}", path.display()))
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
        assert_eq!(back.dictation.hotkey, "rightshift");
        assert!(back.local.is_auto());
    }

    #[test]
    fn local_provider_parses() {
        let c: Config = toml::from_str("[stt]\nprovider = \"local\"\n[local]\nmodel = \"qwen3-asr-0.6b-int8\"\nmodels_dir = \"/m\"\n").unwrap();
        assert_eq!(c.stt.provider, SttProvider::Local);
        assert!(!c.local.is_auto());
        assert_eq!(c.local.models_dir(), PathBuf::from("/m"));
    }

    #[test]
    fn cleanup_controls_and_codex_provider_round_trip() {
        let old: Config =
            toml::from_str("[cleanup]\nprovider = \"codex\"\nmodel = \"example\"").unwrap();
        assert!(old.cleanup.prompt.is_empty());
        assert_eq!(old.cleanup.s1_mini, S1MiniCleanup::default());
        let mut cfg = old;
        cfg.cleanup.prompt = "Use bullets.\nPreserve product IDs.".into();
        cfg.cleanup.s1_mini = S1MiniCleanup {
            styling: S1Styling::Formal,
            structure: S1Structure::Lists,
            context: S1Context::Email,
        };
        cfg.stt.provider = SttProvider::Codex;
        let saved: Config = toml::from_str(&cfg.to_toml().unwrap()).unwrap();
        assert_eq!(saved.stt.provider, SttProvider::Codex);
        assert_eq!(saved.cleanup.model, "example");
        assert_eq!(saved.cleanup.prompt, cfg.cleanup.prompt);
        assert_eq!(saved.cleanup.s1_mini, cfg.cleanup.s1_mini);
    }

    #[test]
    fn env_key_wins_over_literal() {
        std::env::set_var("WS_TEST_KEY_X", "from-env");
        let k = resolve_key("WS_TEST_KEY_X", || Some("stored".into()), &Some("literal".into()));
        assert_eq!(k.as_deref(), Some("from-env"));
        let k = resolve_key("WS_TEST_KEY_MISSING", || Some("stored".into()), &Some("lit".into()));
        assert_eq!(k.as_deref(), Some("stored"));
        assert_eq!(resolve_key("WS_TEST_KEY_MISSING", || None, &Some("lit".into())).as_deref(), Some("lit"));
        assert_eq!(resolve_key("", || None, &None), None);
    }

    #[test]
    fn save_then_load() {
        let dir = std::env::temp_dir().join(format!("ws-cfg-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut c = Config::default();
        c.dictation.hotkey = "ctrl+shift+d".into();
        c.dictation.show_overlay = false;
        c.save(&path).unwrap();
        let back = Config::load(&path).unwrap();
        assert_eq!(back.dictation.hotkey, "ctrl+shift+d");
        assert!(!back.dictation.show_overlay);
        let _ = std::fs::remove_dir_all(dir);
    }
}
