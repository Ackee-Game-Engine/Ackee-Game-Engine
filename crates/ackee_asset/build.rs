//! Hashes the code that cooks an image, for the cook's cache (`COOK_CODE`): this crate, the
//! workspace crates it is built on, the patched wgpu crates its shaders go through, the lock file
//! that names every other crate's version, and the compiler.
//!
//! `tests/cook_code.rs` holds the list to the manifests: a new workspace dependency has to be
//! added here.

use std::path::{Path, PathBuf};

const PARTS: [&str; 9] = [
    "crates/ackee_asset",
    "crates/ackee_core",
    "crates/ackee_geometry",
    "crates/ackee_gpu_jobs",
    "crates/ackee_vfs",
    "third_party/naga",
    "third_party/wgpu-hal",
    "Cargo.toml",
    "Cargo.lock",
];

fn files(path: &Path, out: &mut Vec<PathBuf>) {
    if path.is_file() {
        out.push(path.to_owned());
        return;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        // What tests and examples do is no part of what a cook makes.
        if !["tests", "examples", "benches", "target"]
            .iter()
            .any(|name| entry.file_name() == *name)
        {
            files(&entry.path(), out);
        }
    }
}

fn main() {
    let root = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo")).join("../..");
    println!("cargo:rerun-if-changed=build.rs");
    // FNV-1a, 128 bits wide.
    let mut hash = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128;
    let mut take = |bytes: &[u8]| {
        for &byte in bytes {
            // The same code checked out with other line endings is the same code.
            if byte != b'\r' {
                hash = (hash ^ u128::from(byte)).wrapping_mul(0x0100_0000_0000_0000_0000_013b);
            }
        }
        hash = (hash ^ 0x1ff).wrapping_mul(0x0100_0000_0000_0000_0000_013b);
    };
    for part in PARTS {
        let path = root.join(part);
        if !path.exists() {
            return;
        }
        println!("cargo:rerun-if-changed={}", path.display());
        let mut found = Vec::new();
        files(&path, &mut found);
        found.sort();
        for file in found {
            let name = file.strip_prefix(&root).unwrap_or(&file).to_string_lossy();
            take(name.replace('\\', "/").as_bytes());
            take(&std::fs::read(&file).unwrap_or_default());
        }
    }
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    if let Ok(version) = std::process::Command::new(rustc).arg("-V").output() {
        take(&version.stdout);
    }
    println!("cargo:rustc-env=ACKEE_ASSET_COOK_CODE={hash:032x}");
}
