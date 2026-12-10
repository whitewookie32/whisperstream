# Whisperstream voice.5 testing on Windows x64

## Verify the download

Download the unsigned installer or portable ZIP and `SHA256SUMS-windows` from the same GitHub prerelease. Open PowerShell in the download folder. Compare the selected package's SHA-256 with the entry for that filename.

```powershell
Get-Content .\SHA256SUMS-windows
Get-FileHash .\Whisperstream-Setup-0.3.3-voice.5-windows-x64.exe -Algorithm SHA256
Get-FileHash .\whisperstream-0.3.3-voice.5-windows-x64.zip -Algorithm SHA256
```

Use the command for the file you downloaded. Start the installed app or extract the ZIP and launch `whisperstream.exe`.

## Try the voice flow

Use a test project and prompts that contain no sensitive information. Set up the [desktop hooks](README.md), select the same project folder in both apps, and configure Fish Audio playback and the speech-to-text option you want to use.

- **Start fresh.** Start the observer with a blank desktop session filter. Earlier replies stay silent. Submit a short prompt in Codex or Claude Code. Listen for its short summary, followed by **Would you like to respond?**
- **Two sessions.** Submit distinguishable prompts in two sessions in that project. Each completed reply should be read once. The prompt should identify the current source. Press **Skip** to advance to the next queued reply.
- **Record and review.** Confirm the microphone stays off until you click **Record reply**. Record a short response, stop, and edit it before using **Send reply to source session**. Verify that only the named provider session continues with your edited words. Repeat for Codex and Claude Code.
- **Let a reply window expire.** Wait about a minute, then confirm that the provider finishes on its own. Keep your draft and use **Copy reply** to paste it into the named session. A second click on Send must never deliver the same draft twice.
- **Run with the observer closed.** Submit a fresh prompt with the live hooks installed and the observer stopped. Check that the provider finishes normally and no project reply files appear.
- **Check controls.** Mute during a long reply. Playback should stop, and queued replies should stay silent after unmuting. Restart the observer with a session ID and confirm that a different session stays silent.
- **Check interruption and failure.** Interrupt a turn before its final reply. It should stay silent. If Fish Audio is unavailable, look for an error and verify that the microphone stays off. Test **Stop desktop observer** during playback and start it again to confirm that it does not replay old replies.

For a failure, record the app version, whether you used the installer or ZIP, the provider and mode, the steps you took, and what you saw or heard. Use synthetic prompts when sharing details.
