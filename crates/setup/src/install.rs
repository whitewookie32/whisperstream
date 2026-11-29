//! Putting Whisperstream in place and taking it away. Everything goes in the user's own folders,
//! so no step needs an administrator: on macOS `Whisperstream.app` in /Applications (or
//! ~/Applications when that isn't writable); on Windows `%LOCALAPPDATA%\Programs\Whisperstream`
//! with a Start menu shortcut and an entry in Settings, Apps.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// The `whisperstream` binary this installer carries.
pub static PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    /// The app bundle (macOS) or folder (Windows).
    pub location: PathBuf,
    pub version: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub autostart: bool,
}

/// Reports progress (0..=1) and what is happening.
pub type Progress<'a> = &'a dyn Fn(f32, &str);

fn check_payload() -> Result<()> {
    if PAYLOAD.is_empty() {
        bail!("This copy of the installer was built without the app inside. Build it with `cargo xtask dist`.");
    }
    Ok(())
}

fn write_exe(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("new");
    std::fs::write(&tmp, bytes).with_context(|| format!("writing {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))
}

/// Removes the settings file's folder and the stored API keys.
fn remove_data() -> Result<()> {
    let path = whisperstream_core::config::Config::default_path();
    if let Some(dir) = path.parent()
        && dir.exists()
    {
        std::fs::remove_dir_all(dir).with_context(|| format!("removing {}", dir.display()))?;
    }
    for service in whisperstream_core::keys::Service::ALL {
        whisperstream_core::keys::clear(service)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::process::Command;

    const BUNDLE: &str = "Whisperstream.app";
    static ICON: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/icon.icns"));

    fn home() -> PathBuf {
        std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
    }

    fn candidates() -> [PathBuf; 2] {
        [PathBuf::from("/Applications").join(BUNDLE), home().join("Applications").join(BUNDLE)]
    }

    pub fn existing() -> Option<Installed> {
        candidates().into_iter().find(|p| p.join("Contents/MacOS/whisperstream").exists()).map(|location| {
            let plist = std::fs::read_to_string(location.join("Contents/Info.plist")).unwrap_or_default();
            Installed { version: plist_value(&plist, "CFBundleShortVersionString"), location }
        })
    }

    fn plist_value(plist: &str, key: &str) -> Option<String> {
        let rest = &plist[plist.find(&format!("<key>{key}</key>"))?..];
        let start = rest.find("<string>")? + "<string>".len();
        let end = rest[start..].find("</string>")?;
        Some(rest[start..start + end].to_string())
    }

    fn writable(dir: &Path) -> bool {
        let probe = dir.join(".whisperstream-write-test");
        let ok = std::fs::write(&probe, b"").is_ok();
        let _ = std::fs::remove_file(&probe);
        ok
    }

    pub fn default_location() -> PathBuf {
        if let Some(found) = existing() {
            return found.location;
        }
        let [system, user] = candidates();
        if writable(Path::new("/Applications")) { system } else { user }
    }

    pub fn exe(location: &Path) -> PathBuf {
        location.join("Contents/MacOS/whisperstream")
    }

    fn info_plist() -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleName</key><string>Whisperstream</string>
	<key>CFBundleDisplayName</key><string>Whisperstream</string>
	<key>CFBundleIdentifier</key><string>{id}</string>
	<key>CFBundleExecutable</key><string>whisperstream</string>
	<key>CFBundleIconFile</key><string>whisperstream</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleShortVersionString</key><string>{v}</string>
	<key>CFBundleVersion</key><string>{v}</string>
	<key>LSMinimumSystemVersion</key><string>11.0</string>
	<key>LSUIElement</key><true/>
	<key>NSHighResolutionCapable</key><true/>
	<key>NSMicrophoneUsageDescription</key><string>Whisperstream records your voice while you hold the dictation shortcut, and sends it to the transcription service you chose.</string>
</dict>
</plist>
"#,
            id = whisperstream_core::BUNDLE_ID,
            v = VERSION
        )
    }

    fn stop_running() {
        let _ = Command::new("/usr/bin/pkill").args(["-x", "whisperstream"]).status();
        std::thread::sleep(std::time::Duration::from_millis(300));
    }

    pub fn install(location: &Path, opts: Options, progress: Progress) -> Result<PathBuf> {
        check_payload()?;
        progress(0.1, "Closing Whisperstream if it's running…");
        stop_running();
        let parent = location.parent().context("install location has no folder")?;
        std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        let staging = parent.join(".Whisperstream.app.installing");
        let _ = std::fs::remove_dir_all(&staging);
        progress(0.25, "Copying the app…");
        std::fs::create_dir_all(staging.join("Contents/MacOS"))?;
        std::fs::create_dir_all(staging.join("Contents/Resources"))?;
        std::fs::write(staging.join("Contents/Info.plist"), info_plist())?;
        std::fs::write(staging.join("Contents/PkgInfo"), b"APPL????")?;
        if !ICON.is_empty() {
            std::fs::write(staging.join("Contents/Resources/whisperstream.icns"), ICON)?;
        }
        write_exe(&staging.join("Contents/MacOS/whisperstream"), PAYLOAD)?;
        progress(0.6, "Signing the app for this Mac…");
        // An ad-hoc signature over the whole bundle keeps macOS's permission prompts tied to it.
        let _ = Command::new("/usr/bin/codesign").args(["--force", "--deep", "--sign", "-"]).arg(&staging).output();
        progress(0.75, "Putting it in place…");
        if location.exists() {
            std::fs::remove_dir_all(location).with_context(|| format!("removing the old {}", location.display()))?;
        }
        std::fs::rename(&staging, location).with_context(|| format!("moving the app to {}", location.display()))?;
        let exe = exe(location);
        progress(0.9, if opts.autostart { "Starting at login…" } else { "Finishing…" });
        whisperstream_core::autostart::set(opts.autostart, &exe)?;
        progress(1.0, "Installed.");
        Ok(exe)
    }

    pub fn uninstall(location: &Path, data: bool, progress: Progress) -> Result<()> {
        progress(0.1, "Closing Whisperstream…");
        stop_running();
        progress(0.35, "Removing start at login…");
        whisperstream_core::autostart::set(false, &exe(location))?;
        progress(0.6, "Removing the app…");
        if location.exists() {
            std::fs::remove_dir_all(location).with_context(|| format!("removing {}", location.display()))?;
        }
        if data {
            progress(0.85, "Removing your settings and keys…");
            remove_data()?;
        }
        progress(1.0, "Removed.");
        Ok(())
    }

    pub fn launch(location: &Path) -> Result<()> {
        Command::new("/usr/bin/open").arg(location).spawn().context("opening Whisperstream")?;
        Ok(())
    }

    /// Nothing to clean up after: the installer isn't copied anywhere on macOS.
    pub fn finish_uninstall(_location: &Path) {}
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Whisperstream";
    const NO_WINDOW: u32 = 0x0800_0000;

    fn local_app_data() -> PathBuf {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default()
    }

    fn start_menu_link() -> PathBuf {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join(r"Microsoft\Windows\Start Menu\Programs\Whisperstream.lnk")
    }

    pub fn existing() -> Option<Installed> {
        let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey(UNINSTALL_KEY).ok()?;
        let location: String = key.get_value("InstallLocation").ok()?;
        let location = PathBuf::from(location);
        location.join("whisperstream.exe").exists().then(|| Installed { version: key.get_value("DisplayVersion").ok(), location })
    }

    pub fn default_location() -> PathBuf {
        existing().map(|i| i.location).unwrap_or_else(|| local_app_data().join(r"Programs\Whisperstream"))
    }

    pub fn exe(location: &Path) -> PathBuf {
        location.join("whisperstream.exe")
    }

    fn stop_running() {
        let _ = Command::new("taskkill").args(["/IM", "whisperstream.exe", "/F"]).creation_flags(NO_WINDOW).output();
        std::thread::sleep(std::time::Duration::from_millis(300));
    }

    fn shortcut(target: &Path, link: &Path) -> Result<()> {
        use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile};
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
        use windows::core::{HSTRING, Interface};
        if let Some(dir) = link.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // SAFETY: COM is initialised on this thread before the shell link object is made, and
        // every string passed is a live HSTRING.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            shell.SetPath(&HSTRING::from(target.as_os_str()))?;
            if let Some(dir) = target.parent() {
                shell.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
            }
            shell.SetDescription(&HSTRING::from("Dictate into any app"))?;
            shell.SetIconLocation(&HSTRING::from(target.as_os_str()), 0)?;
            let file: IPersistFile = shell.cast()?;
            file.Save(&HSTRING::from(link.as_os_str()), true)?;
        }
        Ok(())
    }

    fn register(location: &Path) -> Result<()> {
        let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(UNINSTALL_KEY)?;
        let uninstaller = location.join("uninstall.exe");
        let size_kb = (PAYLOAD.len() as u64 + std::fs::metadata(&uninstaller).map(|m| m.len()).unwrap_or(0)) / 1024;
        key.set_value("DisplayName", &"Whisperstream")?;
        key.set_value("DisplayVersion", &VERSION)?;
        key.set_value("Publisher", &"Whisperstream contributors")?;
        key.set_value("DisplayIcon", &exe(location).display().to_string())?;
        key.set_value("InstallLocation", &location.display().to_string())?;
        key.set_value("UninstallString", &format!("\"{}\" --uninstall", uninstaller.display()))?;
        key.set_value("QuietUninstallString", &format!("\"{}\" --uninstall --quiet", uninstaller.display()))?;
        key.set_value("NoModify", &1u32)?;
        key.set_value("NoRepair", &1u32)?;
        key.set_value("EstimatedSize", &(size_kb as u32))?;
        Ok(())
    }

    pub fn install(location: &Path, opts: Options, progress: Progress) -> Result<PathBuf> {
        check_payload()?;
        progress(0.1, "Closing Whisperstream if it's running…");
        stop_running();
        std::fs::create_dir_all(location).with_context(|| format!("creating {}", location.display()))?;
        progress(0.3, "Copying the app…");
        let exe = exe(location);
        write_exe(&exe, PAYLOAD)?;
        progress(0.55, "Adding the uninstaller…");
        let me = std::env::current_exe()?;
        let uninstaller = location.join("uninstall.exe");
        if !same_file(&me, &uninstaller) {
            let bytes = std::fs::read(&me).context("reading the installer")?;
            write_exe(&uninstaller, &bytes)?;
        }
        progress(0.7, "Adding Whisperstream to the Start menu…");
        shortcut(&exe, &start_menu_link())?;
        progress(0.8, "Adding it to Settings, Apps…");
        register(location)?;
        progress(0.9, if opts.autostart { "Starting at login…" } else { "Finishing…" });
        whisperstream_core::autostart::set(opts.autostart, &exe)?;
        progress(1.0, "Installed.");
        Ok(exe)
    }

    fn same_file(a: &Path, b: &Path) -> bool {
        match (a.canonicalize(), b.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    }

    pub fn uninstall(location: &Path, data: bool, progress: Progress) -> Result<()> {
        progress(0.1, "Closing Whisperstream…");
        stop_running();
        progress(0.3, "Removing start at login…");
        whisperstream_core::autostart::set(false, &exe(location))?;
        progress(0.45, "Removing the Start menu shortcut…");
        let _ = std::fs::remove_file(start_menu_link());
        progress(0.6, "Removing it from Settings, Apps…");
        let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(UNINSTALL_KEY);
        progress(0.75, "Removing the app…");
        let _ = std::fs::remove_file(exe(location));
        let me = std::env::current_exe().ok();
        if !me.as_deref().is_some_and(|m| m.starts_with(location)) {
            let _ = std::fs::remove_dir_all(location);
        }
        if data {
            progress(0.9, "Removing your settings and keys…");
            remove_data()?;
        }
        progress(1.0, "Removed.");
        Ok(())
    }

    pub fn launch(location: &Path) -> Result<()> {
        Command::new(exe(location)).spawn().context("starting Whisperstream")?;
        Ok(())
    }

    /// The uninstaller can't delete itself while it runs: a hidden command waits a moment after
    /// it exits, then removes the folder.
    pub fn finish_uninstall(location: &Path) {
        let Ok(me) = std::env::current_exe() else { return };
        if me.starts_with(location) {
            let script = format!("ping 127.0.0.1 -n 3 > nul & rmdir /S /Q \"{}\"", location.display());
            let _ = Command::new("cmd").args(["/C", &script]).current_dir(std::env::temp_dir()).creation_flags(NO_WINDOW).spawn();
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    use super::*;

    pub fn existing() -> Option<Installed> {
        None
    }
    pub fn default_location() -> PathBuf {
        PathBuf::from("/usr/local/bin/whisperstream")
    }
    pub fn install(_: &Path, _: Options, _: Progress) -> Result<PathBuf> {
        bail!("The installer supports macOS and Windows. On Linux, copy the whisperstream binary onto your PATH.")
    }
    pub fn uninstall(_: &Path, _: bool, _: Progress) -> Result<()> {
        bail!("The installer supports macOS and Windows.")
    }
    pub fn launch(_: &Path) -> Result<()> {
        bail!("The installer supports macOS and Windows.")
    }
    pub fn finish_uninstall(_: &Path) {}
}

pub use platform::{default_location, existing, finish_uninstall, install, launch, uninstall};
