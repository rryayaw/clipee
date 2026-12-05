//! Global hotkey description: parse/format strings like `"Ctrl+Shift+F9"` and map them to
//! Win32 virtual-key codes and `RegisterHotKey` modifier flags.

use std::fmt;

pub const MOD_ALT: u32 = 0x1;
pub const MOD_CONTROL: u32 = 0x2;
pub const MOD_SHIFT: u32 = 0x4;
pub const MOD_WIN: u32 = 0x8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// Win32 virtual-key code of the main key.
    pub vk: u16,
}

#[derive(Debug, PartialEq, Eq)]
pub enum HotkeyError {
    Empty,
    UnknownKey(String),
    NoKey,
    TwoKeys,
    /// Plain typing keys (letters, digits, space…) need at least one modifier, or the
    /// hotkey would swallow normal typing in games and chat.
    NeedsModifier,
}

impl fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HotkeyError::Empty => write!(f, "hotkey is empty"),
            HotkeyError::UnknownKey(k) => write!(f, "unknown key \"{k}\""),
            HotkeyError::NoKey => write!(f, "hotkey has modifiers but no key"),
            HotkeyError::TwoKeys => write!(f, "hotkey can only have one non-modifier key"),
            HotkeyError::NeedsModifier => {
                write!(f, "letters, digits and space need Ctrl, Alt, Shift or Win")
            }
        }
    }
}

const NAMED_KEYS: &[(&str, u16)] = &[
    ("Backspace", 0x08),
    ("Tab", 0x09),
    ("Enter", 0x0D),
    ("Pause", 0x13),
    ("CapsLock", 0x14),
    ("Esc", 0x1B),
    ("Space", 0x20),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("End", 0x23),
    ("Home", 0x24),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("PrintScreen", 0x2C),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("NumpadMultiply", 0x6A),
    ("NumpadAdd", 0x6B),
    ("NumpadSubtract", 0x6D),
    ("NumpadDecimal", 0x6E),
    ("NumpadDivide", 0x6F),
    ("NumLock", 0x90),
    ("ScrollLock", 0x91),
    ("Semicolon", 0xBA),
    ("Equals", 0xBB),
    ("Comma", 0xBC),
    ("Minus", 0xBD),
    ("Period", 0xBE),
    ("Slash", 0xBF),
    ("Backtick", 0xC0),
    ("LeftBracket", 0xDB),
    ("Backslash", 0xDC),
    ("RightBracket", 0xDD),
    ("Quote", 0xDE),
];

/// Name for a virtual-key code, or `None` if Clipee does not support that key.
pub fn key_name(vk: u16) -> Option<String> {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => Some((vk as u8 as char).to_string()),
        0x60..=0x69 => Some(format!("Numpad{}", vk - 0x60)),
        0x70..=0x87 => Some(format!("F{}", vk - 0x70 + 1)),
        _ => NAMED_KEYS
            .iter()
            .find(|(_, v)| *v == vk)
            .map(|(n, _)| n.to_string()),
    }
}

/// Virtual-key code for a key name (case-insensitive).
pub fn key_from_name(name: &str) -> Option<u16> {
    let upper = name.to_ascii_uppercase();
    if upper.len() == 1 {
        let c = upper.as_bytes()[0];
        if c.is_ascii_uppercase() || c.is_ascii_digit() {
            return Some(c as u16);
        }
    }
    if let Some(n) = upper.strip_prefix('F').and_then(|n| n.parse::<u16>().ok())
        && (1..=24).contains(&n)
    {
        return Some(0x70 + n - 1);
    }
    if let Some(n) = upper
        .strip_prefix("NUMPAD")
        .and_then(|n| n.parse::<u16>().ok())
        && n <= 9
    {
        return Some(0x60 + n);
    }
    NAMED_KEYS
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| *v)
}

fn is_typing_key(vk: u16) -> bool {
    matches!(vk, 0x20 | 0x30..=0x39 | 0x41..=0x5A | 0xBA..=0xC0 | 0xDB..=0xDE)
}

impl Hotkey {
    pub const DEFAULT: Hotkey = Hotkey {
        ctrl: false,
        alt: true,
        shift: false,
        win: false,
        vk: 0x79, /* F10 */
    };

    pub fn has_modifier(&self) -> bool {
        self.ctrl || self.alt || self.shift || self.win
    }

    /// Modifier flags for `RegisterHotKey` (without `MOD_NOREPEAT`).
    pub fn modifiers(&self) -> u32 {
        let mut m = 0;
        if self.alt {
            m |= MOD_ALT;
        }
        if self.ctrl {
            m |= MOD_CONTROL;
        }
        if self.shift {
            m |= MOD_SHIFT;
        }
        if self.win {
            m |= MOD_WIN;
        }
        m
    }

