//! The on-screen keyboard's text on iOS, an input method's composition included (Phase
//! 100A17).
//!
//! winit's iOS view takes the keyboard's committed text only (`UIKeyInput`), so what an input
//! method is composing (Japanese kana before they are converted, a Chinese pinyin syllable)
//! never reached a game. The Xcode project's `main.m` (`ackee package --target ios`) writes a
//! text view that adopts `UITextInput` and registers it here before the game starts
//! ([`platform::ackee_ios_register_text_input`]). While a text field has the keyboard, the
//! view hands over committed text, the composition with its caret, and Backspace and Return,
//! which [`IosText::drain`] gives [`Input`] as a desktop IME's arrive: committed text as
//! typed text, the composition as [`Composition`], the two keys as key presses.
//!
//! A build whose `main.m` registers nothing (one made before this, a test binary) keeps
//! winit's keyboard: [`set_capture`] answers false and the runner asks winit instead.

use std::sync::Mutex;

use winit::keyboard::KeyCode;

use crate::{Composition, Input};

/// What the text view handed over, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextEvent {
    Commit(String),
    /// What is being composed and its caret, as byte offsets into it (winit's convention).
    Composing {
        text: String,
        caret: Option<(usize, usize)>,
    },
    Backspace,
    Return,
}

static EVENTS: Mutex<Vec<TextEvent>> = Mutex::new(Vec::new());

#[cfg(target_os = "ios")]
fn push(event: TextEvent) {
    EVENTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(event);
}

/// A caret given as UTF-16 offsets (UIKit's) as byte offsets into `text`, each held to the
/// text's end and to a character boundary.
pub fn utf16_to_bytes(text: &str, start: usize, end: usize) -> (usize, usize) {
    let byte_at = |units: usize| {
        let mut counted = 0;
        for (byte, character) in text.char_indices() {
            if counted >= units {
                return byte;
            }
            counted += character.len_utf16();
        }
        text.len()
    };
    let (start, end) = (byte_at(start), byte_at(end));
    (start.min(end), end.max(start))
}

/// Gives the keyboard's events to the game's input, a frame at a time.
#[derive(Debug, Default)]
pub struct IosText {
    /// Keys pressed by the last drain, let go by the next, so a game sees each press and its
    /// release on frames of their own, as a key on a keyboard gives them.
    held: Vec<KeyCode>,
}

impl IosText {
    /// Applies what the keyboard handed over since the last call.
    pub fn drain(&mut self, input: &mut Input) {
        let events = std::mem::take(
            &mut *EVENTS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        self.apply(events, input);
    }

    /// Applies `events` (the testable half of [`IosText::drain`]).
    pub fn apply(&mut self, events: Vec<TextEvent>, input: &mut Input) {
        for key in self.held.drain(..) {
            input.set_key(key, false);
        }
        for event in events {
            match event {
                TextEvent::Commit(text) => {
                    input.set_composition(None);
                    input.add_text(&text);
                }
                TextEvent::Composing { text, caret } => {
                    input.set_composition(Some(Composition {
                        text,
                        cursor: caret,
                    }));
                }
                TextEvent::Backspace | TextEvent::Return => {
                    let key = match event {
                        TextEvent::Backspace => KeyCode::Backspace,
                        _ => KeyCode::Enter,
                    };
                    input.set_key(key, true);
                    self.held.push(key);
                }
            }
        }
    }
}

/// Turns the text view's keyboard on or off; false where `main.m` registered no text view, and
/// then the window's own (winit's) is to be used.
pub fn set_capture(on: bool) -> bool {
    #[cfg(target_os = "ios")]
    return platform::set_capture(on);
    #[cfg(not(target_os = "ios"))]
    {
        let _ = on;
        false
    }
}

#[cfg(target_os = "ios")]
#[expect(
    unsafe_code,
    reason = "the text view is reached through C functions main.m registers, and hands text \
              over as C strings (scripts/unsafe-allow.toml)"
)]
mod platform {
    use std::ffi::{CStr, c_char, c_int, c_long};
    use std::sync::OnceLock;

