//! Fish Audio text-to-speech: `POST {base_url}/v1/tts`, streamed as raw
//! 16-bit mono PCM so playback can start before synthesis finishes.

use crate::audio::Pcm;
use crate::config::FishConfig;
use anyhow::{Context, Result};
use futures_util::StreamExt;
use serde::Serialize;

#[derive(Serialize)]
struct TtsRequest<'a> {
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reference_id: Option<&'a str>,
    format: &'static str,
    sample_rate: u32,
    latency: &'a str,
    normalize: bool,
}

/// Synthesize `text`. Each decoded chunk is handed to `on_chunk` as it
/// arrives; the complete audio is returned at the end.
pub async fn synthesize<F>(http: &reqwest::Client, fish: &FishConfig, text: &str, mut on_chunk: F) -> Result<Pcm>
where
    F: FnMut(Vec<i16>),
{
    let key = fish.api_key()?;
    let body = TtsRequest {
        text,
        reference_id: Some(fish.voice_id.as_str()).filter(|v| !v.is_empty()),
        format: "pcm",
        sample_rate: fish.tts_sample_rate,
        latency: &fish.latency,
        normalize: true,
    };
    let resp = http
        .post(format!("{}/v1/tts", fish.base_url.trim_end_matches('/')))
        .bearer_auth(key)
        .header("model", &fish.tts_model)
        .json(&body)
        .send()
        .await
        .context("Could not reach Fish Audio")?;
    if !resp.status().is_success() {
        return Err(crate::stt::http_error("Fish Audio", resp).await);
    }

    let mut all = Vec::new();
    let mut carry: Option<u8> = None;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("Fish Audio audio stream was interrupted")?;
        let mut bytes: Vec<u8> = Vec::with_capacity(chunk.len() + 1);
        if let Some(b) = carry.take() {
            bytes.push(b);
        }
        bytes.extend_from_slice(&chunk);
        if bytes.len() % 2 == 1 {
            carry = bytes.pop();
        }
        let samples: Vec<i16> = bytes.as_chunks::<2>().0.iter().map(|p| i16::from_le_bytes(*p)).collect();
        all.extend_from_slice(&samples);
        on_chunk(samples);
    }
    Ok(Pcm { samples: all, sample_rate: fish.tts_sample_rate })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn requests_pcm_and_decodes_stream() {
        let server = MockServer::start().await;
        let pcm: Vec<u8> = [100i16, -200, 300].iter().flat_map(|s| s.to_le_bytes()).collect();
        Mock::given(method("POST"))
            .and(path("/v1/tts"))
            .and(header("model", "s2.1-pro"))
            .and(body_partial_json(serde_json::json!({"text":"Hello","format":"pcm","reference_id":"voice-1","sample_rate":44100})))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(pcm))
            .mount(&server)
            .await;
        let fish = FishConfig {
            base_url: server.uri(),
            api_key_env: String::new(),
            api_key: Some("k".into()),
            voice_id: "voice-1".into(),
            ..Default::default()
        };
        let mut chunks = 0;
        let out = synthesize(&reqwest::Client::new(), &fish, "Hello", |_| chunks += 1).await.unwrap();
        assert_eq!(out.samples, vec![100, -200, 300]);
        assert!(chunks >= 1);
    }

    #[tokio::test]
    async fn omits_empty_voice() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(|req: &wiremock::Request| {
                let v: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
                assert!(v.get("reference_id").is_none());
                ResponseTemplate::new(200).set_body_bytes(vec![0u8, 0])
            })
            .mount(&server)
            .await;
        let fish = FishConfig { base_url: server.uri(), api_key_env: String::new(), api_key: Some("k".into()), ..Default::default() };
        let out = synthesize(&reqwest::Client::new(), &fish, "x", |_| {}).await.unwrap();
        assert_eq!(out.samples, vec![0]);
    }
}
