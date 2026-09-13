//! Helpers for building test modules.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

pub fn workspace_root() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    // `canonicalize` returns `\\?\C:\...` on Windows, which MSBuild/cmd.exe cannot use.
    match path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(stripped) => PathBuf::from(stripped),
        None => path,
    }
}

/// Builds `probe_rust` with `ACKEE_PROBE_VARIANT=<variant>` into its own target dir
/// and returns the path of the resulting shared library. Each variant builds once.
pub fn probe_rust(variant: &'static str) -> PathBuf {
    static BUILDS: Mutex<Vec<(&'static str, PathBuf)>> = Mutex::new(Vec::new());
    let mut builds = BUILDS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, path)) = builds.iter().find(|(v, _)| *v == variant) {
        return path.clone();
    }
    let target_dir = workspace_root()
        .join("target")
        .join("ackee-test-modules")
        .join(variant);
    let status = Command::new(env!("CARGO"))
        .args(["build", "-p", "probe_rust", "--target-dir"])
        .arg(&target_dir)
        .env("ACKEE_PROBE_VARIANT", variant)
        .current_dir(workspace_root())
        .status()
        .expect("cargo runs");
    assert!(
        status.success(),
        "building probe_rust variant {variant} failed"
    );
    let path = target_dir
        .join("debug")
        .join(library_file_name("probe_rust"));
    assert!(path.is_file(), "missing {}", path.display());
    builds.push((variant, path.clone()));
    path
}

pub fn library_file_name(stem: &str) -> String {
    format!(
        "{}{stem}{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// A per-test scratch directory under the target dir.
pub fn scratch_dir(name: &str) -> PathBuf {
    static LOCK: OnceLock<()> = OnceLock::new();
    LOCK.get_or_init(|| ());
    let dir = workspace_root()
        .join("target")
        .join("ackee-test-scratch")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn copy(from: &Path, to: &Path) {
    std::fs::copy(from, to)
        .unwrap_or_else(|e| panic!("copy {} -> {}: {e}", from.display(), to.display()));
}
