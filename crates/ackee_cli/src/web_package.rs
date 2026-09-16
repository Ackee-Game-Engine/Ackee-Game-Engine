//! `ackee package --target web`: the game as a page.
//!
//! ```text
//! dist/blaster_rust-web/
//!   index.html            canvas, loading text, and the module script that starts the game
//!   blaster_rust.js       wasm-bindgen's glue
//!   blaster_rust_bg.wasm  the engine, the gameplay module and the player, in one binary
//!   blaster_rust.ackpak   the cooked assets, streamed by the page
//!   game.toml             the same launcher file a native package has
//! ```
//!
//! The web has no dynamic loading, so the gameplay module is linked into the binary exactly as
//! `--static` does natively: the CLI generates a `cdylib` crate that depends on the module and
//! calls [`ackee_player::web::start`] from a `#[wasm_bindgen(start)]` function, builds it for
//! `wasm32-unknown-unknown`, and runs `wasm-bindgen` over the result.
//!
//! Needed once: `rustup target add wasm32-unknown-unknown` and a `wasm-bindgen` CLI of the same
//! version as the crate the engine builds against (`cargo install wasm-bindgen-cli --version
//! <version>`); a mismatch is the usual cause of a page that loads and then throws. `wasm-opt`
//! is used when it is on the PATH and skipped, with a note, when it is not.

use std::path::{Path, PathBuf};
use std::process::Command;

use ackee_project::{Language, Project};

use crate::package::Packaged;
use crate::paths::{engine_root, forward_slashes};

/// The wasm-bindgen version the engine builds against. The CLI's output has to match it.
const WASM_BINDGEN_VERSION: &str = env!("ACKEE_WASM_BINDGEN_VERSION");

pub const TARGET: &str = "wasm32-unknown-unknown";

/// How to build the web package.
#[derive(Debug, Default, Clone)]
pub struct WebOptions {
    /// Skip `wasm-opt` even when it is available (a faster build while developing).
    pub no_optimize: bool,
}

/// Turns a packaged game into a web build, in place: the player and the module library are
/// replaced by a wasm binary and its glue, and an `index.html` is written beside them.
pub fn build(project: &Project, packaged: &Packaged, options: &WebOptions) -> Result<(), String> {
    let name = &project.manifest.project.name;
    match project.manifest.project.language {
        Language::Rust => {}
        Language::Cpp => {
            return Err(
                "C++ gameplay modules cannot be built for the web yet: that needs the wasi-sdk \
                 toolchain to compile them to wasm objects and link them into the player. A Rust \
                 project packages for the web today."
                    .into(),
            );
        }
        Language::Graph => {
            return Err(
                "graph projects cannot be packaged for the web yet: a graph module is a \
                 directory the host reads with `read_dir`, and a page has no directory to read. \
                 The graphs would have to be listed in `game.toml` and loaded through the \
                 virtual file system first."
                    .into(),
            );
        }
    }
    if !project.manifest.graphs.is_empty() {
        return Err(
            "a project with `[[graphs]]` cannot be packaged for the web yet, for the same \
             reason: graph modules are read from a directory, which a page does not have"
                .into(),
        );
    }

    // The native player and module have no place in a web build.
    remove_native_files(packaged)?;

    let crate_dir = generate_crate(project)?;
    let wasm = build_wasm(&crate_dir, name)?;
    bindgen(&wasm, name, &packaged.dir)?;
    let binary = packaged.dir.join(format!("{name}_bg.wasm"));
    if !options.no_optimize {
        optimize(&binary);
    }
    std::fs::write(
        packaged.dir.join("index.html"),
        index_html(name, &project.window_title()),
    )
    .map_err(|e| format!("cannot write index.html: {e}"))?;
    Ok(())
}

