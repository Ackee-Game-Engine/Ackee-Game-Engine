//! Fonts, wrapped and measured text, the clip rectangle, typed text and key labels (ABI 1.22).
//!
//! A [`Font`] comes from a file in the asset directory or a pack ([`Context::ui_font`]); text in
//! it is drawn with [`Context::ui_text_box`], kerned, broken at `\n` and wrapped at a width, and
//! characters the font lacks come from the project's fallback fonts (`[ui] fonts`) and then
//! Hack, the default. [`Context::ui_measure_text`] says how big the same text is, wrapped the
//! same way, so a layout no longer guesses with the monospace [`crate::text_width`] (which stays
//! right for Hack). [`Context::ui_set_clip`] keeps what is drawn after it inside a rectangle:
//! the piece a scrolling list needs.
//!
//! [`Context::input_text`] is what the player typed this frame, from the keyboard and the IME;
//! [`Context::set_text_capture`] turns the IME on while a text field has focus (it is off
//! otherwise, because an active Japanese or Chinese IME takes the keys a game moves with), and
//! [`Context::key_label`] names a key as the player's keyboard prints it, for a prompt.
//!
//! On an engine older than 1.22, text draws in Hack unwrapped, measures as the monospace font,
//! nothing is clipped, nothing is typed and keys have their US names.

use ackee_script_api::*;
use glam::Vec2;

use crate::{Align, Color, Context, Key, Rect};

/// A font for [`Context::ui_text_box`]: from [`Context::ui_font`], or [`Font::DEFAULT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Font(pub u32);

impl Font {
    /// Hack, with the project's fallback fonts after it.
    pub const DEFAULT: Font = Font(ACKEE_FONT_DEFAULT);
}

pub(crate) fn align_raw(align: Align) -> u32 {
    match align {
        Align::Left => ACKEE_ALIGN_LEFT,
        Align::Center => ACKEE_ALIGN_CENTER,
        Align::Right => ACKEE_ALIGN_RIGHT,
    }
}

/// A key's US name, as an engine older than 1.22 has it: the letter or the digit (and nothing
/// for another key), as the C++ SDK answers.
fn us_label(key: Key) -> String {
    let raw = key as u32;
    let letter = |first: u32, base: u8| char::from(base + (raw - first) as u8).to_string();
    match raw {
        ACKEE_KEY_A..=ACKEE_KEY_Z => letter(ACKEE_KEY_A, b'A'),
        ACKEE_KEY_DIGIT_0..=ACKEE_KEY_DIGIT_9 => letter(ACKEE_KEY_DIGIT_0, b'0'),
        _ => String::new(),
    }
}

impl Context<'_> {
    /// Whether the engine has fonts, wrapping, measuring and the clip (ABI 1.22).
    pub fn has_fonts(&self) -> bool {
        self.api().abi_minor >= ACKEE_FONTS_MINOR
    }

    /// Whether the engine has typed text and key labels (ABI 1.22).
    pub fn has_text_input(&self) -> bool {
        self.api().abi_minor >= ACKEE_TEXT_INPUT_MINOR
    }

    /// Loads a font file (TrueType or OpenType, relative to the asset directory) and returns
    /// it; the same font for the same path. [`Font::DEFAULT`] when it cannot be loaded.
    pub fn ui_font(&mut self, path: &str) -> Font {
        if !self.has_fonts() {
            return Font::DEFAULT;
        }
        // SAFETY: `path` is valid for its length.
        Font(unsafe { (self.api().ui_font)(self.raw.host, path.as_ptr().cast(), path.len()) })
    }

    /// Draws text this frame in `font`, broken at `\n` and wrapped at `max_width` UI units
    /// between words (no wrapping at zero). `position` is the top of the first line at the
    /// aligned edge; each line is aligned on its own and `size` apart.
    #[allow(clippy::too_many_arguments)]
    pub fn ui_text_box(
        &mut self,
        font: Font,
        position: Vec2,
        size: f32,
        max_width: f32,
        text: &str,
        color: Color,
        align: Align,
    ) {
        if !self.has_fonts() {
            self.ui_text(position, size, text, color, align);
            return;
        }
        let color = AckeeColor {
            r: color.r,
            g: color.g,
            b: color.b,
            a: color.a,
        };
        // SAFETY: `text` is valid for its length and `color` is readable.
        unsafe {
            (self.api().ui_text_box)(
                self.raw.host,
                font.0,
                position.x,
                position.y,
                size,
                max_width,
                &color,
                align_raw(align),
                text.as_ptr().cast(),
                text.len(),
            )
        };
    }

    /// How big [`Context::ui_text_box`] would draw `text`: the widest line, and `size` times
    /// the lines, in UI units.
    pub fn ui_measure_text(&self, font: Font, size: f32, text: &str, max_width: f32) -> Vec2 {
        if !self.has_fonts() {
            return Vec2::new(crate::text_width(text, size), size);
        }
        let mut out = AckeeVec2::default();
        // SAFETY: `text` is valid for its length and `out` is writable.
        unsafe {
            (self.api().ui_measure_text)(
                self.raw.host,
                font.0,
                size,
                text.as_ptr().cast(),
                text.len(),
                max_width,
                &mut out,
            )
        };
        Vec2::new(out.x, out.y)
    }

    /// Clips every UI draw after this one this frame to `rect`, or stops clipping for `None`.
    pub fn ui_set_clip(&mut self, rect: Option<Rect>) {
        if !self.has_fonts() {
            return;
        }
        let raw = rect.map(|r| AckeeRect {
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
        });
        let pointer = raw.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
        // SAFETY: `pointer` is null or points at `raw`, which outlives the call.
        unsafe { (self.api().ui_set_clip)(self.raw.host, pointer) };
    }

    /// The text the player typed this frame, from the keyboard and the IME. Control
    /// characters are not in it: Backspace and Enter are keys.
    pub fn input_text(&self) -> String {
        if !self.has_text_input() {
            return String::new();
        }
        let read = |buffer: &mut [u8]| {
            // SAFETY: `buffer` is writable for its length.
            unsafe {
                (self.api().input_text)(self.raw.host, buffer.as_mut_ptr().cast(), buffer.len())
            }
        };
        read_text(read)
    }

    /// Turns the IME on while a text field has focus, and off again.
    pub fn set_text_capture(&mut self, on: bool) {
        if !self.has_text_input() {
            return;
        }
        // SAFETY: no pointers.
        unsafe { (self.api().input_text_capture)(self.raw.host, on) };
    }

    /// What the player's keyboard prints on `key`: `Z` for [`Key::W`] on an AZERTY keyboard.
    pub fn key_label(&self, key: Key) -> String {
        if !self.has_text_input() {
            return us_label(key);
        }
        let read = |buffer: &mut [u8]| {
            // SAFETY: `buffer` is writable for its length.
            unsafe {
                (self.api().input_key_label)(
                    self.raw.host,
                    key as u32,
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                )
            }
        };
        read_text(read)
    }
}

/// Text the engine writes into a buffer and says the full length of: read with a small buffer,
/// and again with one big enough when it was not.
pub(crate) fn read_text(read: impl Fn(&mut [u8]) -> usize) -> String {
    let mut buffer = vec![0u8; 64];
    let length = read(&mut buffer);
    if length > buffer.len() {
        buffer.resize(length, 0);
        let again = read(&mut buffer);
        buffer.truncate(again.min(length));
    } else {
        buffer.truncate(length);
    }
    String::from_utf8_lossy(&buffer).into_owned()
}
