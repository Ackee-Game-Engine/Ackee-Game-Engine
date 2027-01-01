//! Content players make (ADR 0165): a level, a track or a set of parts as one file, checked
//! before a game uses it.
//!
//! - A **package** is an `.ackpak` with a [`Manifest`] (`content.ron`) and a main prefab. Files in
//!   it name each other as `package:<path>` and the game's own files by their asset paths, so a
//!   package works whatever it is called once shared.
//! - [`check`] says everything wrong with one: what no package may do (reach outside itself, bring
//!   visual scripts or native code), then what the game's [`Rules`] add.
//! - [`Installed`] serves one to the engine's file system under a folder of its own, so it can
//!   never stand in for a file of the game.
//!
//! The engine's calls and `ackee pack` both use this crate, so they agree on what is allowed.

mod check;
mod package;

pub use check::{Count, Rules, check};
pub use package::{
    Installed, MAIN, MANIFEST, Manifest, PACKAGE_PREFIX, hash, is_name, main_file, manifest,
    pack_folder, write,
};