    use super::{TextEvent, push, utf16_to_bytes};

    type CommitFn = extern "C" fn(*const c_char);
    type MarkedFn = extern "C" fn(*const c_char, c_long, c_long);
    type KeyFn = extern "C" fn(c_int);
    type CaptureFn = extern "C" fn(bool, CommitFn, MarkedFn, KeyFn) -> bool;

    static CAPTURE: OnceLock<CaptureFn> = OnceLock::new();

    /// Called by the Xcode project's `main.m` before the game starts, with its text view's
    /// switch.
    #[unsafe(no_mangle)]
    pub extern "C" fn ackee_ios_register_text_input(capture: CaptureFn) {
        let _ = CAPTURE.set(capture);
    }

    /// The text `main.m` hands over, which is UTF-8 and lives for the call.
    fn text(utf8: *const c_char) -> String {
        if utf8.is_null() {
            return String::new();
        }
        // SAFETY: main.m passes an NSString's `UTF8String`, NUL-terminated and alive until the
        // call returns, which this copy does not outlast.
        unsafe { CStr::from_ptr(utf8) }
            .to_string_lossy()
            .into_owned()
    }

    extern "C" fn commit(utf8: *const c_char) {
        push(TextEvent::Commit(text(utf8)));
    }

    extern "C" fn marked(utf8: *const c_char, start: c_long, end: c_long) {
        let text = text(utf8);
        let caret = utf16_to_bytes(&text, start.max(0) as usize, end.max(0) as usize);
        push(TextEvent::Composing {
            text,
            caret: Some(caret),
        });
    }

    extern "C" fn key(key: c_int) {
        push(match key {
            0 => TextEvent::Backspace,
            _ => TextEvent::Return,
        });
    }

    pub(super) fn set_capture(on: bool) -> bool {
        let Some(capture) = CAPTURE.get() else {
            return false;
        };
        let taken = capture(on, commit, marked, key);
        ackee_core::log::info!(on, taken, "the text view has the keyboard");
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uikits_caret_is_a_byte_range_of_the_composition() {
        // "にほ": each kana one UTF-16 unit and three bytes.
        assert_eq!(utf16_to_bytes("にほ", 1, 2), (3, 6));
        assert_eq!(utf16_to_bytes("にほ", 2, 2), (6, 6));
        // An emoji is two UTF-16 units and four bytes.
        assert_eq!(utf16_to_bytes("a😀b", 3, 3), (5, 5));
        // Past the end, the end.
        assert_eq!(utf16_to_bytes("ab", 9, 12), (2, 2));
    }

    #[test]
    fn the_keyboards_text_reaches_input_as_a_desktop_imes_does() {
        let mut input = Input::default();
        let mut ios = IosText::default();
        ios.apply(
            vec![TextEvent::Composing {
                text: "にほ".into(),
                caret: Some((6, 6)),
            }],
            &mut input,
        );
        assert_eq!(input.composition().map(|c| c.text.as_str()), Some("にほ"));
        assert_eq!(input.text(), "");
        // Converted and committed: the composition goes, the text arrives.
        ios.apply(vec![TextEvent::Commit("日本".into())], &mut input);
        assert_eq!(input.composition(), None);
        assert_eq!(input.text(), "日本");
        // Backspace is a press this frame and a release the next.
        ios.apply(vec![TextEvent::Backspace], &mut input);
        assert!(input.key_down(KeyCode::Backspace));
        ios.apply(Vec::new(), &mut input);
        assert!(!input.key_down(KeyCode::Backspace));
        // Return is Enter.
        ios.apply(vec![TextEvent::Return], &mut input);
        assert!(input.key_down(KeyCode::Enter));
        assert!(!set_capture(true) || cfg!(target_os = "ios"));
    }
}
