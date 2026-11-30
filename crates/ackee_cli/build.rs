//! Records what `ackee --version --json` says about the build (Phase 93b): the commit it was
//! built from, the compiler that built it and the profile.
//!
//! None of it is needed to build. Outside a git checkout, or without `git`, there is no
//! commit, and `ackee` says so.

use std::path::Path;
use std::process::Command;

fn output(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (output.status.success() && !text.is_empty()).then_some(text)
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    if let Some(commit) = output("git", &["rev-parse", "--short=12", "HEAD"]) {
        println!("cargo:rustc-env=ACKEE_BUILD_COMMIT={commit}");
    }
    // Build again when the checkout moves to another commit: `HEAD` changes on a switch, and
    // the branch's own file on a commit. A file that is not there (a packed ref) would make
    // every build a rebuild, so only files that exist are watched.
    let mut watched = vec!["HEAD".to_owned(), "packed-refs".to_owned()];
    watched.extend(output("git", &["symbolic-ref", "-q", "HEAD"]));
    for name in watched {
        if let Some(path) = output("git", &["rev-parse", "--git-path", &name])
            && Path::new(&path).is_file()
        {
            println!("cargo:rerun-if-changed={path}");
        }
    }

    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let version = output(&rustc, &["--version"])
        .and_then(|text| text.split_whitespace().nth(1).map(str::to_owned))
        .unwrap_or_default();
    println!("cargo:rustc-env=ACKEE_BUILD_RUSTC={version}");
    println!(
        "cargo:rustc-env=ACKEE_BUILD_PROFILE={}",
        std::env::var("PROFILE").unwrap_or_default()
    );
}
