<div align="center">
  <img src="assets/icons/whisperstream.png" width="128" height="128" alt="Whisperstream icon" />
  <h1>Whisperstream (Rust)</h1>
  <p>Dictation into any app with Fish Audio or any OpenAI-compatible speech service.<br/>Written entirely in Rust. The settings window and the installer use <a href="https://github.com/anomalyco/rune">Rune</a>.</p>
</div>

This is a Rust rebuild of [Whisperstream](https://github.com/lanreal-io/whisperstream). Hold a shortcut, speak,
and the text is pasted where your cursor is. Speech is sent to the service you choose with your own key.

## Highlights

- **One small native program:** no Python, no web view and no bundled runtime. It sits in the menu bar (macOS) or the system tray (Windows).
- **Fish Audio:** real-time streaming transcription, file transcription and text-to-speech.
- **Any OpenAI-compatible service:** point it at any `/v1/audio/transcriptions` endpoint, including OpenAI, Groq or a local server.
- **Accessible settings window:** full keyboard navigation and screen-reader labels (VoiceOver, Narrator) through AccessKit, plus live status announcements.
- **Keys stay in the system store:** the macOS Keychain or Windows Credential Manager. They are never written to the settings file.
- **A native installer:** built with Rune too, with install, update, repair and uninstall options.

## Install

Download from the [Releases](../../releases) page.

| Platform | File |
|---|---|
| macOS 11+ (Apple silicon and Intel) | `Whisperstream-<version>-macOS.dmg`: open it and run **Whisperstream Setup** |
| Windows 10/11 (64-bit) | `Whisperstream-Setup-<version>-windows-x64.exe` |
| Command line only | `whisperstream-<version>-macos-universal.zip` / `whisperstream-<version>-windows-x64.zip` |

Test builds are not notarised or code-signed with a paid certificate:

- **macOS:** right-click **Whisperstream Setup**, choose **Open**, then **Open** again. Allow microphone access and, under **Privacy & Security → Accessibility**, allow Whisperstream so it can paste.
- **Windows:** if SmartScreen appears, choose **More info → Run anyway**.

macOS installs to `/Applications` (or `~/Applications`). Windows installs per user to `%LOCALAPPDATA%\Programs\Whisperstream`, adds a Start menu entry, and shows in **Installed apps** for removal. Run the installer again to repair or uninstall.

## Using it

1. Open **Settings** from the menu-bar or tray icon. It also opens automatically on first launch.
2. Under **Keys**, add a Fish Audio key and/or a key for your OpenAI-compatible service.
3. Under **Transcription**, pick the service: Fish real-time (default), Fish file, or OpenAI-style.
4. Hold **Option+Space** (macOS) or **Ctrl+Alt+Space** (Windows) and speak. Release to paste. You can change the shortcut and switch to "Press to toggle" under **General**.

For example, with the term list set to `Acme, PTFE`, "send the PTFE quote to Acme" is spelled correctly.

## Command line

The same program has a command-line mode:

```sh
whisperstream dictate                # dictate once, press Enter to stop
whisperstream transcribe memo.wav    # transcribe a WAV file
whisperstream speak "Hello"          # speak with Fish Audio
whisperstream config path            # show where the settings file is
whisperstream --help
```

Keys can also come from the `FISH_API_KEY` and `OPENAI_API_KEY` environment variables.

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
