//! The UI designer's calls (ABI 1.51, Phase 82): text assets, which [`crate::layout::Ui::load`]
//! reads a layout with and [`crate::layout::Ui::reload_if_changed`] reloads it with when the
//! editor's designer saves it, and layouts the engine holds itself, by handle, on a stack of
//! screens of its own: what graphs draw with, since a graph cannot hold a [`crate::layout::Ui`].
//! The engine lays those out and draws them with this SDK's own layout code and widget kit, so
//! a layout drawn through these calls makes exactly the draws a module's `Ui` makes.
//!
//! On an older host every call does nothing and answers `false`, `None` or nothing.

use ackee_script_api::*;

use crate::Context;
use crate::text::read_text;

/// A layout the engine holds ([`Context::open_layout`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LayoutHandle(pub u32);

fn abi_str(text: &str) -> AckeeStr {
    AckeeStr {
        data: text.as_ptr().cast(),
        length: text.len(),
    }
}

impl Context<'_> {
    /// Whether the host has the ABI 1.51 UI designer calls.
    pub fn has_ui_designer(&self) -> bool {
        self.api().abi_minor >= ACKEE_UI_DESIGNER_MINOR
    }

    /// The UTF-8 text asset at `path` (relative to the asset directory; from a mounted pack or
    /// the disk). `None` for a file that is not there, a path that is absolute or goes up, a file
    /// that is not UTF-8, in a parallel tick, and on an older host.
    pub fn read_asset_text(&self, path: &str) -> Option<String> {
        if !self.has_ui_designer() {
            return None;
        }
        let mut buffer = vec![0u8; 4096];
        // A file that grows between the asking and the reading is read again, a few times.
        for _ in 0..4 {
            let length = host_call!(
                self,
                asset_read_text,
                path.as_ptr().cast(),
                path.len(),
                buffer.as_mut_ptr().cast(),
                buffer.len()
            );
            if length == ACKEE_ASSET_MISSING {
                return None;
            }
            if length <= buffer.len() {
                buffer.truncate(length);
                return String::from_utf8(buffer).ok();
            }
            buffer.resize(length, 0);
        }
        None
    }

    /// A number that changes whenever the asset at `path` changes (1 the first time it is asked
    /// of, one more each time it is found changed): what [`crate::layout::Ui::reload_if_changed`]
    /// watches. `None` for a file that is not there, in a parallel tick, and on an older host.
    pub fn asset_generation(&self, path: &str) -> Option<u64> {
        if !self.has_ui_designer() {
            return None;
        }
        let generation = host_call!(self, asset_generation, path.as_ptr().cast(), path.len());
        (generation != 0).then_some(generation)
    }

    /// Opens the `*.ui.ron` layout at `path` as one the engine holds and draws (reloaded in
    /// place when its file changes). `None` when the file does not read or is not a layout (the
    /// engine logs why), in a parallel tick, and on an older host.
    pub fn open_layout(&mut self, path: &str) -> Option<LayoutHandle> {
        if !self.has_ui_designer() {
            return None;
        }
        let handle = host_call!(self, ui_layout_open, path.as_ptr().cast(), path.len());
        (handle != 0).then_some(LayoutHandle(handle))
    }

    /// Closes a layout the engine holds, taking it off the stack of screens if it is on it.
    /// False for a layout not open.
    pub fn close_layout(&mut self, layout: LayoutHandle) -> bool {
        self.has_ui_designer() && host_call!(self, ui_layout_close, layout.0)
    }

    /// Sets a value the layout reads to a number. False for a layout not open and an empty name.
    pub fn set_layout_number(&mut self, layout: LayoutHandle, name: &str, value: f64) -> bool {
        self.has_ui_designer()
            && host_call!(self, ui_layout_set_number, layout.0, abi_str(name), value)
    }

    /// Sets a value the layout reads to text. As [`Context::set_layout_number`].
    pub fn set_layout_text(&mut self, layout: LayoutHandle, name: &str, value: &str) -> bool {
        self.has_ui_designer()
            && host_call!(
                self,
                ui_layout_set_text,
                layout.0,
                abi_str(name),
                abi_str(value)
            )
    }

    /// Sets a value the layout reads to a bool. As [`Context::set_layout_number`].
    pub fn set_layout_bool(&mut self, layout: LayoutHandle, name: &str, value: bool) -> bool {
        self.has_ui_designer()
            && host_call!(self, ui_layout_set_bool, layout.0, abi_str(name), value)
    }

    /// A value of the layout as a number (a bool is 1 or 0; text and a value not set are 0).
    /// `None` for a layout not open, in a parallel tick, and on an older host.
    pub fn layout_number(&self, layout: LayoutHandle, name: &str) -> Option<f64> {
        if !self.has_ui_designer() {
            return None;
        }
        let value = host_call!(self, ui_layout_get_number, layout.0, abi_str(name));
        (!value.is_nan()).then_some(value)
    }

    /// A value of the layout as text (a text field's); empty for one that is not text, a layout
    /// not open, and on an older host.
    pub fn layout_text(&self, layout: LayoutHandle, name: &str) -> String {
        if !self.has_ui_designer() {
            return String::new();
        }
        read_text(|buffer| {
            host_call!(
                self,
                ui_layout_get_text,
                layout.0,
                abi_str(name),
                buffer.as_mut_ptr().cast(),
                buffer.len()
            )
        })
    }

    /// Draws the layout with its theme `theme` (the base styles for an empty or unknown name).
    pub fn set_layout_theme(&mut self, layout: LayoutHandle, theme: &str) -> bool {
        self.has_ui_designer() && host_call!(self, ui_layout_set_theme, layout.0, abi_str(theme))
    }

    /// Starts one of the layout's animations. False for a layout not open and an animation it
    /// has not got.
    pub fn play_layout_animation(&mut self, layout: LayoutHandle, animation: &str) -> bool {
        self.has_ui_designer() && host_call!(self, ui_layout_play, layout.0, abi_str(animation))
    }

    /// Tweens the layout to one of its states. False for a layout not open and a state it has
    /// not got.
    pub fn go_to_layout_state(&mut self, layout: LayoutHandle, state: &str) -> bool {
        self.has_ui_designer() && host_call!(self, ui_layout_go_to, layout.0, abi_str(state))
    }

    /// Draws the layout this frame as [`crate::layout::Ui::draw`] does, with the engine's input,
    /// after reloading its file if it changed and moving its animations on by the frame's time
    /// (once a frame). Returns whether the player asked to go back. False for a layout not open.
    pub fn draw_layout(&mut self, layout: LayoutHandle) -> bool {
        self.has_ui_designer() && host_call!(self, ui_layout_draw, layout.0)
    }

    /// Whether the node with the id `id` was used in the layout's last draw.
    pub fn layout_fired(&self, layout: LayoutHandle, id: &str) -> bool {
        self.has_ui_designer() && host_call!(self, ui_layout_fired, layout.0, abi_str(id))
    }

    /// Opens a layout the engine holds as the screen `name` on top of the engine's stack of
    /// screens, making its input context active. False for a layout not open, one already on the
    /// stack and an empty name.
    pub fn push_screen(&mut self, layout: LayoutHandle, name: &str) -> bool {
        self.has_ui_designer() && host_call!(self, ui_screen_push, layout.0, abi_str(name))
    }

    /// Closes the engine's top screen (its layout stays open). False with no screen.
    pub fn pop_screen(&mut self) -> bool {
        self.has_ui_designer() && host_call!(self, ui_screen_pop)
    }

    /// The name of the engine's top screen; `None` with no screen and on an older host.
    pub fn top_screen(&self) -> Option<String> {
        if !self.has_ui_designer() {
            return None;
        }
        let name = read_text(|buffer| {
            host_call!(
                self,
                ui_screen_top,
                buffer.as_mut_ptr().cast(),
                buffer.len()
            )
        });
        (!name.is_empty()).then_some(name)
    }

    /// Draws the engine's stack of screens as [`crate::layout::Screens::draw`] does. Returns
    /// whether back closed the top screen.
    pub fn draw_screens(&mut self) -> bool {
        self.has_ui_designer() && host_call!(self, ui_screens_draw)
    }
}
