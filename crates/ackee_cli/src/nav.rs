//! `ackee nav`: baking a scene's navigation to `<scene>.nav`, and saying what a baked file
//! holds and whether it is still current (Phase 27).
//!
//! The scene is spawned into a world of its own and its input collected there, the way the
//! player and the cook do it, so the file written here is the one they would write.

use std::path::{Path, PathBuf};

use ackee_engine::ecs::World;
use ackee_engine::nav::{AgentNav, NavData};
use ackee_engine::navigation::{
    DeferNavigation, agent_types, bake_settings, collect_input, nav_file_for,
};
use ackee_engine::scene::format::SceneFile;

/// What a bake reads: the collected input, the settings and the agent types.
type Collected = (
    ackee_engine::nav::NavInput,
    ackee_engine::nav::BakeSettings,
    Vec<ackee_engine::nav::AgentType>,
);

/// Spawns `scene` (without building its navigation) and collects its input.
fn collect(scene: &Path) -> Result<Collected, String> {
    let file = SceneFile::load(scene).map_err(|e| e.to_string())?;
    let desc = file.environment.navigation.clone().ok_or_else(|| {
        format!(
            "`{}` has no navigation section (environment.navigation)",
            scene.display()
        )
    })?;
    let root = scene.parent().unwrap_or(Path::new("."));
    let mut world = World::new();
    world.insert_resource(DeferNavigation);
    ackee_engine::game::spawn_scene(&mut world, &file, root)?;
    let input = collect_input(&mut world, &desc);
    let settings = bake_settings(&desc, &input);
    Ok((input, settings, agent_types(&desc)))
}

fn describe(data: &NavData) {
    for (agent, nav) in data.agents.iter().zip(&data.navs) {
        match nav {
            AgentNav::Walk(mesh) => println!(
                "  {}: {} polygons in {} tiles, {} links",
                agent.name,
                mesh.poly_count(),
                mesh.tiles.len(),
                mesh.links.len()
            ),
            AgentNav::Fly(grid) => println!(
                "  {} (flies): a {} x {} x {} grid of {} m cells",
                agent.name, grid.dims.x, grid.dims.y, grid.dims.z, grid.cell
            ),
        }
    }
}

/// `ackee nav bake|info [project-dir] [--scene level.ron] [--gpu|--cpu] [--verify]`. A bake
/// runs on `device` (Phase 57e: the GPU rasterizes and filters, to the CPU's bytes; `auto`
/// keeps the CPU), and `verify` bakes on both and fails on any byte of difference.
pub fn cmd_nav(
    scene: PathBuf,
    action: &str,
    device: ackee_gpu_jobs::ToolDevice,
    verify: bool,
) -> Result<(), String> {
    match action {
        "bake" => {
            let started = std::time::Instant::now();
            let (input, settings, agents) = collect(&scene)?;
            let collected = started.elapsed();
            let baking = std::time::Instant::now();
            let (mut data, ran) =
                ackee_engine::nav::gpu::bake_on(&input, &settings, &agents, device, verify)?;
            let baked = baking.elapsed();
            let bytes = ackee_engine::nav::format::write(&data);
            let out = nav_file_for(&scene);
            std::fs::write(&out, &bytes)
                .map_err(|e| format!("cannot write `{}`: {e}", out.display()))?;
            data.connect(&input);
            let on = match (&ran, verify) {
                (ackee_gpu_jobs::Ran::Gpu, true) => "on the GPU and the CPU, the same bytes",
                (ackee_gpu_jobs::Ran::Gpu, false) => "rasterized and filtered on the GPU",
                (ackee_gpu_jobs::Ran::Cpu { .. }, _) => "on the CPU",
            };
            println!(
                "baked {} ({} bytes, input {:016x}) in {:.2} s: the scene read in {:.1} ms, \
                 the bake {:.1} ms {on}",
                out.display(),
                bytes.len(),
                data.input_hash,
                started.elapsed().as_secs_f64(),
                collected.as_secs_f64() * 1000.0,
                baked.as_secs_f64() * 1000.0,
            );
            if let ackee_gpu_jobs::Ran::Cpu {
                reason: Some(reason),
            } = &ran
            {
                println!("  (not on the GPU: {reason})");
            }
            describe(&data);
            Ok(())
        }
        "info" => {
            let file = nav_file_for(&scene);
            let bytes = std::fs::read(&file)
                .map_err(|e| format!("cannot read `{}`: {e}", file.display()))?;
            let mut data = ackee_engine::nav::format::read(&bytes)?;
            let (input, settings, agents) = collect(&scene)?;
            let current = ackee_engine::nav::input_hash(&input, &settings, &agents);
            data.connect(&input);
            println!(
                "{}: format {}, {} bytes, input {:016x} ({})",
                file.display(),
                ackee_engine::nav::FORMAT_VERSION,
                bytes.len(),
                data.input_hash,
                if current == data.input_hash {
                    "current"
                } else {
                    "stale: the scene has changed since; the player will bake at load"
                }
            );
            describe(&data);
            Ok(())
        }
        other => Err(format!(
            "unknown `ackee nav` action `{other}`: bake or info"
        )),
    }
}
