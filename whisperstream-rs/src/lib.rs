//! Whisperstream (Rust rebuild): dictation into any app, with pluggable
//! speech-to-text (Fish Audio realtime, Fish Audio batch, any
//! OpenAI-compatible `/audio/transcriptions` service) and Fish Audio
//! text-to-speech.

pub mod audio;
pub mod config;
pub mod dictation;
pub mod paste;
pub mod stt;
pub mod tts;
