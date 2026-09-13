//! `ackee new` project templates.

use std::path::{Path, PathBuf};

use crate::paths::{forward_slashes, normalize};
use ackee_project::{Language, is_identifier};

/// Creates `<parent>/<name>` from the template for `language`.
pub fn create(
    parent: &Path,
    name: &str,
    language: Language,
    engine_root: &Path,
) -> Result<PathBuf, String> {
    if !is_identifier(name) {
        return Err(format!(
            "project name `{name}` may only use letters, digits and `_` (it becomes the module name)"
        ));
    }
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
    let dir = normalize(parent).map_err(|e| e.to_string())?.join(name);
    if dir.exists() {
        return Err(format!("`{}` already exists", dir.display()));
    }
    let engine = forward_slashes(engine_root);
    let files: Vec<(&str, String)> = match language {
        Language::Rust => vec![
            ("ackee.toml", manifest(name, "rust")),
            (
                "Cargo.toml",
                RUST_CARGO
                    .replace("{name}", name)
                    .replace("{engine}", &engine),
            ),
            ("src/lib.rs", RUST_LIB.replace("{name}", name)),
            (".gitignore", "/target/\n/build-static/\n/dist/\n".into()),
        ],
        Language::Cpp => vec![
            ("ackee.toml", manifest(name, "cpp")),
            (
                "CMakeLists.txt",
                CPP_CMAKE
                    .replace("{name}", name)
                    .replace("{engine}", &engine),
            ),
            ("src/rotator.cpp", CPP_SOURCE.into()),
            (
                ".gitignore",
                "/build/\n/build-release/\n/build-static/\n/dist/\n".into(),
            ),
        ],
    };
    for (relative, contents) in files {
        let path = dir.join(relative);
        std::fs::create_dir_all(path.parent().expect("has parent")).map_err(|e| e.to_string())?;
        std::fs::write(&path, contents)
            .map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
    }
    Ok(dir)
}

fn manifest(name: &str, language: &str) -> String {
    format!(
        "[project]\nname = \"{name}\"\nlanguage = \"{language}\"\n\n\
         # Components `ackee run` attaches to a demo cube. Add a [game] section naming a scene\n\
         # to make a scene-based game (see \"Your first component\" in the Ackee book).\n\
         [demo]\ncomponents = [\"Rotator\"]\n"
    )
}

const RUST_CARGO: &str = r#"[package]
name = "{name}"
version = "0.1.0"
# Ackee gameplay modules require Rust edition 2024 or newer.
edition = "2024"
rust-version = "1.89"
publish = false

[lib]
# rlib too, so `ackee package --static` can link the module into a player.
crate-type = ["cdylib", "rlib"]

[dependencies]
ackee = { path = "{engine}/sdk/rust/ackee" }

# A standalone workspace, so the project builds on its own.
[workspace]
"#;

const RUST_LIB: &str = r#"//! {name}: an Ackee gameplay module.

use ackee::prelude::*;

/// Rotates its entity. Edit, run `ackee build`, and a running game reloads it.
#[derive(Component, Debug)]
pub struct Rotator {
    #[property]
    degrees_per_second: f32,
}

impl Default for Rotator {
    fn default() -> Self {
        Self { degrees_per_second: 45.0 }
    }
}

impl Behaviour for Rotator {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        ctx.info(format_args!("Rotator started ({} deg/s)", self.degrees_per_second));
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        ctx.transform_mut().rotate_y(self.degrees_per_second.to_radians() * dt);
    }
}

ackee::module!("{name}", [Rotator]);
"#;

const CPP_CMAKE: &str = r#"cmake_minimum_required(VERSION 3.28)
project({name} LANGUAGES CXX)

# Ackee requires C++20 or newer. Set -DCMAKE_CXX_STANDARD=23 (or 26) for a newer standard.
if(NOT CMAKE_CXX_STANDARD)
    set(CMAKE_CXX_STANDARD 20)
endif()
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(ackee CONFIG REQUIRED PATHS "{engine}/sdk/cpp" NO_DEFAULT_PATH)

ackee_add_module({name} SOURCES src/rotator.cpp)
"#;

const CPP_SOURCE: &str = r#"// An Ackee gameplay component. Edit, run `ackee build`, and a running game reloads it.
#include <ackee/ackee.hpp>

#include <numbers>

class Rotator : public ackee::Component {
    ACKEE_COMPONENT(Rotator)
public:
    ACKEE_PROPERTY(float, degrees_per_second) = 45.0f;

    void on_begin_play() override {
        ackee::log_info("Rotator started ({} deg/s)", degrees_per_second.get());
    }

    void on_tick(float dt) override {
        transform().rotate_y(degrees_per_second * std::numbers::pi_v<float> / 180.0f * dt);
    }
};
ACKEE_REGISTER(Rotator);
"#;
