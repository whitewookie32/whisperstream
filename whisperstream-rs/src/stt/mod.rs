//! Speech-to-text providers.

pub mod fish;
pub mod fish_realtime;
pub mod openai;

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
    }
}
