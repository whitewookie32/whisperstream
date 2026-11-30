Whisperstream 0.3.0 adds on-device speech recognition and restores Right Shift as the default dictation shortcut. This test release includes macOS Apple silicon downloads only.

## Downloads

| File | Purpose |
|---|---|
| `Whisperstream-0.3.0-macOS-arm64.dmg` | Installer for macOS 11 or later on Apple silicon |
| `Whisperstream-Setup-0.3.0-macOS-arm64.zip` | The same installer in a ZIP archive |
| `whisperstream-0.3.0-macos-arm64.zip` | App binary for command-line use |
| `SHA256SUMS` | SHA-256 checksums for the downloads |

Intel Mac and Windows downloads remain available in [0.2.0](https://github.com/whitewookie32/whisperstream/releases/tag/whisperstream-v0.2.0). Those downloads do not include these changes.

## Changes

- Local speech recognition through sherpa-onnx, with NVIDIA Parakeet v2, NVIDIA Parakeet v3, Qwen3 ASR, and Cohere Transcribe in the model catalog.
- Model selection, download, cancellation, and removal in Settings. Downloads resume after interruption and verify each file's SHA-256 checksum.
- Command-line model management through `whisperstream models`.
- Right Shift as the default dictation shortcut, with custom shortcuts and hold or toggle modes still available.

## Setup

1. Open the disk image and run **Whisperstream Setup**.
2. Allow microphone access and Accessibility access for pasting into other apps.
3. Open **Settings → Transcription**, select **Local**, download the model marked **Selected**, and save. Local recognition requires no speech-service API key.
4. Hold **Right Shift** to speak and release it to finish. Existing saved shortcuts are preserved, including the previous default. Select **Right Shift** under **General** to switch.

Fish Audio and OpenAI-compatible speech services remain available with their own settings and keys.

## Known limits

- This test release is not notarized or signed with an Apple Developer certificate. The macOS packages use ad hoc signatures.
- Live microphone dictation and installation through the graphical installer have not been tested for this release.
- In Hold mode, short Right Shift taps can still start transcription. Text delivery is suppressed for short taps, but recording can start before the tap is classified.
- Speech models download separately and are not bundled with the installer.
- Put command-line subcommands before options, for example `whisperstream transcribe memo.wav --provider local`. Starting with `--provider` launches the app instead of the command.
- Intel Mac and Windows 0.3.0 packages are not included. Local speech recognition on Windows requires an MSVC build; the MinGW build excludes it.

## Validation

- `cargo test --workspace --locked`: 29 tests passed.
- Built with the available Homebrew Rust 1.95.0 toolchain. The repository pin specifies 1.99.1; that toolchain was not available here.
- Release binary version, command help, and model listing checked.
- Installer payload, package contents, ad hoc signatures, and download checksums checked.
