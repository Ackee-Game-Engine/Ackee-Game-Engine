//! Typed text and key labels (Phase 31c, ABI 1.22).
//!
//! The text itself is [`Input::text`](crate::Input::text): what the keyboard and the IME
//! committed this frame, recorded and replayed with the rest of the input. This module holds
//! the two things around it that belong to the player's machine rather than to a frame:
//!
//! - [`TextCapture`]: whether the IME is on. It is off unless a game's text field asks for it,
//!   because an active Japanese or Chinese IME takes the keys a game moves with. The window
//!   applies it at the end of the frame, and with it where the IME's candidate window goes:
//!   under the focused field's caret (Phase 70d).
//!
//! What the IME is composing and has not committed ([`Composition`], Phase 70d) is part of the
//! frame's input, like the text, recorded and replayed.
//! - [`KeyboardLayout`]: what the player's keyboard prints on each key. Key codes name a key by
//!   its place on a US keyboard, so the key a QWERTY player knows as W is `KeyW` everywhere,
//!   and on an AZERTY keyboard it prints Z. A prompt asks the layout, not the code. The window
//!   fills it from the operating system's layout where it can, and from every key the player
//!   presses (which says what it typed); anything it has not learned reads as the US name.

use std::collections::HashMap;

use winit::keyboard::{Key, KeyCode};

/// Whether gameplay wants the IME on: a text field has focus. Off by default.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TextCapture {
    /// What gameplay last asked for.
    pub wanted: bool,
    /// What the window last applied; the runner sets it, and applies `wanted` when they differ.
    pub applied: bool,
    /// Where the focused field's caret is, in UI units (x, y, width, height): the IME puts its
    /// candidate window beside it (Phase 70d). `None` leaves it where the platform puts it.
    pub area: Option<[f32; 4]>,
    /// What the window last applied of `area`.
    pub applied_area: Option<[f32; 4]>,
}

impl TextCapture {
    /// The change the window has to make, if any, marking it made.
    pub fn take_change(&mut self) -> Option<bool> {
        (self.wanted != self.applied).then(|| {
            self.applied = self.wanted;
            self.wanted
        })
    }

    /// Where the candidate window has to move, if it moved, marking it moved: only while the
    /// IME is on.
    pub fn take_area_change(&mut self) -> Option<[f32; 4]> {
        let area = self.area.filter(|_| self.applied)?;
        (Some(area) != self.applied_area).then(|| {
            self.applied_area = Some(area);
            area
        })
    }
}

/// What an IME is composing and has not committed (Phase 70d): the text, and its caret as a
/// byte range of it (winit's), `None` when the IME hides it.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct Composition {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<(usize, usize)>,
}

/// A rectangle in UI units as the window's physical pixels: where `set_ime_cursor_area` wants
/// it, for a window `height` pixels tall and a UI `scale` (the player's UI scale, 1 by
/// default).
pub fn ui_to_window(area: [f32; 4], height: f32, scale: f32) -> [f32; 4] {
    let factor = height / crate::actions::UI_HEIGHT * if scale > 0.0 { scale } else { 1.0 };
    area.map(|v| v * factor)
}

/// What the player's keyboard layout prints on its keys, by key code.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyboardLayout {
    labels: HashMap<KeyCode, String>,
}

impl KeyboardLayout {
    /// Sets what a key prints (the operating system's layout, or a test's).
    pub fn set(&mut self, key: KeyCode, label: impl Into<String>) {
        self.labels.insert(key, label.into());
    }

    /// Learns a key's label from what pressing it produced without modifiers (winit's
    /// `key_without_modifiers`): a character key prints its character, upper-cased as keycaps
    /// are. Named keys (Enter, the arrows) keep their names.
    pub fn learn(&mut self, key: KeyCode, logical: &Key) {
        if let Key::Character(text) = logical {
            let label: String = text.chars().flat_map(char::to_uppercase).collect();
            if !label.is_empty() && !label.chars().any(char::is_control) {
                self.labels.insert(key, label);
            }
        }
    }

