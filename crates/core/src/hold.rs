//! Hold-to-talk: is the dictation shortcut still held down?
//!
//! Global shortcuts report the press only, so while recording the app asks the system for the
//! current key state every few milliseconds. macOS answers for modifier keys without any extra
//! permission, so there the recording ends when a modifier of the chord is released; Windows
//! answers for every key.
//!
//! Right Shift on its own (the original Whisperstream's default) can't be registered as a system
//! shortcut at all, so the app watches it with the same state queries: see [`Chord::solo`].

/// The saved name of the Right Shift shortcut.
pub const RIGHT_SHIFT: &str = "rightshift";

/// A shortcut in Rune's `ctrl+alt+shift+super+key` form, split into its parts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub super_key: bool,
    pub key: String,
    /// Right Shift by itself.
    pub right_shift: bool,
}

impl Chord {
    pub fn parse(s: &str) -> Chord {
        let mut c = Chord::default();
        for part in s.split('+').map(|p| p.trim().to_ascii_lowercase()) {
            match part.as_str() {
                "ctrl" | "control" => c.ctrl = true,
                "alt" | "option" | "opt" => c.alt = true,
                "shift" => c.shift = true,
                "super" | "cmd" | "command" | "meta" | "win" | "logo" => c.super_key = true,
                "rightshift" | "right shift" | "right_shift" | "shift_r" | "rshift" => c.right_shift = true,
                "" => {}
                _ => c.key = part,
            }
        }
        c
    }

    /// A lone key the system can't register as a shortcut; the app watches for it itself.
    pub fn solo(&self) -> bool {
        self.right_shift && !self.ctrl && !self.alt && !self.super_key && !self.shift && self.key.is_empty()
    }

    pub fn has_modifier(&self) -> bool {
        self.ctrl || self.alt || self.shift || self.super_key
    }

    /// Whether this platform can tell when the chord is released.
    pub fn trackable(&self) -> bool {
        if self.solo() {
            return cfg!(any(target_os = "macos", windows));
        }
        if cfg!(windows) {
            self.has_modifier() || vk(&self.key).is_some()
        } else {
            cfg!(target_os = "macos") && self.has_modifier()
        }
    }

    /// True while every part the system can report is held. False when the chord can't be
    /// tracked here (see [`Chord::trackable`]).
    pub fn is_held(&self) -> bool {
        if self.solo() {
            return self.trackable() && platform::right_shift();
        }
        self.trackable() && platform::held(self)
    }

    /// True when the solo key is down with no Ctrl, Alt, Cmd/Win or left Shift, so that
    /// shortcuts such as Cmd+Shift+K don't start a dictation.
    pub fn solo_pressed_alone(&self) -> bool {
        self.solo() && self.trackable() && platform::right_shift() && !platform::other_modifiers()
    }
}

/// The Windows virtual-key code for a key name in Rune's format.
#[cfg_attr(not(windows), allow(dead_code))]
fn vk(key: &str) -> Option<i32> {
    let b = key.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit()) {
        return Some(b[0].to_ascii_uppercase() as i32);
    }
    if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<i32>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x6F + n);
        }
    }
    Some(match key {
        "space" => 0x20,
        "enter" | "return" => 0x0D,
        "tab" => 0x09,
        "escape" | "esc" => 0x1B,
        "backspace" => 0x08,
        "backquote" | "`" => 0xC0,
        "minus" | "-" => 0xBD,
        "equal" | "=" => 0xBB,
        "comma" | "," => 0xBC,
        "period" | "." => 0xBE,
        "slash" | "/" => 0xBF,
        "semicolon" | ";" => 0xBA,
        "quote" | "'" => 0xDE,
        "bracketleft" | "[" => 0xDB,
        "bracketright" | "]" => 0xDD,
        "backslash" | "\\" => 0xDC,
        "insert" => 0x2D,
        "delete" => 0x2E,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "up" | "arrowup" => 0x26,
        "down" | "arrowdown" => 0x28,
        "left" | "arrowleft" => 0x25,
        "right" | "arrowright" => 0x27,
        "printscreen" => 0x2C,
        "pause" => 0x13,
        _ => return None,
    })
}

