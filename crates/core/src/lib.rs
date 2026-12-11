//! Whisperstream's engine: dictation into any app, with pluggable speech-to-text (Fish Audio
//! realtime, Fish Audio batch, any OpenAI-compatible `/audio/transcriptions` service) and Fish
//! Audio text-to-speech. Settings, saved keys and start-at-login are always available; audio,
//! speech services and pasting need the `engine` feature.

pub mod autostart;
pub mod config;
pub mod hold;
pub mod keys;

#[cfg(feature = "engine")]
pub mod audio;
#[cfg(feature = "engine")]
pub mod cleanup;
#[cfg(feature = "engine")]
pub mod codex;
#[cfg(feature = "engine")]
pub mod dictation;
#[cfg(feature = "engine")]
pub mod models;
#[cfg(feature = "engine")]
pub mod paste;
#[cfg(feature = "engine")]
pub mod stt;
#[cfg(feature = "engine")]
pub mod tts;

/// The name used for the app, its settings folder and its saved keys.
pub const APP_NAME: &str = "Whisperstream";
/// Reverse-DNS identifier for the macOS bundle and the login item.
pub const BUNDLE_ID: &str = "io.github.whisperstream";
