//! `ackee pcg`: point graphs (Phase 79) from the command line.

use std::path::Path;

use ackee_engine::pcg::{Op, Plane, Run, cells_in, graph::catalog, hash_cells};
use ackee_gpu_jobs::ToolDevice;

pub const USAGE: &str = "\
ackee pcg <action> ...
    ackee pcg nodes
        Every node a point graph can use, with its default settings.
    ackee pcg check <graph.pcg.ron>
        Reads a graph and what it names (subgraphs, splines, meshes) and checks it.
    ackee pcg run <graph.pcg.ron> --area x0,z0,x1,z1 [--seed N] [--ground H] [--gpu|--cpu]
                  [--verify] [--out <file>]
        Runs a graph over the cells covering an area (world metres) on level ground at
        height H (0 by default) and prints what it placed and the hash of its bytes, which
        is the same on every machine. --gpu runs the point-wise nodes on the GPU, the CPU's
        bytes (the CPU is the default); --verify runs both and fails on any byte of
        difference. --out writes every instance, one a line.";

fn area(text: &str) -> Result<[f32; 4], String> {
    let values: Vec<f32> = text
        .split(',')
        .map(|v| v.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|e| format!("--area wants x0,z0,x1,z1: {e}"))?;
    match values.as_slice() {
        [x0, z0, x1, z1] if x1 > x0 && z1 > z0 => Ok([*x0, *z0, *x1, *z1]),
        _ => Err("--area wants x0,z0,x1,z1 with x1 > x0 and z1 > z0".into()),
    }
}

pub fn cmd_pcg(
    action: &str,
    positional: &[String],
    options: &[(String, Option<String>)],
) -> Result<(), String> {
    let value = |name: &str| {
        options
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .and_then(|(_, v)| v.as_deref())
    };
    let has = |name: &str| options.iter().any(|(n, _)| n == name);
    match action {
        "nodes" => {
            for (op, about) in catalog() {
                let gpu = if op.on_gpu() { " (GPU)" } else { "" };
                println!("{}{gpu}: {about}\n    {}", op.kind(), op.to_ron());
            }
            Ok(())
        }
        "check" | "run" => {
            let [graph_path] = positional else {
                return Err(format!("expected one graph file\n\n{USAGE}"));
            };
            let (graph, library) = ackee_engine::pcg::load(Path::new(graph_path))?;
            if action == "check" {
                let gpu = graph.nodes.iter().filter(|n| n.op.on_gpu()).count();
                let spawns = graph
                    .nodes
                    .iter()
                    .filter(|n| matches!(n.op, Op::Spawn { .. }))
                    .count();
                println!(
                    "{graph_path}: {} nodes ({gpu} on the GPU, {spawns} spawning), cells of {} m, {} subgraphs, {} splines, {} meshes",
                    graph.nodes.len(),
                    graph.cell,
                    library.graphs.len(),
                    library.splines.len(),
                    library.meshes.len()
                );
                return Ok(());
            }
            let area = area(value("--area").ok_or("pcg run needs --area x0,z0,x1,z1")?)?;
            let seed = match value("--seed") {
                Some(s) => s.parse::<u32>().map_err(|e| format!("--seed: {e}"))?,
                None => graph.seed,
            };
            let height = match value("--ground") {
                Some(h) => h.parse::<f32>().map_err(|e| format!("--ground: {e}"))?,
                None => 0.0,
            };
            let device = match (has("--gpu"), has("--cpu")) {
                (true, true) => {
                    return Err("--gpu and --cpu ask for different devices; pass one".into());
                }
                (true, _) => ToolDevice::Gpu,
                (_, true) => ToolDevice::Cpu,
                _ => ToolDevice::Auto,
            };
            let ground = Plane(height);
            let run = Run {
                graph: &graph,
                seed,
                ground: &ground,
                library: &library,
                bounds: Some([[area[0], f32::MIN, area[1]], [area[2], f32::MAX, area[3]]]),
            };
            let cells = cells_in(graph.cell, area);
            let started = std::time::Instant::now();
            let (output, ran) = run.cells_on(device, has("--verify"), &cells)?;
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            let instances: usize = output.iter().map(|c| c.instances.len()).sum();
            let on = match &ran {
                ackee_gpu_jobs::Ran::Gpu => "the GPU".to_string(),
                ackee_gpu_jobs::Ran::Cpu { reason: None } => "the CPU".to_string(),
                ackee_gpu_jobs::Ran::Cpu { reason: Some(r) } => format!("the CPU ({r})"),
            };
            println!(
                "{instances} instances in {} cells, seed {seed}, hash {:#018x}, on {on}{} in {ms:.1} ms ({:.0} fps)",
                cells.len(),
                hash_cells(&output),
                if has("--verify") {
                    ", verified against the CPU"
                } else {
                    ""
                },
                1000.0 / ms.max(1e-3)
            );
            if let Some(out) = value("--out") {
                let mut text = String::new();
                for cell in &output {
                    for i in &cell.instances {
                        text.push_str(&format!(
                            "{:016x} {} {} {} {} {} {} {} {}\n",
                            i.key,
                            i.place.path(),
                            i.position[0],
                            i.position[1],
                            i.position[2],
                            i.yaw,
                            i.tilt,
                            i.lean,
                            i.scale
                        ));
                    }
                }
                std::fs::write(out, text).map_err(|e| format!("cannot write `{out}`: {e}"))?;
            }
            Ok(())
        }
        other => Err(format!("unknown pcg action `{other}`\n\n{USAGE}")),
    }
}
