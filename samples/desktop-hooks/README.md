# Desktop reply hooks

Set up hooks in a project you trust. Codex uses the sample in `.codex/hooks.json`. For Claude Code, merge the sample's `hooks` entries into `.claude/settings.json`. Preserve hooks you already use. Review and enable the new hooks in the provider. If the provider cannot find `whisperstream`, use the absolute path to the executable in the hook commands.

Add `.whisperstream/desktop-agent-events/` to the project's local Git exclude file or `.gitignore` before enabling the hooks. The local event files include reply text from the provider. Whisperstream does not open or copy transcript files.

1. In Whisperstream, choose the same project folder and click **Start desktop observer for this project**. Leave the desktop session filter blank to listen for new prompts in every hook-enabled session in that folder.
2. Enable **Speak agent replies aloud**. Submit a new prompt in Codex or Claude Code. Whisperstream reads its matched final reply, asks **Would you like to respond?**, and queues replies from other sessions until you choose **Record reply** or **Skip**.
3. To respond, record a draft and review it in Whisperstream. Use **Copy reply** and paste it into the provider session named in the draft.

Existing event records are skipped when you start the observer. **Stop desktop observer**, mute, or turning off reply speech clears pending playback. Claude Code versions before 2.1.335 do not support the sample's `Interrupt` hook. See [Windows testing](WINDOWS-TESTING.md) for the release checklist.
