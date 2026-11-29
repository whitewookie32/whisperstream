//! Start Whisperstream when the user signs in: a LaunchAgent on macOS, the per-user Run key on
//! Windows. Both are per user and need no administrator rights.

use anyhow::Result;
use std::path::Path;

#[cfg(target_os = "macos")]
fn agent_path() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|h| h.join("Library/LaunchAgents").join(format!("{}.plist", crate::BUNDLE_ID)))
}

#[cfg(target_os = "macos")]
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The LaunchAgent property list that starts `exe` at login.
#[cfg(target_os = "macos")]
pub fn launch_agent_plist(exe: &Path) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{id}</string>
  <key>ProgramArguments</key><array><string>{exe}</string></array>
  <key>RunAtLoad</key><true/>
  <key>LimitLoadToSessionType</key><string>Aqua</string>
  <key>ProcessType</key><string>Interactive</string>
</dict>
</plist>
"#,
        id = crate::BUNDLE_ID,
        exe = xml_escape(&exe.display().to_string())
    )
}

#[cfg(target_os = "macos")]
pub fn is_enabled() -> bool {
    agent_path().is_some_and(|p| p.exists())
}

/// Turn starting at login on (for `exe`) or off.
#[cfg(target_os = "macos")]
pub fn set(enabled: bool, exe: &Path) -> Result<()> {
    use anyhow::Context;
    let path = agent_path().context("No home folder")?;
    if enabled {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, launch_agent_plist(exe)).with_context(|| format!("Cannot write {}", path.display()))?;
    } else if path.exists() {
        std::fs::remove_file(&path).with_context(|| format!("Cannot remove {}", path.display()))?;
    }
    Ok(())
}

#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(windows)]
pub fn is_enabled() -> bool {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN_KEY)
        .and_then(|k| k.get_value::<String, _>(crate::APP_NAME))
        .is_ok()
}

#[cfg(windows)]
pub fn set(enabled: bool, exe: &Path) -> Result<()> {
    use anyhow::Context;
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN_KEY).context("Cannot open the Run key")?;
    if enabled {
        key.set_value(crate::APP_NAME, &format!("\"{}\"", exe.display())).context("Cannot add the login entry")?;
    } else {
        match key.delete_value(crate::APP_NAME) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).context("Cannot remove the login entry"),
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn is_enabled() -> bool {
    false
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn set(_enabled: bool, _exe: &Path) -> Result<()> {
    anyhow::bail!("Starting at login is supported on macOS and Windows")
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn plist_names_the_program_and_escapes_it() {
        let p = super::launch_agent_plist(std::path::Path::new("/Applications/A&B.app/Contents/MacOS/whisperstream"));
        assert!(p.contains("<string>/Applications/A&amp;B.app/Contents/MacOS/whisperstream</string>"));
        assert!(p.contains("<key>RunAtLoad</key><true/>"));
    }
}
