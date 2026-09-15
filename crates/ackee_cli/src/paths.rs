//! Locating the engine and the player.

use std::path::{Path, PathBuf};

/// The engine checkout: `ACKEE_ENGINE_ROOT`, or the tree this CLI was built from.
pub fn engine_root() -> Result<PathBuf, String> {
    let root = std::env::var_os("ACKEE_ENGINE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let root = normalize(&root).map_err(|e| format!("engine root `{}`: {e}", root.display()))?;
    if !root.join("sdk/rust/ackee/Cargo.toml").is_file()
        || !root.join("sdk/cpp/ackeeConfig.cmake").is_file()
    {
        return Err(format!(
            "`{}` does not look like an Ackee engine checkout; set ACKEE_ENGINE_ROOT",
            root.display()
        ));
    }
    Ok(root)
}

/// The player to run and package: `ACKEE_PLAYER`, or `ackee_player` next to this executable.
pub fn player_executable() -> Result<PathBuf, String> {
    match std::env::var_os("ACKEE_PLAYER") {
        Some(path) => Ok(PathBuf::from(path)),
        None => sibling_executable("ackee_player"),
    }
}

/// The dedicated server to run and package: `ACKEE_SERVER`, or `ackee_server` next to this
/// executable.
pub fn server_executable() -> Result<PathBuf, String> {
    match std::env::var_os("ACKEE_SERVER") {
        Some(path) => Ok(PathBuf::from(path)),
        None => sibling_executable("ackee_server"),
    }
}

/// An Ackee executable (`ackee_player`, `ackee_editor`) next to this one.
pub fn sibling_executable(name: &str) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let sibling = exe.with_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    if sibling.is_file() {
        Ok(sibling)
    } else {
        Err(format!(
            "`{}` not found; build it with `cargo build -p {name}`",
            sibling.display()
        ))
    }
}

pub use ackee_project::normalize;

/// Path with forward slashes, for embedding in TOML and CMake files.
pub fn forward_slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
