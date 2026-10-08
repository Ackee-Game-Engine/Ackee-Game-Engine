//! Which instructions follow which in the graph samples' bytecode: the measurement Phase 38e's
//! superinstructions were chosen from. `cargo run -p ackee_script_host --example
//! instruction_pairs [graph dirs...]`.
//!
//! Every graph under the sample graph directories (and any given) is compiled against the
//! registry the engine builds, and each pair of neighbouring instructions is counted where
//! the second can only be reached from the first (it isn't a jump target, an entry or a
//! place the debugger stops), which is what fusing the two needs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ackee_ecs::World;
use ackee_graph::GraphAsset;
use ackee_graph::compile::Instr;
use ackee_script_host::ScriptHost;

fn opcode(instr: &Instr) -> String {
    let text = format!("{instr:?}");
    let name = text
        .split(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap_or_default()
        .to_owned();
    match instr {
        Instr::Math { args, outs, .. } => format!("{name}/{}>{}", args.len(), outs.len()),
        _ => name,
    }
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut dirs: Vec<(String, PathBuf)> = [
        ("demo_graph", "samples/demo_graph/graphs"),
        ("reach_graph", "samples/reach_graph/graphs"),
        ("graph_interop", "samples/graph_interop_assets/graphs"),
    ]
    .into_iter()
    .map(|(name, dir)| (name.to_owned(), root.join(dir)))
    .collect();
    for (i, arg) in std::env::args().skip(1).enumerate() {
        dirs.push((format!("extra{i}"), PathBuf::from(arg)));
    }

    let mut world = World::new();
    let mut host = ScriptHost::new();
    for (name, dir) in &dirs {
        if let Err(error) = host.load_graph_module(&mut world, name, dir) {
            eprintln!("{}: {error}", dir.display());
        }
    }
    let registry = host.graph_registry(&world);

    let mut singles: BTreeMap<String, u64> = BTreeMap::new();
    let mut pairs: BTreeMap<(String, String), u64> = BTreeMap::new();
    let mut graphs = 0;
    for (_, dir) in &dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        files.sort();
        for path in files {
            if !path
                .to_string_lossy()
                .ends_with(ackee_graph::GRAPH_EXTENSION)
            {
                continue;
            }
            let Ok(asset) = GraphAsset::load(&path) else {
                continue;
            };
            let Some(compiled) = ackee_graph::compile(&asset, &registry).graph else {
                eprintln!("{} doesn't compile", path.display());
                continue;
            };
            graphs += 1;
            for body in &compiled.bodies {
                let landings: BTreeSet<u32> = ackee_graph::compile::landings(&compiled, body);
                for (i, instr) in body.code.iter().enumerate() {
                    *singles.entry(opcode(instr)).or_default() += 1;
                    if let Some(next) = body.code.get(i + 1)
                        && !landings.contains(&(i as u32 + 1))
                    {
                        *pairs.entry((opcode(instr), opcode(next))).or_default() += 1;
                    }
                }
            }
        }
    }

    println!("{graphs} graphs");
    let mut singles: Vec<_> = singles.into_iter().collect();
    singles.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    println!("\ninstructions:");
    for (name, count) in singles.iter().take(15) {
        println!("{count:6}  {name}");
    }
    let mut pairs: Vec<_> = pairs.into_iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    println!("\nfusable pairs:");
    for ((a, b), count) in pairs.iter().take(20) {
        println!("{count:6}  {a} -> {b}");
    }
}
