//! Speech-to-text providers.

mod codex;
pub mod fish;
pub mod fish_realtime;
#[cfg(feature = "local")]
pub mod local;
pub mod openai;

/// Whether this build can recognise speech on this computer.
pub const LOCAL_AVAILABLE: bool = cfg!(feature = "local");

/// Load the on-device model for these settings in the background (or free it when another
/// service is chosen). Does nothing in builds without on-device recognition.
pub fn preload(cfg: &Config) {
    #[cfg(feature = "local")]
    local::preload(cfg);
    #[cfg(not(feature = "local"))]
    let _ = cfg;
}

/// Free the on-device model's memory.
pub fn unload() {
    #[cfg(feature = "local")]
    local::unload();
}

use crate::audio::Pcm;
use crate::config::{Config, SttProvider};
use anyhow::Result;

/// Read a provider error body into a short message.
pub(crate) async fn http_error(provider: &str, resp: reqwest::Response) -> anyhow::Error {
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    let msg = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| {
            v.get("message")
                .or_else(|| v.pointer("/error/message"))
                .and_then(|m| m.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| body.chars().take(300).collect());
    anyhow::anyhow!("{provider} returned {status}: {msg}")
}

/// Transcribe a finished recording with the batch provider for `cfg`.
/// `fish-realtime` falls back to Fish batch for whole files.
pub async fn transcribe(cfg: &Config, pcm: &Pcm) -> Result<String> {
    let http = reqwest::Client::new();
    match cfg.stt.provider {
        SttProvider::Fish | SttProvider::FishRealtime => fish::transcribe(&http, &cfg.fish, &cfg.stt, pcm).await,
        SttProvider::Openai => openai::transcribe(&http, &cfg.openai, &cfg.stt, pcm).await,
        SttProvider::Codex => codex::transcribe(&cfg.stt, pcm).await,
        #[cfg(feature = "local")]
        SttProvider::Local => local::transcribe(cfg, pcm).await,
        #[cfg(not(feature = "local"))]
        SttProvider::Local => anyhow::bail!("This build of Whisperstream can't transcribe on this computer. Pick another service in Settings, Transcription."),
    }
}
