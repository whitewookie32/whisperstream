//! Fish Audio batch speech-to-text: `POST {base_url}/v1/asr`.

use crate::audio::Pcm;
use crate::config::{FishConfig, SttConfig};
use anyhow::{Context, Result};
use reqwest::multipart::{Form, Part};
use serde::Deserialize;

#[derive(Deserialize)]
struct AsrResponse {
    text: String,
}

pub async fn transcribe(http: &reqwest::Client, fish: &FishConfig, stt: &SttConfig, pcm: &Pcm) -> Result<String> {
    let key = fish.api_key()?;
    let mut form = Form::new()
        .part("audio", Part::bytes(pcm.to_wav()?).file_name("audio.wav").mime_str("audio/wav")?)
        .text("ignore_timestamps", "true");
    if !stt.language.is_empty() {
        form = form.text("language", stt.language.to_lowercase());
    }
    if fish.stt_model.ends_with("-pro") {
        // Dictation is one speaker: no speaker tags or [laughter]-style cues.
        form = form.text("diarize", "false").text("tag_audio_events", "false");
    }
    let resp = http
        .post(format!("{}/v1/asr", fish.base_url.trim_end_matches('/')))
        .bearer_auth(key)
        .header("model", &fish.stt_model)
        .multipart(form)
        .send()
        .await
        .context("Could not reach Fish Audio")?;
    if !resp.status().is_success() {
        return Err(super::http_error("Fish Audio", resp).await);
    }
    let body: AsrResponse = resp.json().await.context("Unexpected Fish Audio transcription response")?;
    Ok(body.text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    #[tokio::test]
    async fn sends_model_header_and_wav() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/asr"))
            .and(header("model", "transcribe-1-pro"))
            .and(header("authorization", "Bearer k123"))
            .respond_with(|req: &Request| {
                let body = String::from_utf8_lossy(&req.body);
                assert!(body.contains("name=\"audio\""));
                assert!(body.contains("RIFF"));
                assert!(body.contains("name=\"language\""));
                assert!(body.contains("name=\"diarize\"\r\n\r\nfalse"));
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"text":" hello world ","duration":1.0,"segments":[]}))
            })
            .mount(&server)
            .await;
        let fish = FishConfig { base_url: server.uri(), api_key_env: String::new(), api_key: Some("k123".into()), ..Default::default() };
        let stt = SttConfig { language: "EN".into(), ..Default::default() };
        let pcm = Pcm { samples: vec![0; 1600], sample_rate: 16_000 };
        let text = transcribe(&reqwest::Client::new(), &fish, &stt, &pcm).await.unwrap();
        assert_eq!(text, "hello world");
    }

    #[tokio::test]
    async fn surfaces_error_message() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(402).set_body_json(serde_json::json!({"status":402,"message":"Insufficient balance"})))
            .mount(&server)
            .await;
        let fish = FishConfig { base_url: server.uri(), api_key_env: String::new(), api_key: Some("k".into()), ..Default::default() };
        let pcm = Pcm { samples: vec![0; 160], sample_rate: 16_000 };
        let err = transcribe(&reqwest::Client::new(), &fish, &SttConfig::default(), &pcm).await.unwrap_err();
        assert!(err.to_string().contains("Insufficient balance"), "{err}");
    }
}
