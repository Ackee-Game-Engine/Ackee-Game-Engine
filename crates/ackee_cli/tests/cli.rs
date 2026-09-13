//! `ackee new` / `ackee build` end to end.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn ackee(args: &[&str], cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(args)
        .current_dir(cwd)
        // Share one target dir across generated Rust projects to avoid recompiling the SDK.
        .env(
            "CARGO_TARGET_DIR",
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ackee-test-modules/cli"),
        )
        .output()
        .expect("ackee runs")
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn rejects_invalid_names_and_languages() {
    let dir = scratch("invalid");
    let out = ackee(&["new", "my-game", "--lang", "rust"], &dir);
    assert!(!out.status.success());
    assert!(text(&out).contains("letters, digits"), "{}", text(&out));
    let out = ackee(&["new", "game", "--lang", "cobol"], &dir);
    assert!(!out.status.success() && text(&out).contains("unknown language"));
}

#[test]
fn build_rejects_rust_edition_2021_before_compiling() {
    let dir = scratch("edition");
    let out = ackee(&["new", "old_edition", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let manifest = dir.join("old_edition/Cargo.toml");
    let cargo_toml = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace("edition = \"2024\"", "edition = \"2021\"");
    std::fs::write(&manifest, cargo_toml).unwrap();

    let out = ackee(&["build", "old_edition"], &dir);
    assert!(!out.status.success(), "edition 2021 must be rejected");
    let message = text(&out);
    assert!(message.contains("uses Rust edition 2021"), "{message}");
    assert!(
        message.contains("require edition 2024 or newer"),
        "{message}"
    );
    assert!(
        !message.contains("Compiling"),
        "rejected before compiling anything:\n{message}"
    );
}

#[test]
fn new_rust_project_builds_a_module() {
    let dir = scratch("rust");
    let out = ackee(&["new", "hello_rust", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    for file in ["ackee.toml", "Cargo.toml", "src/lib.rs", ".gitignore"] {
        assert!(
            dir.join("hello_rust").join(file).is_file(),
            "missing {file}"
        );
    }
    let out = ackee(&["build", "hello_rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let built = stdout
        .lines()
        .find_map(|l| l.strip_prefix("built "))
        .expect("prints the module path");
    assert!(Path::new(built.trim()).is_file(), "{built}");
    assert!(built.contains("hello_rust"));
}

#[test]
fn new_cpp_project_builds_a_module() {
    if Command::new("cmake").arg("--version").output().is_err() {
        assert!(
            std::env::var_os("ACKEE_REQUIRE_CPP").is_none(),
            "cmake is required"
        );
        eprintln!("skipping: cmake not found");
        return;
    }
    let dir = scratch("cpp");
    let out = ackee(&["new", "hello_cpp"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    assert!(dir.join("hello_cpp/CMakeLists.txt").is_file());
    let out = ackee(&["build", "hello_cpp"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let module = dir
        .join("hello_cpp/build/bin")
        .join(format!("hello_cpp{}", std::env::consts::DLL_SUFFIX));
    assert!(module.is_file(), "missing {}", module.display());

    // Creating over an existing project is refused.
    let out = ackee(&["new", "hello_cpp"], &dir);
    assert!(!out.status.success() && text(&out).contains("already exists"));
}
