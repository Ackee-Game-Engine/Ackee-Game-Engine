//! Records the commit the engine was built from, so a crash report names it.
//!
//! `ACKEE_BUILD_COMMIT` wins when set (a build machine without the repository); otherwise git
//! is asked, and the build reruns when `HEAD` moves. Neither: `unknown`.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=ACKEE_BUILD_COMMIT");
    let commit = std::env::var("ACKEE_BUILD_COMMIT")
        .ok()
        .filter(|commit| !commit.is_empty())
        .or_else(git_commit)
        .unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=ACKEE_BUILD_COMMIT={commit}");
}

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    Some(text.trim().to_owned()).filter(|text| !text.is_empty())
}

fn git_commit() -> Option<String> {
    let commit = git(&["rev-parse", "--short=12", "HEAD"])?;
    // Rerun when HEAD or the branch it names moves (a worktree's HEAD is its own; its refs
    // are the repository's).
    let mut watched = vec![git(&["rev-parse", "--git-path", "HEAD"])];
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        watched.push(git(&["rev-parse", "--git-path", &branch]));
        watched.push(git(&["rev-parse", "--git-path", "packed-refs"]));
    }
    // Only files that exist: cargo takes a missing one as changed on every build.
    for path in watched.into_iter().flatten() {
        if let Ok(path) = std::fs::canonicalize(PathBuf::from(path)) {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
    Some(commit)
}
