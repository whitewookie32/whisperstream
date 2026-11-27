//! Any OpenAI-compatible transcription service:
//! `POST {base_url}/audio/transcriptions` (OpenAI, Groq, Fish Audio's
//! compatibility API, local Whisper servers, …).

use crate::audio::Pcm;
use crate::config::{OpenAiConfig, SttConfig};
use anyhow::{Context, Result};
use reqwest::multipart::{Form, Part};
use serde::Deserialize;

#[derive(Deserialize)]
struct TranscriptionResponse {
    text: String,
}

pub async fn transcribe(http: &reqwest::Client, oa: &OpenAiConfig, stt: &SttConfig, pcm: &Pcm) -> Result<String> {
    let mut form = Form::new()
        .part("file", Part::bytes(pcm.to_wav()?).file_name("audio.wav").mime_str("audio/wav")?)
        .text("model", oa.model.clone())
        .text("response_format", "json");
    if !stt.language.is_empty() {
        form = form.text("language", stt.language.to_lowercase());
    }
    if !stt.terms.is_empty() {
        // Whisper-style models use the prompt to bias spelling of names.
        form = form.text("prompt", stt.terms.join(", "));
    }
    let mut req = http.post(format!("{}/audio/transcriptions", oa.base_url.trim_end_matches('/'))).multipart(form);
    if let Some(key) = oa.api_key() {
        req = req.bearer_auth(key);
    }
    let resp = req.send().await.with_context(|| format!("Could not reach {}", oa.base_url))?;
    if !resp.status().is_success() {
        return Err(super::http_error("Transcription service", resp).await);
    }
    let body: TranscriptionResponse = resp.json().await.context("Unexpected transcription response")?;
    // Some servers return one line per segment; dictation wants one line.
    Ok(body.text.split_whitespace().collect::<Vec<_>>().join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    #[tokio::test]
    async fn openai_multipart_shape() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(|req: &Request| {
                let body = String::from_utf8_lossy(&req.body);
                assert!(body.contains("name=\"file\"; filename=\"audio.wav\""));
                assert!(body.contains("whisper-large-v3"));
                assert!(body.contains("Acme, PTFE"));
                assert_eq!(req.headers.get("authorization").unwrap(), "Bearer sk-test");
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"text":"Valve order confirmed."}))
            })
            .mount(&server)
            .await;
        let oa = OpenAiConfig {
            base_url: format!("{}/v1/", server.uri()),
            api_key_env: String::new(),
            api_key: Some("sk-test".into()),
            model: "whisper-large-v3".into(),
        };
        let stt = SttConfig { terms: vec!["Acme".into(), "PTFE".into()], ..Default::default() };
        let pcm = Pcm { samples: vec![0; 160], sample_rate: 16_000 };
        assert_eq!(transcribe(&reqwest::Client::new(), &oa, &stt, &pcm).await.unwrap(), "Valve order confirmed.");
    }

    #[tokio::test]
    async fn no_key_means_no_auth_header() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(|req: &Request| {
                assert!(req.headers.get("authorization").is_none());
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"text":"local"}))
            })
            .mount(&server)
            .await;
        let oa = OpenAiConfig { base_url: server.uri(), api_key_env: String::new(), api_key: None, model: "m".into() };
        let pcm = Pcm { samples: vec![0; 160], sample_rate: 16_000 };
        assert_eq!(transcribe(&reqwest::Client::new(), &oa, &SttConfig::default(), &pcm).await.unwrap(), "local");
    }
}
