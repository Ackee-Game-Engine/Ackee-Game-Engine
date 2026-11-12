//! The Ackee Launcher (Phase 93): the program a developer opens first. It lists their
//! projects, makes new ones from the templates, knows which engines are on the machine, says
//! what the toolchain is missing, and opens the editor.
//!
//! It links no engine. [`model`] is everything the window shows and does, with no window in
//! it; what it asks of an engine it asks by running that engine's own `ackee`. [`app`] draws
//! the model on the UI kit's shell (`ackee_ui_kit::shell`), which the editor's look comes
//! with and the engine's renderer does not.

pub mod app;
pub mod model;
mod pages;
pub mod picker;
pub mod thumbs;
