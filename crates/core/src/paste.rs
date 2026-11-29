//! Deliver text into the focused application: copy to the clipboard, send
//! the platform paste shortcut, then optionally restore the old clipboard.

use anyhow::{Context, Result};
use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use std::time::Duration;

pub fn copy(text: &str) -> Result<()> {
    arboard::Clipboard::new()
        .context("Clipboard unavailable")?
        .set_text(text.to_string())
        .context("Could not copy to the clipboard")
}

pub fn paste(text: &str, restore_clipboard: bool) -> Result<()> {
    let mut cb = arboard::Clipboard::new().context("Clipboard unavailable")?;
    let previous = if restore_clipboard { cb.get_text().ok() } else { None };
    cb.set_text(text.to_string()).context("Could not copy to the clipboard")?;
    std::thread::sleep(Duration::from_millis(40));

    let mut enigo = Enigo::new(&Settings::default())
        .context("Cannot send keystrokes (on macOS, allow Accessibility access for this app)")?;
    let modifier = if cfg!(target_os = "macos") { Key::Meta } else { Key::Control };
    enigo.key(modifier, Direction::Press)?;
    enigo.key(Key::Unicode('v'), Direction::Click)?;
    enigo.key(modifier, Direction::Release)?;

    if let Some(prev) = previous {
        // Give the target app time to read the clipboard first.
        std::thread::sleep(Duration::from_millis(300));
        let _ = cb.set_text(prev);
    }
    Ok(())
}
