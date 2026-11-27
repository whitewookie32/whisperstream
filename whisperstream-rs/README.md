# Whisperstream (Rust rebuild)

Rust rebuild of the Whisperstream dictation core. You hold a hotkey and speak,
and the text is pasted into whichever app has focus. Speech services are
pluggable:

| Role | Provider | Setting |
|---|---|---|
| Speech-to-text, live | Fish Audio realtime (`transcribe-stream-1`), with a live preview while you speak | `stt.provider = "fish-realtime"` (default) |
| Speech-to-text, after you stop | Fish Audio (`transcribe-1-pro`) | `stt.provider = "fish"` |
| Speech-to-text, any OpenAI-compatible service | `POST {base_url}/audio/transcriptions`: OpenAI, Groq, local whisper.cpp or faster-whisper servers, and others | `stt.provider = "openai"` |
| Text-to-speech | Fish Audio (`s2.1-pro` by default), streamed for low latency | `[fish] tts_model`, `voice_id` |

If a Fish Audio live session fails, the same recording is sent once to Fish
Audio's batch endpoint, so the dictation is not lost.

## Build

```sh
cd whisperstream-rs
cargo build --release
```

On Linux, install the ALSA and X11 development packages first.

## Configure

```sh
whisperstream-rs config init     # writes the default config
whisperstream-rs config path     # shows where it is
export FISH_API_KEY=...          # keys come from environment variables
```

Example: use Groq Whisper for dictation and Fish Audio for speech.

```toml
[stt]
provider = "openai"
language = "en"
terms = ["Acme Valves", "PTFE"]   # names to spell correctly

[openai]
base_url = "https://api.groq.com/openai/v1"
api_key_env = "GROQ_API_KEY"
model = "whisper-large-v3-turbo"

[fish]
voice_id = ""          # a Fish Audio voice model ID; empty uses the default voice
tts_model = "s2.1-pro"

[dictation]
hotkey = "Alt+Space"   # e.g. "CmdOrCtrl+Shift+D"
hotkey_mode = "hold"   # or "toggle"
paste = true
restore_clipboard = true
```

To use a local server that needs no key, set `api_key_env = ""` and point
`base_url` at it. For example, whisper.cpp:
`whisper-server -m ggml-base.en.bin --port 8765 --inference-path /v1/audio/transcriptions`
with `base_url = "http://127.0.0.1:8765/v1"`.

## Use

```sh
whisperstream-rs listen                      # hotkey dictation into any app
whisperstream-rs dictate --paste             # one dictation; press Enter to stop
whisperstream-rs transcribe meeting.wav      # transcribe a WAV file
whisperstream-rs speak "Build finished."     # speak with Fish Audio
echo "Reply text" | whisperstream-rs speak - # speak text from another program
whisperstream-rs speak "Hi" --out hi.wav     # save the speech instead of playing it
```

Use `--provider fish|fish-realtime|openai` and `--language en` to override
the config for one run.

On macOS, give your terminal (or the app) Microphone and Accessibility
permission. Accessibility is needed to paste into other apps.

## Status compared with upstream Whisperstream

This is phase 1: the dictation pipeline and the cloud speech providers.
These upstream features are not ported yet: the Tauri/React settings UI,
on-device models (Parakeet, Qwen3 ASR, Cohere), AI cleanup and per-app
profiles, history, Lockdown Mode, and Agent Speak plugins.
