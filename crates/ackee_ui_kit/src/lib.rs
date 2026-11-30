//! The look the Ackee Editor and the Ackee Launcher share (Phase 93c), with no engine behind it.
//!
//! - [`theme`]: the Workbench palette, the sizes rows and controls are built on, the embedded
//!   fonts, and [`theme::apply`], which gives an egui context all of them.
//! - [`icons`]: the line icons and the Ackee mark, drawn with the painter.
//! - [`widgets`]: the controls the panels share.
//! - [`image`]: a picture as RGBA bytes, to and from PNG and into an egui texture.
//! - [`shell`]: a window that draws only UI, on a small GPU device of its own, and repaints
//!   only when something happens.
//!
//! The editor re-exports the first three under their old paths (`ackee_editor::theme`,
//! `ackee_editor::icons`, `ackee_editor::widgets`), and keeps the one piece that needs
//! `egui_dock`, the dock's style, for itself.

pub mod icons;
pub mod image;
pub mod shell;
pub mod theme;
pub mod widgets;

pub use image::Image;

/// The look, applied to `context`: [`theme::apply`].
pub fn style(context: &egui::Context) {
    theme::apply(context);
}