    /// What `key` prints on this layout: what the layout said, or the US name.
    pub fn label(&self, key: KeyCode) -> String {
        self.labels
            .get(&key)
            .cloned()
            .unwrap_or_else(|| us_label(key))
    }
}

/// The key code a name means, as input maps and recordings write them (`KeyW`, `F10`,
/// `Backquote`), or `None`.
pub fn key_code_by_name(name: &str) -> Option<KeyCode> {
    ron::from_str(name.trim()).ok()
}

/// What a key prints on a US keyboard: the letter or digit, or a short name.
pub fn us_label(key: KeyCode) -> String {
    use KeyCode::*;
    let name = format!("{key:?}");
    if let Some(letter) = name.strip_prefix("Key")
        && letter.len() == 1
    {
        return letter.to_owned();
    }
    if let Some(digit) = name.strip_prefix("Digit") {
        return digit.to_owned();
    }
    let short = match key {
        Escape => "Esc",
        Enter => "Enter",
        Space => "Space",
        Tab => "Tab",
        Backspace => "Backspace",
        ArrowLeft => "Left",
        ArrowRight => "Right",
        ArrowUp => "Up",
        ArrowDown => "Down",
        ShiftLeft => "Left Shift",
        ShiftRight => "Right Shift",
        ControlLeft => "Left Ctrl",
        ControlRight => "Right Ctrl",
        AltLeft => "Left Alt",
        AltRight => "Right Alt",
        Backquote => "`",
        Minus => "-",
        Equal => "=",
        BracketLeft => "[",
        BracketRight => "]",
        Backslash => "\\",
        Semicolon => ";",
        Quote => "'",
        Comma => ",",
        Period => ".",
        Slash => "/",
        _ => return name,
    };
    short.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_label_comes_from_the_layout_not_the_code() {
        let mut azerty = KeyboardLayout::default();
        assert_eq!(azerty.label(KeyCode::KeyW), "W", "the US name until told");
        azerty.learn(KeyCode::KeyW, &Key::Character("z".into()));
        azerty.set(KeyCode::KeyQ, "A");
        assert_eq!(azerty.label(KeyCode::KeyW), "Z");
        assert_eq!(azerty.label(KeyCode::KeyQ), "A");
        assert_eq!(azerty.label(KeyCode::KeyS), "S");
        // Named keys keep their names.
        azerty.learn(
            KeyCode::Enter,
            &Key::Named(winit::keyboard::NamedKey::Enter),
        );
        assert_eq!(azerty.label(KeyCode::Enter), "Enter");
        assert_eq!(us_label(KeyCode::Digit7), "7");
        assert_eq!(us_label(KeyCode::F10), "F10");
    }

    #[test]
    fn the_candidate_window_follows_the_caret_while_the_ime_is_on() {
        let mut capture = TextCapture {
            area: Some([10.0, 20.0, 2.0, 17.0]),
            ..Default::default()
        };
        assert_eq!(capture.take_area_change(), None, "the IME is off");
        capture.wanted = true;
        assert_eq!(capture.take_change(), Some(true));
        assert_eq!(capture.take_area_change(), Some([10.0, 20.0, 2.0, 17.0]));
        assert_eq!(capture.take_area_change(), None, "once");
        capture.area = Some([30.0, 20.0, 2.0, 17.0]);
        assert_eq!(capture.take_area_change(), Some([30.0, 20.0, 2.0, 17.0]));
        // UI units to a 1440-pixel window: twice as many.
        assert_eq!(
            ui_to_window([10.0, 20.0, 2.0, 17.0], 1440.0, 0.0),
            [20.0, 40.0, 4.0, 34.0]
        );
    }

    #[test]
    fn the_ime_is_off_unless_captured() {
        let mut capture = TextCapture::default();
        assert!(!capture.wanted);
        assert_eq!(capture.take_change(), None, "nothing to do at the start");
        capture.wanted = true;
        assert_eq!(capture.take_change(), Some(true));
        assert_eq!(capture.take_change(), None);
        capture.wanted = false;
        assert_eq!(capture.take_change(), Some(false));
    }
}
