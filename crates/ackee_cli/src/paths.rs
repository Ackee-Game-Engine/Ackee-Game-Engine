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

/// `ackee_player` next to this executable.
pub fn player_executable() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let player = exe.with_file_name(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    if player.is_file() {
        Ok(player)
    } else {
        Err(format!(
            "`{}` not found; build it with `cargo build -p ackee_player`",
            player.display()
        ))
    }
}

/// Canonicalizes a path without Windows' `\\?\` prefix (which MSBuild and cmd.exe reject).
pub fn normalize(path: &Path) -> std::io::Result<PathBuf> {
    let canonical = path.canonicalize()?;
    Ok(
        match canonical.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
            Some(stripped) => PathBuf::from(stripped),
            None => canonical,
        },
    )
}

/// Path with forward slashes, for embedding in TOML and CMake files.
pub fn forward_slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
