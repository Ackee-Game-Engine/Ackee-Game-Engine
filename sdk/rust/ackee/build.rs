//! Records the compiler version so modules can report it to the engine.

fn main() {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let version = std::process::Command::new(rustc)
        .arg("--version")
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| s.trim().to_owned())
        .unwrap_or_else(|| "rustc unknown".into());
    println!("cargo::rustc-env=ACKEE_RUSTC_VERSION={version}");
    println!("cargo::rerun-if-env-changed=RUSTC");
}
