//! One dictation: stream captured audio to the configured recogniser until
//! told to stop, then return the text.
//!
//! With `fish-realtime`, audio is streamed live (with draft previews). If the
//! realtime session cannot be opened or fails, the same audio is sent to
//! Fish Audio's batch endpoint so the dictation is not lost.

use crate::audio::Pcm;
use crate::config::{Config, SttProvider};
use crate::stt::{self, fish_realtime};
use anyhow::Result;
use std::future::Future;
use tokio::sync::mpsc::UnboundedReceiver;

pub use fish_realtime::Event;

pub async fn run<S, F>(
    cfg: &Config,
    sample_rate: u32,
    mut audio: UnboundedReceiver<Vec<i16>>,
    stop: S,
    on_event: F,
) -> Result<String>
where
    S: Future<Output = ()>,
    F: Fn(Event) + Send + Sync + Clone + 'static,
{
    let mut all: Vec<i16> = Vec::new();
    let mut session = if cfg.stt.provider == SttProvider::FishRealtime {
        match fish_realtime::Session::connect(&cfg.fish, &cfg.stt, sample_rate, on_event.clone()).await {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("Live transcription unavailable ({e:#}); will transcribe after you stop.");
                None
            }
        }
    } else {
        None
    };

    tokio::pin!(stop);
    loop {
        tokio::select! {
            chunk = audio.recv() => match chunk {
                Some(c) => {
                    if let Some(s) = session.as_mut() {
                        if let Err(e) = s.send_audio(&c) {
                            eprintln!("Live transcription dropped ({e:#}); will transcribe after you stop.");
                            session = None;
                        }
                    }
                    all.extend_from_slice(&c);
                }
                None => break,
            },
            _ = &mut stop => break,
        }
    }
    // Audio captured before the stop signal but not yet read.
    while let Ok(c) = audio.try_recv() {
        if let Some(s) = session.as_mut() {
            let _ = s.send_audio(&c);
        }
        all.extend_from_slice(&c);
    }

    let pcm = Pcm { samples: all, sample_rate };
    if pcm.samples.is_empty() {
        return Ok(String::new());
    }
    if let Some(s) = session {
        match s.finish().await {
            Ok(text) => return Ok(text),
            Err(e) => eprintln!("Live transcription failed ({e:#}); retrying the recording in one request."),
        }
    }
    stt::transcribe(cfg, &pcm).await
}
