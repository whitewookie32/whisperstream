//! Fish Audio realtime speech-to-text over WebSocket
//! (`wss://api.fish.audio/v1/asr/realtime`, model `transcribe-stream-1`).
//!
//! Dictation uses push-to-talk semantics: `turn_detection.mode = "manual"`,
//! audio is streamed while the user speaks, and `audio_done` commits the
//! open turn and ends the session. Live `draft` messages drive the preview.

use crate::audio::{i16_to_le_bytes, resample};
use crate::config::{FishConfig, SttConfig};
use anyhow::{anyhow, bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

/// Sample rates the service accepts without a refusal.
pub const SUPPORTED_RATES: [u32; 8] = [8000, 12000, 16000, 22050, 24000, 32000, 44100, 48000];

#[derive(Serialize, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum ClientMsg {
    Config {
        audio: AudioFormat,
        turn_detection: TurnDetection,
        results: Results,
        #[serde(skip_serializing_if = "Option::is_none")]
        context: Option<SttContext>,
    },
    Audio {
        data: serde_bytes::ByteBuf,
    },
    AudioDone,
}

#[derive(Serialize, Debug)]
pub(crate) struct AudioFormat {
    format: &'static str,
    sample_rate: u32,
    channels: u8,
}

#[derive(Serialize, Debug)]
pub(crate) struct TurnDetection {
    mode: &'static str,
}

#[derive(Serialize, Debug)]
pub(crate) struct Results {
    drafts: bool,
    diarize: bool,
    tag_audio_events: bool,
}

#[derive(Serialize, Debug)]
pub(crate) struct SttContext {
    terms: Vec<String>,
}

#[derive(Deserialize, Debug, Default)]
#[serde(default)]
pub(crate) struct ServerMsg {
    #[serde(rename = "type")]
    kind: String,
    text: Option<String>,
    user_turn: Option<bool>,
    error_type: Option<String>,
    message: Option<String>,
    recoverable: Option<bool>,
}

/// Live events surfaced to the caller.
#[derive(Debug, Clone)]
pub enum Event {
    /// The current turn so far (replaces the previous draft).
    Draft(String),
    /// Final text of a finished turn.
    Committed(String),
}

pub(crate) fn encode(msg: &ClientMsg) -> Result<Message> {
    Ok(Message::Binary(rmp_serde::to_vec_named(msg)?.into()))
}

pub(crate) fn config_msg(stt: &SttConfig, sample_rate: u32) -> ClientMsg {
    let terms: Vec<String> = stt
        .terms
        .iter()
        .map(|t| t.chars().take(32).collect::<String>())
        .filter(|t| !t.trim().is_empty())
        .take(100)
        .collect();
    ClientMsg::Config {
        audio: AudioFormat { format: "pcm_s16le", sample_rate, channels: 1 },
        turn_detection: TurnDetection { mode: "manual" },
        results: Results { drafts: true, diarize: false, tag_audio_events: false },
        context: (!terms.is_empty()).then_some(SttContext { terms }),
    }
}

/// An open realtime transcription session.
pub struct Session {
    out: mpsc::UnboundedSender<Message>,
    reader: JoinHandle<Result<Vec<String>>>,
    writer: JoinHandle<()>,
    input_rate: u32,
    send_rate: u32,
    pending: Vec<i16>,
}

