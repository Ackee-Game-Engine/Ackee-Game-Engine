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
            (".mcp.json", MCP_CONFIG.into()),
            (
                ".gitignore",
                "/target/\n/build-static/\n/dist/\n/.ackee/\n".into(),
            ),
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
            (".mcp.json", MCP_CONFIG.into()),
            (
                ".gitignore",
                "/build/\n/build-release/\n/build-static/\n/dist/\n/.ackee/\n".into(),
            ),
        ],
        Language::Graph => vec![
            (
                "ackee.toml",
                format!(
                    "{}\n# The graph module holding this project's components.\n[[graphs]]\nname = \"{name}\"\ndir = \"graphs\"\n",
                    manifest(name, "graph")
                ),
            ),
            ("graphs/Rotator.graph.ron", GRAPH_ROTATOR.into()),
            (".mcp.json", MCP_CONFIG.into()),
            (".gitignore", "/dist/\n/.ackee/\n".into()),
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
    let dlss_project_id = ackee_project::new_dlss_project_id();
    format!(
        "[project]\nname = \"{name}\"\nlanguage = \"{language}\"\n\
         # This game's id for NVIDIA's driver when it upscales with DLSS; keep it for the\n\
         # game's life, and don't copy it into another project.\n\
         dlss_project_id = \"{dlss_project_id}\"\n\n\
         # Components `ackee run` attaches to a demo cube. Add a [game] section naming a scene\n\
         # to make a scene-based game (see \"Your first component\" in the Ackee book).\n\
         [demo]\ncomponents = [\"Rotator\"]\n"
    )
}

/// What an assistant reads to find the project's MCP server. Claude Code picks this up
/// from the project directory on its own; Claude Desktop and Cursor take the same
/// `mcpServers` entry in their own configuration, with the project's path in place of `.`.
const MCP_CONFIG: &str = r#"{
  "mcpServers": {
    "ackee": {
      "command": "ackee",
      "args": ["mcp", "."]
    }
  }
}
"#;

const RUST_CARGO: &str = r#"[package]
name = "{name}"
version = "0.1.0"
# Ackee gameplay modules require Rust edition 2024 or newer.
edition = "2024"
rust-version = "1.96"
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

const GRAPH_ROTATOR: &str = r#"// An Ackee gameplay component written as a graph. Edit it while the game runs and the game
// reloads it.
(
    version: 1,
    kind: Component,
    variables: [
        (name: "degrees_per_second", type: "f32", default: Some(45.0)),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay", pos: (0.0, 0.0)),
                (id: 2, key: "native.log", pos: (240.0, 0.0), pins: {"message": "Rotator started"}),
                (id: 3, key: "event.Tick", pos: (0.0, 200.0)),
                (id: 4, key: "native.set_rotation", pos: (960.0, 200.0)),
                (id: 5, key: "math.Multiply.quat", pos: (720.0, 320.0)),
                (id: 6, key: "math.RotationY.quat", pos: (560.0, 320.0)),
                (id: 7, key: "math.Multiply.f32", pos: (400.0, 320.0)),
                (id: 8, key: "math.ToRadians.f32", pos: (240.0, 320.0)),
                (id: 9, key: "self.get.degrees_per_second", pos: (0.0, 320.0)),
                (id: 10, key: "native.rotation", pos: (560.0, 440.0)),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (3, "then"), to: (4, "exec")),
                (from: (9, "Value"), to: (8, "Value")),
                (from: (8, "Result"), to: (7, "A")),
                (from: (3, "DeltaSeconds"), to: (7, "B")),
                (from: (7, "Result"), to: (6, "Angle")),
                (from: (6, "Result"), to: (5, "A")),
                (from: (10, "Result"), to: (5, "B")),
                (from: (5, "Result"), to: (4, "rotation")),
            ],
        ),
    ],
)
"#;