/// Deletes what only a native package needs: the player executable and any module libraries.
fn remove_native_files(packaged: &Packaged) -> Result<(), String> {
    let _ = std::fs::remove_file(&packaged.executable);
    let entries = std::fs::read_dir(&packaged.dir)
        .map_err(|e| format!("cannot read `{}`: {e}", packaged.dir.display()))?;
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        let is_library = path.extension().is_some_and(|extension| {
            ["dll", "dylib", "so"]
                .iter()
                .any(|known| extension == *known)
        });
        if is_library {
            std::fs::remove_file(&path)
                .map_err(|e| format!("cannot remove `{}`: {e}", path.display()))?;
        }
    }
    Ok(())
}

/// Writes the `cdylib` crate that ties the player to the game's module, and returns its
/// directory.
fn generate_crate(project: &Project) -> Result<PathBuf, String> {
    let engine = engine_root()?;
    let name = &project.manifest.project.name;
    let crate_dir = project.dir.join("build-web").join("player");
    std::fs::create_dir_all(crate_dir.join("src"))
        .map_err(|e| format!("cannot create `{}`: {e}", crate_dir.display()))?;

    let player_features = if project.manifest.physics.deterministic {
        ", features = [\"deterministic\"]"
    } else {
        ""
    };
    let mut dependencies = format!(
        "ackee_player = {{ path = \"{}\"{player_features} }}\n\
         wasm-bindgen = \"{WASM_BINDGEN_VERSION}\"\n",
        forward_slashes(&engine.join("runtime/ackee_player"))
    );
    let modules = {
        let package = crate::builder::rust_package_name(project)?;
        dependencies.push_str(&format!(
            "{package} = {{ path = \"{}\" }}\n\
             ackee = {{ path = \"{}\", features = [\"static-link\"] }}\n",
            forward_slashes(&project.dir),
            forward_slashes(&engine.join("sdk/rust/ackee"))
        ));
        format!(
            "&[ackee_player::StaticModule {{ name: \"{name}\", init: {}::ackee_module_init }}]",
            package.replace('-', "_")
        )
    };

    let manifest = format!(
        "# Generated by `ackee package --target web`. Do not edit.\n\
         [package]\n\
         name = \"{name}_web_player\"\n\
         version = \"0.1.0\"\n\
         edition = \"2024\"\n\
         publish = false\n\n\
         [lib]\n\
         crate-type = [\"cdylib\"]\n\n\
         [dependencies]\n\
         {dependencies}\n\
         # Smaller binaries: the wasm is downloaded before anyone can play.\n\
         [profile.release]\n\
         opt-level = \"s\"\n\
         lto = true\n\
         codegen-units = 1\n\
         panic = \"abort\"\n\n\
         # A workspace of its own, even when the project sits inside another workspace.\n\
         [workspace]\n"
    );
    let lib = format!(
        "//! Generated by `ackee package --target web`. Do not edit.\n\n\
         use wasm_bindgen::prelude::wasm_bindgen;\n\n\
         /// Started by the page as soon as the module is instantiated.\n\
         #[wasm_bindgen(start)]\n\
         pub fn start() {{\n    \
         ackee_player::web::start({modules}, ackee_player::web::WebOptions::default());\n}}\n"
    );
    write(&crate_dir.join("Cargo.toml"), &manifest)?;
    write(&crate_dir.join("src/lib.rs"), &lib)?;
    let lock = engine.join("Cargo.lock");
    if lock.is_file() {
        std::fs::copy(&lock, crate_dir.join("Cargo.lock"))
            .map_err(|e| format!("cannot copy `{}`: {e}", lock.display()))?;
    }
    Ok(crate_dir)
}

/// Builds the generated crate for wasm and returns the binary cargo produced.
fn build_wasm(crate_dir: &Path, name: &str) -> Result<PathBuf, String> {
    let target_dir = engine_root()?.join("target/ackee-web");
    let status = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(["build", "--release", "--target", TARGET, "--manifest-path"])
        .arg(crate_dir.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target_dir)
        .status()
        .map_err(|e| format!("failed to run cargo: {e}"))?;
    if !status.success() {
        return Err(format!(
            "building the web player failed (is the target installed? \
             `rustup target add {TARGET}`)"
        ));
    }
    let wasm = target_dir
        .join(TARGET)
        .join("release")
        .join(format!("{name}_web_player.wasm"));
    if wasm.is_file() {
        Ok(wasm)
    } else {
        Err(format!("expected `{}` after building", wasm.display()))
    }
}

