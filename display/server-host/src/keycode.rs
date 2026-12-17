//! Static physical key translation from [`winit::keyboard::KeyCode`] to USB HID
//! Keyboard/Keypad Usage Page (`0x07`).
//!
//! Uses physical key positions rather than OS-translated characters so the
//! display server's own keymap and modifier/layer state machines remain the
//! single source of key meaning.

use kosmo_types::HidUsage;
use winit::keyboard::KeyCode;

/// USB HID Usage Page for Keyboard/Keypad (`0x07`).
const HID_PAGE_KEYBOARD: u16 = 0x07;

/// Maps a physical [`KeyCode`] to its USB HID usage on page `0x07`, or `None`
/// for unmapped keys (such as media or browser keys).
pub const fn keycode_to_hid_usage(code: KeyCode) -> Option<HidUsage> {
    let id = match code {
        // Letters a-z: 0x04..=0x1D
        KeyCode::KeyA => 0x04,
        KeyCode::KeyB => 0x05,
        KeyCode::KeyC => 0x06,
        KeyCode::KeyD => 0x07,
        KeyCode::KeyE => 0x08,
        KeyCode::KeyF => 0x09,
        KeyCode::KeyG => 0x0A,
        KeyCode::KeyH => 0x0B,
        KeyCode::KeyI => 0x0C,
        KeyCode::KeyJ => 0x0D,
        KeyCode::KeyK => 0x0E,
        KeyCode::KeyL => 0x0F,
        KeyCode::KeyM => 0x10,
        KeyCode::KeyN => 0x11,
        KeyCode::KeyO => 0x12,
        KeyCode::KeyP => 0x13,
        KeyCode::KeyQ => 0x14,
        KeyCode::KeyR => 0x15,
        KeyCode::KeyS => 0x16,
        KeyCode::KeyT => 0x17,
        KeyCode::KeyU => 0x18,
        KeyCode::KeyV => 0x19,
        KeyCode::KeyW => 0x1A,
        KeyCode::KeyX => 0x1B,
        KeyCode::KeyY => 0x1C,
        KeyCode::KeyZ => 0x1D,

        // Top-row digits 1-0: 0x1E..=0x27
        KeyCode::Digit1 => 0x1E,
        KeyCode::Digit2 => 0x1F,
        KeyCode::Digit3 => 0x20,
        KeyCode::Digit4 => 0x21,
        KeyCode::Digit5 => 0x22,
        KeyCode::Digit6 => 0x23,
        KeyCode::Digit7 => 0x24,
        KeyCode::Digit8 => 0x25,
        KeyCode::Digit9 => 0x26,
        KeyCode::Digit0 => 0x27,

        // Control and whitespace keys: 0x28..=0x2C
        KeyCode::Enter => 0x28,
        KeyCode::Escape => 0x29,
        KeyCode::Backspace => 0x2A,
        KeyCode::Tab => 0x2B,
        KeyCode::Space => 0x2C,

        // Main ANSI punctuation: 0x2D..=0x31, 0x33..=0x38
        KeyCode::Minus => 0x2D,
        KeyCode::Equal => 0x2E,
        KeyCode::BracketLeft => 0x2F,
        KeyCode::BracketRight => 0x30,
        KeyCode::Backslash => 0x31,
        KeyCode::Semicolon => 0x33,
        KeyCode::Quote => 0x34,
        KeyCode::Backquote => 0x35,
        KeyCode::Comma => 0x36,
        KeyCode::Period => 0x37,
        KeyCode::Slash => 0x38,
        KeyCode::CapsLock => 0x39,

        // Function keys F1-F12: 0x3A..=0x45 (F12 is the default stop key)
        KeyCode::F1 => 0x3A,
        KeyCode::F2 => 0x3B,
        KeyCode::F3 => 0x3C,
        KeyCode::F4 => 0x3D,
        KeyCode::F5 => 0x3E,
        KeyCode::F6 => 0x3F,
        KeyCode::F7 => 0x40,
        KeyCode::F8 => 0x41,
        KeyCode::F9 => 0x42,
        KeyCode::F10 => 0x43,
        KeyCode::F11 => 0x44,
        KeyCode::F12 => 0x45,

        // System, navigation, and arrow keys: 0x46..=0x52
        KeyCode::PrintScreen => 0x46,
        KeyCode::ScrollLock => 0x47,
        KeyCode::Pause => 0x48,
        KeyCode::Insert => 0x49,
        KeyCode::Home => 0x4A,
        KeyCode::PageUp => 0x4B,
        KeyCode::Delete => 0x4C,
        KeyCode::End => 0x4D,
        KeyCode::PageDown => 0x4E,
        KeyCode::ArrowRight => 0x4F,
        KeyCode::ArrowLeft => 0x50,
        KeyCode::ArrowDown => 0x51,
        KeyCode::ArrowUp => 0x52,

        // Numeric keypad: 0x53..=0x63, 0x67
        KeyCode::NumLock => 0x53,
        KeyCode::NumpadDivide => 0x54,
        KeyCode::NumpadMultiply => 0x55,
        KeyCode::NumpadSubtract => 0x56,
        KeyCode::NumpadAdd => 0x57,
        KeyCode::NumpadEnter => 0x58,
        KeyCode::Numpad1 => 0x59,
        KeyCode::Numpad2 => 0x5A,
        KeyCode::Numpad3 => 0x5B,
        KeyCode::Numpad4 => 0x5C,
        KeyCode::Numpad5 => 0x5D,
        KeyCode::Numpad6 => 0x5E,
        KeyCode::Numpad7 => 0x5F,
        KeyCode::Numpad8 => 0x60,
        KeyCode::Numpad9 => 0x61,
        KeyCode::Numpad0 => 0x62,
        KeyCode::NumpadDecimal => 0x63,
        KeyCode::NumpadEqual => 0x67,

        // PC modifiers: 0xE0..=0xE7
        KeyCode::ControlLeft => 0xE0,
        KeyCode::ShiftLeft => 0xE1,
        KeyCode::AltLeft => 0xE2,
        KeyCode::SuperLeft => 0xE3,
        KeyCode::ControlRight => 0xE4,
        KeyCode::ShiftRight => 0xE5,
        KeyCode::AltRight => 0xE6,
        KeyCode::SuperRight => 0xE7,

        _ => return None,
    };
    Some(HidUsage::new(HID_PAGE_KEYBOARD, id))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use kosmo_server::{DEFAULT_STOP_KEY, host_us_keymap, pc_modifier_info};

    use super::*;

    #[test]
    fn maps_f12_to_default_stop_key_and_f1_to_f11_contiguously() {
        let f_keys = [
            KeyCode::F1,
            KeyCode::F2,
            KeyCode::F3,
            KeyCode::F4,
            KeyCode::F5,
            KeyCode::F6,
            KeyCode::F7,
            KeyCode::F8,
            KeyCode::F9,
            KeyCode::F10,
            KeyCode::F11,
            KeyCode::F12,
        ];
        for (idx, code) in f_keys.into_iter().enumerate() {
            let expected = HidUsage::new(0x07, 0x3A + u16::try_from(idx).unwrap());
            assert_eq!(keycode_to_hid_usage(code), Some(expected));
        }
        assert_eq!(keycode_to_hid_usage(KeyCode::F12), Some(DEFAULT_STOP_KEY));
    }

    #[test]
    fn maps_all_letters_digits_punctuation_arrows_and_modifiers_uniquely() {
        let pairs = [
            // Letters
            (KeyCode::KeyA, 0x04),
            (KeyCode::KeyB, 0x05),
            (KeyCode::KeyC, 0x06),
            (KeyCode::KeyD, 0x07),
            (KeyCode::KeyE, 0x08),
            (KeyCode::KeyF, 0x09),
            (KeyCode::KeyG, 0x0A),
            (KeyCode::KeyH, 0x0B),
            (KeyCode::KeyI, 0x0C),
            (KeyCode::KeyJ, 0x0D),
            (KeyCode::KeyK, 0x0E),
            (KeyCode::KeyL, 0x0F),
            (KeyCode::KeyM, 0x10),
            (KeyCode::KeyN, 0x11),
            (KeyCode::KeyO, 0x12),
            (KeyCode::KeyP, 0x13),
            (KeyCode::KeyQ, 0x14),
            (KeyCode::KeyR, 0x15),
            (KeyCode::KeyS, 0x16),
            (KeyCode::KeyT, 0x17),
            (KeyCode::KeyU, 0x18),
            (KeyCode::KeyV, 0x19),
            (KeyCode::KeyW, 0x1A),
            (KeyCode::KeyX, 0x1B),
            (KeyCode::KeyY, 0x1C),
            (KeyCode::KeyZ, 0x1D),
            // Digits
            (KeyCode::Digit1, 0x1E),
            (KeyCode::Digit2, 0x1F),
            (KeyCode::Digit3, 0x20),
            (KeyCode::Digit4, 0x21),
            (KeyCode::Digit5, 0x22),
            (KeyCode::Digit6, 0x23),
            (KeyCode::Digit7, 0x24),
            (KeyCode::Digit8, 0x25),
            (KeyCode::Digit9, 0x26),
            (KeyCode::Digit0, 0x27),
            // Control & punctuation
            (KeyCode::Enter, 0x28),
            (KeyCode::Escape, 0x29),
            (KeyCode::Backspace, 0x2A),
            (KeyCode::Tab, 0x2B),
            (KeyCode::Space, 0x2C),
            (KeyCode::Minus, 0x2D),
            (KeyCode::Equal, 0x2E),
            (KeyCode::BracketLeft, 0x2F),
            (KeyCode::BracketRight, 0x30),
            (KeyCode::Backslash, 0x31),
            (KeyCode::Semicolon, 0x33),
            (KeyCode::Quote, 0x34),
            (KeyCode::Backquote, 0x35),
            (KeyCode::Comma, 0x36),
            (KeyCode::Period, 0x37),
            (KeyCode::Slash, 0x38),
            // Navigation & arrows
            (KeyCode::PageUp, 0x4B),
            (KeyCode::PageDown, 0x4E),
            (KeyCode::ArrowRight, 0x4F),
            (KeyCode::ArrowLeft, 0x50),
            (KeyCode::ArrowDown, 0x51),
            (KeyCode::ArrowUp, 0x52),
            // Keypad
            (KeyCode::NumpadDivide, 0x54),
            (KeyCode::NumpadMultiply, 0x55),
            (KeyCode::NumpadSubtract, 0x56),
            (KeyCode::NumpadAdd, 0x57),
            (KeyCode::NumpadEnter, 0x58),
            (KeyCode::Numpad1, 0x59),
            (KeyCode::Numpad2, 0x5A),
            (KeyCode::Numpad3, 0x5B),
            (KeyCode::Numpad4, 0x5C),
            (KeyCode::Numpad5, 0x5D),
            (KeyCode::Numpad6, 0x5E),
            (KeyCode::Numpad7, 0x5F),
            (KeyCode::Numpad8, 0x60),
            (KeyCode::Numpad9, 0x61),
            (KeyCode::Numpad0, 0x62),
            (KeyCode::NumpadDecimal, 0x63),
            // Modifiers
            (KeyCode::ControlLeft, 0xE0),
            (KeyCode::ShiftLeft, 0xE1),
            (KeyCode::AltLeft, 0xE2),
            (KeyCode::SuperLeft, 0xE3),
            (KeyCode::ControlRight, 0xE4),
            (KeyCode::ShiftRight, 0xE5),
            (KeyCode::AltRight, 0xE6),
            (KeyCode::SuperRight, 0xE7),
        ];

        let mut seen = BTreeSet::new();
        for (code, id) in pairs {
            let usage = keycode_to_hid_usage(code).unwrap();
            assert_eq!(usage, HidUsage::new(0x07, id));
            assert!(seen.insert(usage), "duplicate HID usage {usage:?}");
        }

        // Every entry in host_us_keymap is reachable via keycode_to_hid_usage.
        let km = host_us_keymap();
        for entry in km.entries() {
            assert!(
                seen.contains(&entry.usage),
                "host_us_keymap usage {:?} missing from keycode table",
                entry.usage
            );
        }

        // Every PC modifier maps to pc_modifier_info.
        for code in [
            KeyCode::ControlLeft,
            KeyCode::ShiftLeft,
            KeyCode::AltLeft,
            KeyCode::SuperLeft,
            KeyCode::ControlRight,
            KeyCode::ShiftRight,
            KeyCode::AltRight,
            KeyCode::SuperRight,
        ] {
            let usage = keycode_to_hid_usage(code).unwrap();
            assert!(pc_modifier_info(usage).is_some());
        }

        // Unmapped media/browser keys return None.
        assert_eq!(keycode_to_hid_usage(KeyCode::MediaPlayPause), None);
        assert_eq!(keycode_to_hid_usage(KeyCode::BrowserBack), None);
    }
}
