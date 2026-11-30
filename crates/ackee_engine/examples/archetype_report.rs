//! How a real scene lays out in the ECS: its archetypes and how many rows each holds, after a
//! number of frames (Phase 26's baseline, from the Bevy review). It is the evidence for what a
//! query's cost depends on: how many archetypes it matches, and how full they are.
//!
//! ```text
//! cargo build --release -p lights_rust
//! cargo run --release -p ackee_engine --example archetype_report -- \
//!     --assets samples/lights_assets --module target/release/lights_rust.dll [--frames 120]
//! ```
//!
//! `--scene` names the scene inside the asset directory (`level.ron` by default); `--module`
//! may be given more than once.

use std::path::PathBuf;

use ackee_engine::App;
use ackee_engine::game::{GameAssets, GamePlugin};

struct Options {
    assets: PathBuf,
    scene: String,
    modules: Vec<PathBuf>,
    frames: u64,
}

fn options() -> Options {
    let mut options = Options {
        assets: PathBuf::new(),
        scene: "level.ron".into(),
        modules: Vec::new(),
        frames: 120,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let value = args.next().unwrap_or_default();
        match arg.as_str() {
            "--assets" => options.assets = PathBuf::from(value),
            "--scene" => options.scene = value,
            "--module" => options.modules.push(PathBuf::from(value)),
            "--frames" => options.frames = value.parse().expect("a number of frames"),
            other => panic!("unknown option {other}"),
        }
    }
    assert!(
        !options.assets.as_os_str().is_empty(),
        "--assets names the scene's asset directory"
    );
    options
}

fn main() {
    let options = options();
    let mut app = App::new();
    for module in &options.modules {
        app.load_module(module)
            .unwrap_or_else(|e| panic!("loading {}: {e}", module.display()));
    }
    // Saves go somewhere of their own, never into the sample's directory.
    let save_dir = std::env::temp_dir().join("ackee-archetype-report");
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: options.assets.clone(),
            scene: options.assets.join(&options.scene),
            save_dir,
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let world = app
        .run_simulation(options.frames)
        .unwrap_or_else(|e| panic!("running the scene: {e}"));

    let mut rows = world.archetype_rows();
    let total: usize = rows.iter().map(|(_, n)| n).sum();
    let empty = rows.iter().filter(|(_, n)| *n == 0).count();
    let single = rows.iter().filter(|(_, n)| *n == 1).count();
    let small = rows.iter().filter(|(_, n)| (2..16).contains(n)).count();
    println!(
        "{} after {} frames: {} entities in {} archetypes ({} empty, {} with one row, {} with 2 to 15, {} with 16 or more)",
        options.assets.join(&options.scene).display(),
        options.frames,
        total,
        rows.len(),
        empty,
        single,
        small,
        rows.len() - empty - single - small,
    );
    rows.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    println!("the fullest archetypes:");
    for (components, n) in rows.iter().take(12) {
        let names: Vec<String> = components
            .iter()
            .filter_map(|&id| world.component_descriptor(id).map(|d| short(d.name())))
            .collect();
        println!("  {n:>7} rows  {}", names.join(", "));
    }
}

/// A type's name without its module path.
fn short(name: &str) -> String {
    let base = name.split('<').next().unwrap_or(name);
    let tail = base.rsplit("::").next().unwrap_or(base);
    match name.find('<') {
        Some(at) => format!("{tail}{}", &name[at..]),
        None => tail.to_owned(),
    }
}