/// Runs wasm-bindgen over the binary, writing the glue and the final wasm into `out`.
fn bindgen(wasm: &Path, name: &str, out: &Path) -> Result<(), String> {
    let output = Command::new("wasm-bindgen")
        .args(["--target", "web", "--no-typescript", "--out-name", name])
        .arg("--out-dir")
        .arg(out)
        .arg(wasm)
        .output()
        .map_err(|e| {
            format!(
                "cannot run wasm-bindgen: {e}\n\
                 install the matching version: \
                 `cargo install wasm-bindgen-cli --version {WASM_BINDGEN_VERSION}`"
            )
        })?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "wasm-bindgen failed ({}): {}\n\
         a version mismatch is the usual cause; the engine builds against {WASM_BINDGEN_VERSION}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

/// Shrinks the binary with `wasm-opt`, if it is installed. A missing `wasm-opt` is worth a note
/// and not a failure: the page works either way, it is just larger.
fn optimize(binary: &Path) {
    let temporary = binary.with_extension("opt.wasm");
    let output = Command::new("wasm-opt")
        .args([
            "-Os",
            "--enable-bulk-memory",
            "--enable-nontrapping-float-to-int",
        ])
        .arg(binary)
        .arg("-o")
        .arg(&temporary)
        .output();
    match output {
        Ok(output) if output.status.success() => {
            let before = file_size(binary);
            if std::fs::rename(&temporary, binary).is_ok() {
                println!(
                    "  wasm-opt: {} -> {}",
                    kilobytes(before),
                    kilobytes(file_size(binary))
                );
            }
        }
        Ok(output) => {
            let _ = std::fs::remove_file(&temporary);
            println!(
                "note: wasm-opt failed ({}); shipping the unoptimized binary",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Err(_) => println!(
            "note: wasm-opt is not installed (binaryen); the binary is larger than it needs to be"
        ),
    }
}

fn file_size(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.len())
}

fn kilobytes(bytes: u64) -> String {
    format!("{:.0} KB", bytes as f64 / 1024.0)
}

/// The page: a canvas that fills the window, the loading text the player writes to, and the
/// module script that starts the game.
fn index_html(name: &str, title: &str) -> String {
    format!(
        "<!DOCTYPE html>\n\
         <html lang=\"en\">\n\
         <head>\n\
         <meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1, \
         user-scalable=no\">\n\
         <title>{title}</title>\n\
         <style>\n\
         html, body {{ margin: 0; height: 100%; background: #101014; color: #e8e8ef;\n  \
         font: 16px/1.5 system-ui, sans-serif; overflow: hidden; }}\n\
         #ackee {{ display: block; width: 100%; height: 100%; touch-action: none; }}\n\
         #ackee-loading {{ position: absolute; inset: 0; display: grid; place-content: center;\n  \
         text-align: center; }}\n\
         </style>\n\
         </head>\n\
         <body>\n\
         <canvas id=\"ackee\" tabindex=\"0\"></canvas>\n\
         <div id=\"ackee-loading\">Loading…</div>\n\
         <script type=\"module\">\n  \
         import init from './{name}.js';\n  \
         init().catch((error) => {{\n    \
         document.getElementById('ackee-loading').textContent = error;\n    \
         console.error(error);\n  \
         }});\n\
         </script>\n\
         </body>\n\
         </html>\n",
        title = escape(title)
    )
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    // Leave unchanged files alone so cargo doesn't rebuild for nothing.
    if std::fs::read_to_string(path).is_ok_and(|existing| existing == text) {
        return Ok(());
    }
    std::fs::write(path, text).map_err(|e| format!("cannot write `{}`: {e}", path.display()))
}
