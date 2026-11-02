//! What text fields and menus need of Phase 70 (ABI 1.51, Phases 70c, 70d and 70f): the IME's
//! composition and where its candidate window goes, the clipboard, styled text and switching
//! the running game's language. Home, End and Delete are [`Key::Home`](crate::Key::Home),
//! [`Key::End`](crate::Key::End) and [`Key::Delete`](crate::Key::Delete).
//!
//! [`Widgets::begin`](crate::widgets::Widgets::begin) uses all of the platform's: a focused
//! text field draws the IME's composition in place, puts its candidate window beside the caret,
//! and copies and pastes through the system's clipboard.
//!
//! On an older host nothing is being composed, the candidate window stays where the platform
//! puts it, the clipboard is empty and copies go nowhere, styled text draws as
//! [`Context::ui_text_box`] draws it, and the language does not switch.

use ackee_script_api::*;
use glam::Vec2;

use crate::text::{Font, align_raw, read_text};
use crate::widgets::Composition;
use crate::{Align, Color, Context, Rect};

/// How [`Context::ui_text_styled`] draws text (Phase 70c). The default draws exactly what
/// [`Context::ui_text_box`] draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    /// Drawn from the multi-channel signed distance field atlas: sharp at any scale, with true
    /// outlines and soft shadows. The coverage atlas otherwise.
    pub distance_field: bool,
    /// Wrapped lines but the last of each paragraph stretched to the width.
    pub justify: bool,
    /// Text cut short by `max_lines`, or a line that will not fit the width, ends in "…".
    pub ellipsis: bool,
    /// At most this many lines; zero is any number.
    pub max_lines: u32,
    /// UI units added between characters.
    pub letter_spacing: f32,
    /// Lines this many times the size apart; zero is one.
    pub line_height: f32,
    /// An outline round each glyph this many UI units wide; zero is none.
    pub outline_width: f32,
    pub outline_color: Color,
    /// A shadow this far right and down in UI units, behind the outline; a transparent
    /// `shadow_color` is none.
    pub shadow_offset: Vec2,
    /// How far the shadow's edge spreads in UI units.
    pub shadow_softness: f32,
    pub shadow_color: Color,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            distance_field: false,
            justify: false,
            ellipsis: false,
            max_lines: 0,
            letter_spacing: 0.0,
            line_height: 0.0,
            outline_width: 0.0,
            outline_color: Color::rgba(0.0, 0.0, 0.0, 0.0),
            shadow_offset: Vec2::ZERO,
            shadow_softness: 0.0,
            shadow_color: Color::rgba(0.0, 0.0, 0.0, 0.0),
        }
    }
}

impl TextStyle {
    /// As the ABI carries it.
    pub fn raw(&self) -> AckeeTextStyle {
        let flag = |on: bool, bit: u32| if on { bit } else { 0 };
        AckeeTextStyle {
            struct_size: size_of::<AckeeTextStyle>() as u32,
            flags: flag(self.distance_field, ACKEE_TEXT_DISTANCE_FIELD)
                | flag(self.justify, ACKEE_TEXT_JUSTIFY)
                | flag(self.ellipsis, ACKEE_TEXT_ELLIPSIS),
            max_lines: self.max_lines,
            letter_spacing: self.letter_spacing,
            line_height: self.line_height,
            outline_width: self.outline_width,
            outline_color: self.outline_color.raw(),
            shadow_offset: AckeeVec2 {
                x: self.shadow_offset.x,
                y: self.shadow_offset.y,
            },
            shadow_softness: self.shadow_softness,
            shadow_color: self.shadow_color.raw(),
        }
    }
}

impl Context<'_> {
    /// Whether the host has ABI 1.51's text calls: the IME's composition and candidate window,
    /// the clipboard, Home, End and Delete, styled text and switching the language.
    pub fn has_text_extras(&self) -> bool {
        self.api().abi_minor >= ACKEE_TEXT_EXTRAS_MINOR
    }

    /// What the IME is composing and has not committed, with its caret in bytes: what a text
    /// field draws in place at its own caret. `None` while nothing is being composed, and on
    /// an older host.
    pub fn input_composition(&self) -> Option<Composition> {
        if !self.has_text_extras() {
            return None;
        }
        let caret = std::cell::Cell::new(0u32);
        let text = read_text(|buffer| {
            host_call!(
                self,
                input_composition,
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                caret.as_ptr()
            ) as usize
        });
        (!text.is_empty()).then(|| Composition {
            caret: (caret.get() as usize).min(text.len()),
            text,
        })
    }

    /// Where the focused text field's caret is, in UI units: the IME puts its candidate window
    /// beside it. `None` lets the platform place it.
    pub fn set_ime_area(&mut self, area: Option<Rect>) {
        if !self.has_text_extras() {
            return;
        }
        let raw = area.map(Rect::raw);
        host_call!(
            self,
            input_ime_area,
            raw.as_ref()
                .map_or(std::ptr::null(), |r| r as *const AckeeRect)
        );
    }

    /// The clipboard's text: the system's in a windowed game, the run's own elsewhere. Empty
    /// for an empty clipboard and on an older host.
    pub fn clipboard(&self) -> String {
        if !self.has_text_extras() {
            return String::new();
        }
        read_text(|buffer| {
            host_call!(
                self,
                clipboard_get,
                buffer.as_mut_ptr().cast(),
                buffer.len()
            )
        })
    }

    /// Copies `text` to the clipboard (the system's too in a windowed game).
    pub fn set_clipboard(&mut self, text: &str) {
        if !self.has_text_extras() {
            return;
        }
        host_call!(self, clipboard_set, text.as_ptr().cast(), text.len());
    }

    /// Draws text as [`Context::ui_text_box`] does, with a [`TextStyle`]. On an older host it
    /// draws as `ui_text_box` draws.
    #[allow(clippy::too_many_arguments)]
    pub fn ui_text_styled(
        &mut self,
        font: Font,
        position: Vec2,
        size: f32,
        max_width: f32,
        text: &str,
        color: Color,
        align: Align,
        style: &TextStyle,
    ) {
        if !self.has_text_extras() {
            self.ui_text_box(font, position, size, max_width, text, color, align);
            return;
        }
        let (color, style) = (color.raw(), style.raw());
        host_call!(
            self,
            ui_text_styled,
            font.0,
            position.x,
            position.y,
            size,
            max_width,
            &color,
            align_raw(align),
            text.as_ptr().cast(),
            text.len(),
            &style
        );
    }

    /// Switches the running game's language (`pt-BR`, `ja`, or the pseudo-locale `qps-ploc`):
    /// every string from now on is in it, and the UI's fonts follow it. False for an empty
    /// locale, a game without strings, and on an older host.
    pub fn set_locale(&mut self, locale: &str) -> bool {
        if !self.has_text_extras() {
            return false;
        }
        host_call!(self, locale_set, locale.as_ptr().cast(), locale.len())
    }
}