#[cfg(target_os = "macos")]
mod platform {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceFlagsState(state_id: i32) -> u64;
    }
    const SHIFT: u64 = 0x0002_0000;
    const CONTROL: u64 = 0x0004_0000;
    const ALTERNATE: u64 = 0x0008_0000;
    const COMMAND: u64 = 0x0010_0000;
    /// Device-dependent bits (NX_DEVICELSHIFTKEYMASK, NX_DEVICERSHIFTKEYMASK).
    const LEFT_SHIFT: u64 = 0x0000_0002;
    const RIGHT_SHIFT: u64 = 0x0000_0004;
    /// kVK_RightShift
    const RIGHT_SHIFT_KEYCODE: u16 = 0x3C;
    /// kCGEventSourceStateCombinedSessionState
    const COMBINED: i32 = 0;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceKeyState(state_id: i32, key: u16) -> bool;
    }

    fn flags() -> u64 {
        // SAFETY: a pure query of the current modifier state; no pointers involved.
        unsafe { CGEventSourceFlagsState(COMBINED) }
    }

    pub fn right_shift() -> bool {
        // SAFETY: as above, a pure query for one key code.
        flags() & RIGHT_SHIFT != 0 || unsafe { CGEventSourceKeyState(COMBINED, RIGHT_SHIFT_KEYCODE) }
    }

    pub fn other_modifiers() -> bool {
        flags() & (CONTROL | ALTERNATE | COMMAND | LEFT_SHIFT) != 0
    }

    pub fn held(c: &super::Chord) -> bool {
        // SAFETY: a pure query of the current modifier state; no pointers involved.
        let flags = unsafe { CGEventSourceFlagsState(COMBINED) };
        (!c.shift || flags & SHIFT != 0)
            && (!c.ctrl || flags & CONTROL != 0)
            && (!c.alt || flags & ALTERNATE != 0)
            && (!c.super_key || flags & COMMAND != 0)
    }
}

#[cfg(windows)]
mod platform {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    fn down(vk: i32) -> bool {
        // SAFETY: GetAsyncKeyState takes a key code and reads global state.
        (unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000) != 0
    }

    pub fn held(c: &super::Chord) -> bool {
        (!c.shift || down(0x10))
            && (!c.ctrl || down(0x11))
            && (!c.alt || down(0x12))
            && (!c.super_key || down(0x5B) || down(0x5C))
            && super::vk(&c.key).is_none_or(down)
    }

    pub fn right_shift() -> bool {
        down(0xA1)
    }

    pub fn other_modifiers() -> bool {
        down(0xA0) || down(0x11) || down(0x12) || down(0x5B) || down(0x5C)
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    pub fn held(_: &super::Chord) -> bool {
        false
    }

    pub fn right_shift() -> bool {
        false
    }

    pub fn other_modifiers() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rune_format_and_aliases() {
        let c = Chord::parse("ctrl+alt+space");
        assert!(c.ctrl && c.alt && !c.shift && !c.super_key);
        assert_eq!(c.key, "space");
        let c = Chord::parse("Cmd+Shift+K");
        assert!(c.super_key && c.shift);
        assert_eq!(c.key, "k");
    }

    #[test]
    fn right_shift_is_a_solo_key() {
        for name in ["rightshift", "Right Shift", "shift_r"] {
            let c = Chord::parse(name);
            assert!(c.solo() && c.key.is_empty(), "{name}");
        }
        assert!(!Chord::parse("shift+k").solo());
        assert!(!Chord::parse("alt+space").solo());
        assert_eq!(Chord::parse(RIGHT_SHIFT).trackable(), cfg!(any(target_os = "macos", windows)));
    }

    #[test]
    fn virtual_keys() {
        assert_eq!(vk("a"), Some(0x41));
        assert_eq!(vk("7"), Some(0x37));
        assert_eq!(vk("f1"), Some(0x70));
        assert_eq!(vk("f24"), Some(0x87));
        assert_eq!(vk("space"), Some(0x20));
        assert_eq!(vk("nonsense"), None);
    }

    #[test]
    fn unmodified_chords_are_not_trackable_on_macos() {
        if cfg!(target_os = "macos") {
            assert!(!Chord::parse("f5").trackable());
            assert!(Chord::parse("alt+space").trackable());
        }
    }
}