impl Session {
    /// Connect and start a session for audio captured at `input_rate`.
    /// Unsupported rates are resampled to 48 kHz before sending.
    pub async fn connect<F>(fish: &FishConfig, stt: &SttConfig, input_rate: u32, on_event: F) -> Result<Self>
    where
        F: Fn(Event) + Send + 'static,
    {
        let key = fish.api_key()?;
        let send_rate = if SUPPORTED_RATES.contains(&input_rate) { input_rate } else { 48_000 };

        let mut req = fish.realtime_url.as_str().into_client_request()?;
        let h = req.headers_mut();
        h.insert("Authorization", HeaderValue::from_str(&format!("Bearer {key}"))?);
        h.insert("model", HeaderValue::from_str(&fish.realtime_model)?);

        let (ws, _) = tokio_tungstenite::connect_async_with_config(req, None, true)
            .await
            .map_err(|e| match e {
                tokio_tungstenite::tungstenite::Error::Http(resp) => {
                    let body = resp.body().as_ref().map(|b| String::from_utf8_lossy(b).to_string()).unwrap_or_default();
                    anyhow!("Fish Audio refused the realtime session ({}): {}", resp.status(), body)
                }
                other => anyhow!("Could not connect to Fish Audio realtime: {other}"),
            })?;
        let (mut sink, mut stream) = ws.split();

        sink.send(encode(&config_msg(stt, send_rate))?).await?;

        // Wait for session_started (or a refusal) before streaming.
        tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(frame) = stream.next().await {
                match frame? {
                    Message::Binary(b) => {
                        let m: ServerMsg = rmp_serde::from_slice(&b).context("Unreadable server message")?;
                        match m.kind.as_str() {
                            "session_started" => return Ok(()),
                            "error" => bail!(
                                "Fish Audio realtime error {}: {}",
                                m.error_type.unwrap_or_default(),
                                m.message.unwrap_or_default()
                            ),
                            _ => {}
                        }
                    }
                    Message::Close(c) => bail!("Fish Audio closed the session: {c:?}"),
                    _ => {}
                }
            }
            bail!("Fish Audio closed the session before it started")
        })
        .await
        .context("Timed out waiting for Fish Audio to start the session")??;

        let (out, mut out_rx) = mpsc::unbounded_channel::<Message>();
        let writer = tokio::spawn(async move {
            while let Some(m) = out_rx.recv().await {
                if sink.send(m).await.is_err() {
                    break;
                }
            }
            let _ = sink.close().await;
        });

        let reader = tokio::spawn(async move {
            let mut committed = Vec::new();
            let mut fatal: Option<String> = None;
            while let Some(frame) = stream.next().await {
                let frame = match frame {
                    Ok(f) => f,
                    Err(e) => {
                        fatal.get_or_insert(e.to_string());
                        break;
                    }
                };
                let Message::Binary(b) = frame else {
                    if matches!(frame, Message::Close(_)) {
                        break;
                    }
                    continue;
                };
                let Ok(m) = rmp_serde::from_slice::<ServerMsg>(&b) else { continue };
                match m.kind.as_str() {
                    "draft" => on_event(Event::Draft(m.text.unwrap_or_default())),
                    "committed" => {
                        let text = m.text.unwrap_or_default().trim().to_string();
                        if m.user_turn != Some(false) && !text.is_empty() {
                            on_event(Event::Committed(text.clone()));
                            committed.push(text);
                        }
                    }
                    "error" if m.recoverable != Some(true) => {
                        fatal = Some(format!(
                            "{}: {}",
                            m.error_type.unwrap_or_default(),
                            m.message.unwrap_or_default()
                        ));
                    }
                    "session_done" => break,
                    _ => {}
                }
            }
            match fatal {
                Some(e) if committed.is_empty() => Err(anyhow!("Fish Audio realtime error {e}")),
                _ => Ok(committed),
            }
        });

        Ok(Self { out, reader, writer, input_rate, send_rate, pending: Vec::new() })
    }

    /// Queue captured audio. Sent in ~40 ms messages for low latency.
    pub fn send_audio(&mut self, samples: &[i16]) -> Result<()> {
        self.pending.extend_from_slice(samples);
        let min = (self.input_rate / 25) as usize; // 40 ms
        if self.pending.len() >= min {
            self.flush()?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let chunk = std::mem::take(&mut self.pending);
        let chunk = resample(&chunk, self.input_rate, self.send_rate);
        let msg = ClientMsg::Audio { data: serde_bytes::ByteBuf::from(i16_to_le_bytes(&chunk)) };
        self.out.send(encode(&msg)?).map_err(|_| anyhow!("Fish Audio realtime session closed"))
    }

    /// No more audio: commit the open turn and return the full transcript.
    pub async fn finish(mut self) -> Result<String> {
        self.flush()?;
        self.out
            .send(encode(&ClientMsg::AudioDone)?)
            .map_err(|_| anyhow!("Fish Audio realtime session closed"))?;
        let texts = tokio::time::timeout(Duration::from_secs(30), self.reader)
            .await
            .context("Timed out waiting for the final transcript")?
            .context("Transcript reader stopped")??;
        drop(self.out);
        let _ = self.writer.await;
        Ok(texts.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_is_msgpack_map_with_only_documented_fields() {
        let stt = SttConfig { terms: vec!["Acme".into(), "x".repeat(40)], ..Default::default() };
        let bytes = rmp_serde::to_vec_named(&config_msg(&stt, 48_000)).unwrap();
        let v: serde_json::Value = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!(v["type"], "config");
        assert_eq!(v["audio"]["format"], "pcm_s16le");
        assert_eq!(v["audio"]["sample_rate"], 48_000);
        assert_eq!(v["turn_detection"]["mode"], "manual");
        assert_eq!(v["results"]["drafts"], true);
        assert_eq!(v["context"]["terms"][1].as_str().unwrap().len(), 32);
        assert_eq!(v.as_object().unwrap().len(), 5);
    }

    #[test]
    fn audio_data_is_msgpack_bin() {
        let bytes = rmp_serde::to_vec_named(&ClientMsg::Audio { data: serde_bytes::ByteBuf::from(vec![1u8, 2, 3]) }).unwrap();
        // bin8 marker 0xc4 followed by length 3 and the raw bytes
        assert!(bytes.windows(5).any(|w| w == [0xc4, 3, 1, 2, 3]), "{bytes:?}");
        let done = rmp_serde::to_vec_named(&ClientMsg::AudioDone).unwrap();
        let v: serde_json::Value = rmp_serde::from_slice(&done).unwrap();
        assert_eq!(v, serde_json::json!({"type":"audio_done"}));
    }

    #[test]
    fn decodes_server_messages_ignoring_extra_fields() {
        #[derive(Serialize)]
        struct C<'a> {
            r#type: &'a str,
            seq: u32,
            text: &'a str,
            user_turn: bool,
            words: Vec<u8>,
        }
        let b = rmp_serde::to_vec_named(&C { r#type: "committed", seq: 4, text: "hi", user_turn: true, words: vec![] }).unwrap();
        let m: ServerMsg = rmp_serde::from_slice(&b).unwrap();
        assert_eq!(m.kind, "committed");
        assert_eq!(m.text.as_deref(), Some("hi"));
        assert_eq!(m.user_turn, Some(true));
    }
}
