Whisperstream 0.2.0 is fully Rust. It has a menu-bar/tray app, a settings window and a native installer, all built with Rune. All Python, web and Tauri code is gone.

## Downloads

| File | For |
|---|---|
| `Whisperstream-0.2.0-macOS.dmg` | macOS 11+, Apple silicon and Intel: open it and run **Whisperstream Setup** |
| `Whisperstream-Setup-0.2.0-macOS.zip` | The same installer without the disk image |
| `Whisperstream-Setup-0.2.0-windows-x64.exe` | Windows 10/11, 64-bit installer |
| `whisperstream-0.2.0-macos-universal.zip` | Command-line program only (macOS) |
| `whisperstream-0.2.0-windows-x64.zip` | Command-line program only (Windows) |

## What's new

- **Settings window** with General, Transcription, OpenAI-style, Voice, Keys and About pages. It supports keyboard navigation, screen readers and Cmd/Ctrl+S to save.
- **Menu-bar / tray app** that starts at login (optional), with pause, settings and quit options. An on-screen indicator shows while recording.
- **Installer** with install, update, repair and uninstall. It has options to start at login, open when done, and remove settings and keys.
- **Keys** are stored in the macOS Keychain or Windows Credential Manager.
- **Shortcut recorder**, with hold-to-talk or press-to-toggle.
- **Single instance:** launching it a second time opens the settings of the copy already running.

## First run

1. **macOS:** right-click **Whisperstream Setup**, choose **Open**, then **Open** again. Then allow the microphone and Accessibility (needed for paste).
2. **Windows:** if SmartScreen appears, choose **More info → Run anyway**.
3. In Settings → Keys, add your Fish Audio key. Then hold Option+Space (Mac) or Ctrl+Alt+Space (Windows) and speak.

## Known limits in this test build

- Not notarised or signed with a paid certificate.
- The Windows build is cross-compiled and has not yet been run on a Windows machine.
- The 0.1.0 command `whisperstream-rs` is now `whisperstream`, and settings moved from the `whisperstream-rs` folder to `whisperstream`. Re-enter them in the new Settings window.
