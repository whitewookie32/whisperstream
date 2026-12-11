<div align="center">
  <img src="assets/icons/whisperstream.png" width="128" height="128" alt="Whisperstream icon" />
  <h1>Whisperstream (Rust)</h1>
  <p>Dictation into any app with local speech models, Fish Audio, or any OpenAI-compatible speech service.<br/>Written entirely in Rust. The settings window and the installer use <a href="https://github.com/anomalyco/rune">Rune</a>.</p>
</div>

This is a Rust rebuild of [Whisperstream](https://github.com/lanreal-io/whisperstream). Hold a shortcut, speak,
and the text is pasted where your cursor is. Process speech locally or use a speech service with your own key.

## Highlights

- **One small native program:** no Python, no web view and no bundled runtime. It sits in the menu bar (macOS) or the system tray (Windows).
- **Fish Audio:** real-time streaming transcription, file transcription and text-to-speech.
- **Local speech recognition:** download Parakeet, Qwen3 ASR, or Cohere Transcribe models from Settings. Model downloads resume after interruption and verify checksums.
- **Any OpenAI-compatible service:** point it at any `/v1/audio/transcriptions` endpoint, including OpenAI, Groq or a local server.
- **Accessible settings window:** full keyboard navigation and screen-reader labels (VoiceOver, Narrator) through AccessKit, plus live status announcements.
- **Keys stay in the system store:** the macOS Keychain or Windows Credential Manager. They are never written to the settings file.
- **A native installer:** built with Rune too, with install, update, repair and uninstall options.

## Install

Download from the [Releases](../../releases) page.

The 0.3.0 test release includes Apple silicon Mac downloads only, named with `macOS-arm64` or `macos-arm64`. Intel Mac and Windows downloads remain on 0.2.0 and do not include local models or the new shortcut behavior.

| Platform | Download |
|---|---|
| macOS 11+ on Apple silicon | `Whisperstream-0.3.0-macOS-arm64.dmg`: open it and run **Whisperstream Setup** |
| Apple silicon command line | `whisperstream-0.3.0-macos-arm64.zip` |
| Intel Mac or Windows 10/11 | [0.2.0 downloads](https://github.com/whitewookie32/whisperstream/releases/tag/whisperstream-v0.2.0) |

Test builds are not notarised or code-signed with a paid certificate:

- **macOS:** right-click **Whisperstream Setup**, choose **Open**, then **Open** again. Allow microphone access and, under **Privacy & Security → Accessibility**, allow Whisperstream so it can paste.
- **Windows:** if SmartScreen appears, choose **More info → Run anyway**.

macOS installs to `/Applications` (or `~/Applications`). Windows installs per user to `%LOCALAPPDATA%\Programs\Whisperstream`, adds a Start menu entry, and shows in **Installed apps** for removal. Run the installer again to repair or uninstall.

## Using it

1. Open **Settings** from the menu-bar or tray icon. It also opens automatically on first launch.
2. Under **Transcription**, select **Local** and download the model marked **Selected**, or choose Fish live, Fish, or OpenAI-style.
3. For an online speech service, add its key under **Keys**. Local recognition requires no speech-service key.
4. Save your settings. Hold **Right Shift** and speak, then release to paste. Existing saved shortcuts are preserved, including the previous default. Select **Right Shift** under **General** to switch. You can change the shortcut and switch to "Press to toggle" under **General**.

In Hold mode, a short Right Shift tap can still start transcription, although text delivery is suppressed for short taps. See [release notes](RELEASE_NOTES.md) for validation and platform limits.

For online speech services, with the term list set to `Acme, PTFE`, "send the PTFE quote to Acme" is spelled correctly.

## Command line

The same program has a command-line mode:

```sh
whisperstream dictate                # dictate once, press Enter to stop
whisperstream transcribe memo.wav    # transcribe a WAV file
whisperstream speak "Hello"          # speak with Fish Audio
whisperstream config path            # show where the settings file is
whisperstream models list            # show local model availability
whisperstream --help
```

Keys can also come from the `FISH_API_KEY` and `OPENAI_API_KEY` environment variables.

### Transcribe with Codex

Choose **Codex** under **Transcription → Service** and save. Install Codex CLI
0.168 or newer and run `codex login` with ChatGPT. Whisperstream sends the
finished recording to Codex and selects a model that advertises audio input
for your account. You can also use `whisperstream --provider codex transcribe memo.wav`.
The audio is sent to OpenAI after you stop recording.

If your Codex account offers no audio-capable model, choose **OpenAI-style**
with `https://api.openai.com/v1` and `gpt-transcribe`, and add an OpenAI API
key under **Keys**. That service uses a separate OpenAI API account.

## Building

Requires Rust 1.99.1 (pinned in `rust-toolchain.toml`).

```sh
cargo run -p whisperstream            # the app
cargo run -p whisperstream-setup      # the installer
cargo test --workspace
cargo xtask icons                     # regenerate icons
cargo xtask dist mac                  # universal app, setup and DMG in dist/
cargo xtask dist windows              # setup .exe and CLI zip (x86_64-pc-windows-gnu; needs MinGW)
```

Keep `--locked` builds. `Cargo.lock` pins the `windows` crate versions that Rune's graphics stack needs.

## Layout

| Crate | Purpose |
|---|---|
| `crates/core` | Audio capture, Fish and OpenAI speech, text-to-speech, paste, hotkeys, settings and keys |
| `crates/app` | The menu-bar/tray app, settings window, on-screen indicator and command line |
| `crates/setup` | The installer and uninstaller |
| `crates/xtask` | Icon generation and release packaging |

## Licence

GPL-3.0, as with the original project. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

### Clean up dictated text

In **Transcription → Transcript cleanup**, choose **Codex** or **S1-mini**.
Cleanup defaults to Off. It runs after recognition for dictation and WAV files.
If the provider fails or takes more than 45 seconds, Whisperstream delivers the
original transcription.

**Codex** uses the Codex CLI and sends the final transcript to OpenAI.
Run `codex login` and select ChatGPT sign-in. Enter your own formatting
instructions in **Codex cleanup prompt**. Clear the field to use the default
cleanup. For a particular Codex model, set `model` in the config file's
`[cleanup]` section.

**S1-mini** processes English on your computer. Choose a writing style,
whether to allow lists, and general or email formatting. With llama.cpp installed,
run this in a terminal while using Whisperstream. The first run downloads
Superwhisper's quantized model.

```sh
llama-server -hf superwhisper/s1-mini-GGUF:Q4_K_M --alias s1-mini --host 127.0.0.1 --port 18471 --jinja --chat-template-kwargs '{"enable_thinking":false}'
```

See the [S1-mini model card and license](https://huggingface.co/superwhisper/s1-mini-GGUF).
