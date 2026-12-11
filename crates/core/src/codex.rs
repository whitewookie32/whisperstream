use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;

pub fn executable() -> PathBuf {
    let name = if cfg!(windows) { "codex.exe" } else { "codex" };
    let paths = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&paths)
        .chain(
            ["/opt/homebrew/bin", "/usr/local/bin"]
                .into_iter()
                .filter(|_| cfg!(target_os = "macos"))
                .map(PathBuf::from),
        )
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("codex"))
}

pub(crate) fn isolated_command(dir: &Path) -> Command {
    let mut command = Command::new(executable());
    command
        .current_dir(dir)
        .env_remove("OPENAI_API_KEY")
        .env_remove("CODEX_API_KEY")
        .args([
            "--disable",
            "shell_tool",
            "--disable",
            "apps",
            "--disable",
            "hooks",
            "--disable",
            "plugins",
            "--disable",
            "multi_agent_v2",
            "--config",
            "mcp_servers={}",
            "--config",
            "web_search=\"disabled\"",
            "--config",
            "model_provider=\"openai\"",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}
