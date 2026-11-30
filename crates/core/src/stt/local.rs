//! Speech recognition on this computer with sherpa-onnx, using a model from [`crate::models`].
//!
//! Loading a model takes a few seconds, so the last one loaded stays in memory and
//! [`preload`] can warm it before the first dictation.

use crate::audio::Pcm;
use crate::config::Config;
use crate::models::{self, Family, Model};
use anyhow::{bail, Context, Result};
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

struct Loaded {
    key: String,
    recognizer: Arc<OfflineRecognizer>,
}

static LOADED: Mutex<Option<Loaded>> = Mutex::new(None);

/// The model these settings use, and the folder it should be in.
pub fn selected(cfg: &Config) -> (&'static Model, PathBuf) {
    (models::resolve(&cfg.local.model, &cfg.stt.language), cfg.local.models_dir())
}

fn threads(cfg: &Config, m: &Model) -> i32 {
    match cfg.local.threads {
        0 if m.family == Family::Cohere => 6,
        0 => 4,
        n => n as i32,
    }
}

fn recognizer_config(dir: &Path, m: &Model, language: &str, threads: i32) -> OfflineRecognizerConfig {
    let p = |name: &str| Some(dir.join(name).to_string_lossy().into_owned());
    let mut c = OfflineRecognizerConfig::default();
    c.model_config.num_threads = threads;
    c.model_config.provider = Some("cpu".into());
    c.decoding_method = Some("greedy_search".into());
    match m.family {
        Family::Parakeet => {
            c.model_config.transducer.encoder = p("encoder.int8.onnx");
            c.model_config.transducer.decoder = p("decoder.int8.onnx");
            c.model_config.transducer.joiner = p("joiner.int8.onnx");
            c.model_config.tokens = p("tokens.txt");
            c.model_config.model_type = Some("nemo_transducer".into());
        }
        Family::Qwen3 => {
            c.model_config.qwen3_asr.conv_frontend = p("conv_frontend.onnx");
            c.model_config.qwen3_asr.encoder = p("encoder.int8.onnx");
            c.model_config.qwen3_asr.decoder = p("decoder.int8.onnx");
            c.model_config.qwen3_asr.tokenizer = p("tokenizer");
            c.model_config.qwen3_asr.max_new_tokens = 512;
        }
        Family::Cohere => {
            c.model_config.cohere_transcribe.encoder = p("encoder.int8.onnx");
            c.model_config.cohere_transcribe.decoder = p("decoder.int8.onnx");
            c.model_config.cohere_transcribe.use_punct = true;
            c.model_config.cohere_transcribe.use_itn = true;
            // Cohere needs the language; the original used the chosen dictation language.
            let l = models::normalize(language);
            c.model_config.cohere_transcribe.language = Some(if l.is_empty() { "en".into() } else { l });
            c.model_config.tokens = p("tokens.txt");
        }
    }
    c
}

/// Load (or reuse) the recognizer for these settings. Blocking; seconds on first use.
fn recognizer(cfg: &Config) -> Result<Arc<OfflineRecognizer>> {
    let (m, root) = selected(cfg);
    if !models::is_installed(&root, m) {
        bail!("{} isn't downloaded yet. Download it in Settings, Transcription.", m.name);
    }
    let language = if m.family == Family::Cohere { models::normalize(&cfg.stt.language) } else { String::new() };
    let threads = threads(cfg, m);
    let key = format!("{}|{}|{}|{}", root.display(), m.id, language, threads);
    let mut slot = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(l) = slot.as_ref().filter(|l| l.key == key) {
        return Ok(l.recognizer.clone());
    }
    // Free the old model before loading the next one.
    *slot = None;
    let dir = models::model_dir(&root, m);
    let recognizer = OfflineRecognizer::create(&recognizer_config(&dir, m, &language, threads))
        .with_context(|| format!("{} could not be loaded from {}. Delete it and download it again.", m.name, dir.display()))?;
    let recognizer = Arc::new(recognizer);
    *slot = Some(Loaded { key, recognizer: recognizer.clone() });
    Ok(recognizer)
}

/// Load the model in the background so the first dictation doesn't wait for it.
pub fn preload(cfg: &Config) {
    if cfg.stt.provider != crate::config::SttProvider::Local {
        unload();
        return;
    }
    let cfg = cfg.clone();
    std::thread::spawn(move || {
        if let Err(e) = recognizer(&cfg) {
            eprintln!("whisperstream: local model not loaded: {e:#}");
        }
    });
}

/// Free the model's memory.
pub fn unload() {
    *LOADED.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub fn transcribe_blocking(cfg: &Config, pcm: &Pcm) -> Result<String> {
    let recognizer = recognizer(cfg)?;
    // sherpa-onnx resamples to the model's 16 kHz itself, with a proper filter.
    let samples: Vec<f32> = pcm.samples.iter().map(|&s| s as f32 / 32768.0).collect();
    let stream = recognizer.create_stream();
    stream.accept_waveform(pcm.sample_rate as i32, &samples);
    recognizer.decode(&stream);
    let result = stream.get_result().context("The local model returned no result")?;
    Ok(result.text.split_whitespace().collect::<Vec<_>>().join(" "))
}

pub async fn transcribe(cfg: &Config, pcm: &Pcm) -> Result<String> {
    let (cfg, pcm) = (cfg.clone(), pcm.clone());
    tokio::task::spawn_blocking(move || transcribe_blocking(&cfg, &pcm)).await.context("Local transcription stopped")?
}
