First test build of the Rust rebuild of the Whisperstream dictation core. It is a command-line program: no settings window yet.

## Downloads

| File | For |
|---|---|
| `whisperstream-rs-macos-universal.zip` | macOS 11 or later, Apple Silicon and Intel |
| `whisperstream-rs-windows-x64.zip` | Windows 10 and 11, 64-bit |

## Setup

1. Unzip, then open Terminal (Mac) or PowerShell (Windows) in that folder.
2. Set your Fish Audio key:
   - Mac: `export FISH_API_KEY=your-key`
   - Windows: `setx FISH_API_KEY your-key`, then open a new PowerShell window
3. Write the default settings file: `./whisperstream-rs config init`
4. Start dictation: `./whisperstream-rs listen`, then hold **Alt+Space** (Option+Space on a Mac) and speak. The text is pasted where your cursor is.

Other commands: `dictate --seconds 5`, `transcribe file.wav`, `speak "Hello"`, `config path`. Run `./whisperstream-rs --help` for all options.

## First run on a Mac

The build is not notarized by Apple. If macOS blocks it, run once:
`xattr -d com.apple.quarantine ./whisperstream-rs`

Grant Terminal **Microphone** and **Accessibility** access in System Settings → Privacy & Security. Accessibility is needed for pasting into other apps.

## First run on Windows

SmartScreen may warn about an unrecognized app: choose **More info → Run anyway**.

## Not in this build

Settings window, on-device speech models, AI cleanup and per-app profiles, history, Lockdown Mode, and the Claude Code and Codex voice plugins.

Licensed under GPL-3.0, as the original Whisperstream.
