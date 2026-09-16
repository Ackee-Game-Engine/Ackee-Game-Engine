//! Records the wasm-bindgen version the engine builds against, so `ackee package --target web`
//! can tell the developer which `wasm-bindgen-cli` to install. The CLI and the crate must
//! agree: mismatched glue loads and then throws.

fn main() {
    println!("cargo:rerun-if-changed=../../Cargo.lock");
    let version = wasm_bindgen_version().unwrap_or_else(|| "0.2".to_string());
    println!("cargo:rustc-env=ACKEE_WASM_BINDGEN_VERSION={version}");
}

/// Reads the version out of the workspace lock file.
fn wasm_bindgen_version() -> Option<String> {
    let lock = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    let text = std::fs::read_to_string(lock).ok()?;
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if line.trim() == "name = \"wasm-bindgen\"" {
            let version = lines.next()?.trim().strip_prefix("version = ")?;
            return Some(version.trim_matches('"').to_owned());
        }
    }
    None
}
