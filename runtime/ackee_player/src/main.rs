//! The stock player: gameplay modules come from libraries (`--module` or `game.toml`).
//!
//! A release build is a windowed program on Windows, so a shipped game opens no console window
//! beside its own. Its log is in its log file (`<save dir>/../logs`); started from `ackee run`,
//! a script or a test, whatever it prints still reaches the console or pipe it was given, since
//! the parent hands it those. A debug build stays a console program, for the engine's own work.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    ackee_player::main_with(&[])
}
