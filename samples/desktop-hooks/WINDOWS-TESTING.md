# Whisperstream voice.4 testing on Windows x64

## Verify the download

Download the unsigned installer or portable ZIP and `SHA256SUMS-windows` from the same GitHub prerelease. Open PowerShell in the download folder. Compare the selected package's SHA-256 with the entry for that filename.

```powershell
Get-Content .\SHA256SUMS-windows
Get-FileHash .\Whisperstream-Setup-0.3.3-voice.4-windows-x64.exe -Algorithm SHA256
Get-FileHash .\whisperstream-0.3.3-voice.4-windows-x64.zip -Algorithm SHA256
```

Use the command for the file you downloaded. Start the installed app or extract the ZIP and launch `whisperstream.exe`.

## Try the voice flow

Use a test project and prompts that contain no sensitive information. Set up the [desktop hooks](README.md), select the same project folder in both apps, and configure Fish Audio playback and the speech-to-text option you want to use.

- **Start fresh.** Start the observer with a blank desktop session filter. Earlier replies stay silent. Submit a short prompt in Codex or Claude Code. Listen for its final reply, followed by **Would you like to respond?**
- **Two sessions.** Submit distinguishable prompts in two sessions in that project. Each completed reply should be read once. The prompt should identify the current source. Press **Skip** to advance to the next queued reply.
- **Record and review.** Confirm the microphone stays off until **Record reply** is clicked. Record a short response, stop, and review the transcript. Copy and paste it into the named session. Check that no direct Send action appears for this desktop draft.
- **Check controls.** Mute during a long reply. Playback should stop, and queued replies should stay silent after unmuting. Restart the observer with a session ID and confirm that a different session stays silent.
- **Check interruption and failure.** Interrupt a turn before its final reply. It should stay silent. If Fish Audio is unavailable, look for an error and verify that the microphone stays off. Test **Stop desktop observer** during playback and start it again to confirm that it does not replay old replies.

For a failure, record the app version, whether you used the installer or ZIP, the provider and mode, the steps you took, and what you saw or heard. Use synthetic prompts when sharing details.
