//! The menu-bar (macOS) or notification-area (Windows) icon and its menu.

use rune::{TrayIcon, TrayItem};
use std::sync::{Arc, Mutex};

pub type Slot = Arc<Mutex<Option<rune::Tray>>>;

pub const OPEN: &str = "open";
pub const SPEAK: &str = "speak";
pub const PAUSE: &str = "pause";
pub const QUIT: &str = "quit";

pub fn menu(paused: bool, hotkey: &str) -> Vec<TrayItem> {
    let hint = if hotkey.is_empty() { "No dictation shortcut set".to_string() } else { format!("Dictate: {}", pretty_chord(hotkey)) };
    vec![
        TrayItem::action("hint", hint).enabled(false),
        TrayItem::Separator,
        TrayItem::action(OPEN, "Settings…"),
        TrayItem::action(SPEAK, "Speak Clipboard"),
        TrayItem::check(PAUSE, "Pause Dictation", paused),
        TrayItem::Separator,
        TrayItem::action(QUIT, "Quit Whisperstream"),
    ]
}

/// `ctrl+alt+space` as people write it: `Ctrl+Alt+Space`, or `⌥Space` on a Mac.
pub fn pretty_chord(chord: &str) -> String {
    let mac = cfg!(target_os = "macos");
    if whisperstream_core::hold::Chord::parse(chord).solo() {
        return if mac { "Right ⇧".into() } else { "Right Shift".into() };
    }
    let parts: Vec<String> = chord
        .split('+')
        .map(|p| match (p, mac) {
            ("ctrl", true) => "⌃".into(),
            ("alt", true) => "⌥".into(),
            ("shift", true) => "⇧".into(),
            ("super", true) => "⌘".into(),
            ("ctrl", false) => "Ctrl".into(),
            ("alt", false) => "Alt".into(),
            ("shift", false) => "Shift".into(),
            ("super", false) => "Win".into(),
            (key, _) => {
                let mut c = key.chars();
                c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
            }
        })
        .collect();
    if mac { parts.concat() } else { parts.join("+") }
}

pub fn tooltip(paused: bool, hotkey: &str) -> String {
    if paused {
        "Whisperstream (paused)".into()
    } else if hotkey.is_empty() {
        "Whisperstream".into()
    } else {
        format!("Whisperstream: {} to dictate", pretty_chord(hotkey))
    }
}

/// Five rounded bars of a sound wave, drawn at 2× for a 22-point menu bar. At rest it's a
/// template image that macOS tints for light and dark menu bars; while recording the bars turn
/// red.
pub fn icon(recording: bool) -> TrayIcon {
    const SIZE: u32 = 44;
    let heights = [10.0f32, 22.0, 32.0, 22.0, 10.0];
    let bar_w = 4.6f32;
    let gap = 3.4f32;
    let total = heights.len() as f32 * bar_w + (heights.len() - 1) as f32 * gap;
    let left = (SIZE as f32 - total) / 2.0;
    let mid = SIZE as f32 / 2.0;
    let rgb = if recording { [232, 72, 60] } else if cfg!(target_os = "macos") { [0, 0, 0] } else { [240, 240, 240] };
    let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let mut cover = 0.0f32;
            for (i, h) in heights.iter().enumerate() {
                let cx = left + i as f32 * (bar_w + gap) + bar_w / 2.0;
                // Distance to a vertical capsule of half-width r and half-length (h/2 - r).
                let r = bar_w / 2.0;
                let half = (h / 2.0 - r).max(0.0);
                let dy = ((py - mid).abs() - half).max(0.0);
                let d = ((px - cx).powi(2) + dy * dy).sqrt() - r;
                cover = cover.max((0.5 - d).clamp(0.0, 1.0));
            }
            let i = ((y * SIZE + x) * 4) as usize;
            pixels[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], (cover * 255.0).round() as u8]);
        }
    }
    TrayIcon::rgba(SIZE, SIZE, pixels).template(!recording && cfg!(target_os = "macos"))
}

pub fn with(slot: &Slot, f: impl FnOnce(&rune::Tray)) {
    if let Ok(guard) = slot.lock()
        && let Some(tray) = guard.as_ref()
    {
        f(tray);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn chords_read_naturally() {
        if cfg!(target_os = "macos") {
            assert_eq!(super::pretty_chord("alt+space"), "⌥Space");
        } else {
            assert_eq!(super::pretty_chord("ctrl+alt+space"), "Ctrl+Alt+Space");
        }
    }

    #[test]
    fn icon_has_ink() {
        let _ = super::icon(false);
    }
}
