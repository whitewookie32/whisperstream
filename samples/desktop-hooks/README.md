# Desktop reply hooks

Use the hooks in a project you trust. Codex uses the sample in `.codex/hooks.json`. For Claude Code, merge the sample's `hooks` entries into `.claude/settings.json`. Preserve unrelated hooks and replace the older Whisperstream entries if you tested a prior version. Review and trust the hook commands in your provider. If the provider cannot find `whisperstream`, use the absolute path to the executable.

1. In Whisperstream, choose the same project folder and click **Start desktop observer for this project**. Leave the desktop session filter blank to follow fresh turns from every hook-enabled session in that folder.
2. Enable **Speak agent replies aloud** and configure Fish Audio. The prompt hook asks the agent for a short spoken summary. After a matching completion, Whisperstream reads the summary or readable prose and asks **Would you like to respond?**
3. Choose **Record reply** or **Skip**. Edit your draft, then choose **Send reply to source session** while it is available. The agent receives your text through that turn's completion hook. If the reply window closes, use **Copy reply** and paste into the named session.

The live hook uses a local connection and holds a matched completion for up to 57 seconds while you listen and review. Skipping, muting, stopping the observer, or closing Whisperstream lets the agent finish. If another hook or the provider prevents continuation, use the copy option. Start a fresh turn to open the next direct reply window. Keep any provider approval prompts in the provider.

The live examples store no reply files in the project. A previous `desktop-hook` command without `--live` still writes to `.whisperstream/desktop-agent-events/` and uses copy and paste. Keep that folder in your local Git exclude or `.gitignore` if you use legacy hooks.

Use current [Codex hooks](https://learn.chatgpt.com/docs/hooks) or [Claude Code hooks](https://code.claude.com/docs/en/hooks). If Claude Code does not support `Interrupt` in your installed version, update it before using that entry. [Windows testing checklist](WINDOWS-TESTING.md)