    /// Build a hotkey from a key press, rejecting combinations Clipee will not register.
    pub fn from_parts(
        ctrl: bool,
        alt: bool,
        shift: bool,
        win: bool,
        vk: u16,
    ) -> Result<Hotkey, HotkeyError> {
        key_name(vk).ok_or_else(|| HotkeyError::UnknownKey(format!("0x{vk:02X}")))?;
        let hk = Hotkey {
            ctrl,
            alt,
            shift,
            win,
            vk,
        };
        if !hk.has_modifier() && is_typing_key(vk) {
            return Err(HotkeyError::NeedsModifier);
        }
        Ok(hk)
    }

    pub fn parse(s: &str) -> Result<Hotkey, HotkeyError> {
        let parts: Vec<&str> = s
            .split('+')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if parts.is_empty() {
            return Err(HotkeyError::Empty);
        }
        let (mut ctrl, mut alt, mut shift, mut win) = (false, false, false, false);
        let mut key = None;
        for p in parts {
            match p.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => ctrl = true,
                "alt" => alt = true,
                "shift" => shift = true,
                "win" | "windows" | "super" => win = true,
                _ => {
                    let vk = key_from_name(p).ok_or_else(|| HotkeyError::UnknownKey(p.into()))?;
                    if key.replace(vk).is_some() {
                        return Err(HotkeyError::TwoKeys);
                    }
                }
            }
        }
        let vk = key.ok_or(HotkeyError::NoKey)?;
        Hotkey::from_parts(ctrl, alt, shift, win, vk)
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.win {
            parts.push("Win".to_string());
        }
        parts.push(key_name(self.vk).unwrap_or_else(|| format!("0x{:02X}", self.vk)));
        write!(f, "{}", parts.join("+"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_and_round_trips() {
        let hk = Hotkey::parse("Alt+F10").unwrap();
        assert_eq!(hk, Hotkey::DEFAULT);
        assert_eq!(hk.to_string(), "Alt+F10");
        assert_eq!(hk.modifiers(), MOD_ALT);
    }

    #[test]
    fn parse_is_case_and_space_insensitive_and_canonicalises_order() {
        let hk = Hotkey::parse(" shift + ctrl + numpad5 ").unwrap();
        assert!(hk.ctrl && hk.shift && !hk.alt && !hk.win);
        assert_eq!(hk.vk, 0x65);
        assert_eq!(hk.to_string(), "Ctrl+Shift+Numpad5");
        assert_eq!(hk.modifiers(), MOD_CONTROL | MOD_SHIFT);
    }

    #[test]
    fn function_keys_alone_are_allowed() {
        let hk = Hotkey::parse("F9").unwrap();
        assert!(!hk.has_modifier());
        assert_eq!(hk.vk, 0x78);
        assert_eq!(Hotkey::parse("F24").unwrap().vk, 0x87);
    }

    #[test]
    fn rejects_bad_hotkeys() {
        assert_eq!(Hotkey::parse(""), Err(HotkeyError::Empty));
        assert_eq!(Hotkey::parse("Ctrl+Alt"), Err(HotkeyError::NoKey));
        assert_eq!(Hotkey::parse("Ctrl+A+B"), Err(HotkeyError::TwoKeys));
        assert_eq!(Hotkey::parse("K"), Err(HotkeyError::NeedsModifier));
        assert_eq!(Hotkey::parse("Space"), Err(HotkeyError::NeedsModifier));
        assert_eq!(
            Hotkey::parse("F25"),
            Err(HotkeyError::UnknownKey("F25".into()))
        );
        assert_eq!(
            Hotkey::parse("Ctrl+Banana"),
            Err(HotkeyError::UnknownKey("Banana".into()))
        );
    }

    #[test]
    fn from_parts_validates_key_presses() {
        assert!(Hotkey::from_parts(true, false, false, false, 0x4B).is_ok());
        assert_eq!(
            Hotkey::from_parts(false, false, false, false, 0x4B),
            Err(HotkeyError::NeedsModifier)
        );
        // 0x10 is VK_SHIFT itself: not a valid main key.
        assert!(matches!(
            Hotkey::from_parts(true, false, false, false, 0x10),
            Err(HotkeyError::UnknownKey(_))
        ));
    }

    #[test]
    fn every_supported_key_name_round_trips() {
        for vk in 0u16..=0xFF {
            if let Some(name) = key_name(vk) {
                assert_eq!(key_from_name(&name), Some(vk), "{name}");
            }
        }
    }
}
