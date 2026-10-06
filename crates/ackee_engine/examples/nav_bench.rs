//! Navigation timings for `docs/perf.md` (Phase 27): the bake of a scene's navigation, one tile
//! rebaked, and path queries for sixty agents.
//!
//! ```text
//! cargo run --release -p ackee_engine --example nav_bench -- samples/nav_tower_assets/level.ron
//! ACKEE_THREADS=1 cargo run --release -p ackee_engine --example nav_bench -- <scene.ron>...
//! ```
//!
//! Each scene is spawned into a world of its own (without building its navigation), its input
//! collected, and then: the bake of every agent type, best of five; the tile in the middle of
//! the map rebaked for every agent type (the flyer's columns round it rebuilt), best of twenty;
//! and sixty paths on the first agent type's mesh found over and over for a second, as paths a
//! millisecond: from seeded random points to points reachable from them, as an enemy's to the
//! player, and between random points anywhere, many of them cut off (a partial path searches
//! all it can reach, so that is the worst case). The file's size is the meshes' size on disk.
//!
//! `docs/perf.md`'s numbers are for Fogbound's three maps (`main_street.ron`, `mill_yard.ron`,
//! `lighthouse_point.ron`), now in Fogbound's own repository (OppositeMusical/Fogbound).

use std::path::Path;
use std::time::Instant;

use ackee_engine::ecs::World;
use ackee_engine::nav::{AgentNav, NavWorld};
use ackee_engine::navigation::{
    DeferNavigation, agent_types, area_names, bake_settings, collect_input, filters,
};
use ackee_engine::scene::format::SceneFile;

fn main() {
    let scenes: Vec<String> = std::env::args().skip(1).collect();
    if scenes.is_empty() {
        eprintln!("usage: nav_bench <scene.ron>...");
        std::process::exit(2);
    }
    println!("threads: {}", ackee_engine::core::tasks::thread_count());
    for scene_path in scenes {
        let path = Path::new(&scene_path);
        let scene = SceneFile::load(path).expect("the scene loads");
        let Some(desc) = scene.environment.navigation.clone() else {
            println!("{scene_path}: no navigation section");
            continue;
        };
        let mut world = World::new();
        world.insert_resource(DeferNavigation);
        let started = Instant::now();
        ackee_engine::game::spawn_scene(&mut world, &scene, path.parent().unwrap())
            .expect("the scene spawns");
        let spawn_ms = started.elapsed().as_secs_f64() * 1000.0;
        let started = Instant::now();
        let input = collect_input(&mut world, &desc);
        let collect_ms = started.elapsed().as_secs_f64() * 1000.0;
        let settings = bake_settings(&desc, &input);
        let agents = agent_types(&desc);

        let mut bake_ms = f64::INFINITY;
        let mut data = None;
        for _ in 0..5 {
            let started = Instant::now();
            let baked = ackee_engine::nav::bake(&input, &settings, &agents);
            bake_ms = bake_ms.min(started.elapsed().as_secs_f64() * 1000.0);
            data = Some(baked);
        }
        let mut data = data.expect("baked");
        let bytes = ackee_engine::nav::format::write(&data).len();
        let tiles = data
            .navs
            .iter()
            .find_map(|n| match n {
                AgentNav::Walk(mesh) => Some(mesh.tiles.len()),
                AgentNav::Fly(_) => None,
            })
            .unwrap_or(0);
        let polys: Vec<String> = data
            .agents
            .iter()
            .zip(&data.navs)
            .map(|(a, n)| match n {
                AgentNav::Walk(mesh) => format!("{} {}", a.name, mesh.poly_count()),
                AgentNav::Fly(g) => {
                    format!("{} {}x{}x{} cells", a.name, g.dims.x, g.dims.y, g.dims.z)
                }
            })
            .collect();

        // One tile in the middle, every agent type: a box a few centimetres across at the
        // middle of a tile (the walking types rebake the tile it is in and any whose border
        // reaches it; the flyer rebuilds its columns round it).
        let tile = settings.tile_size as f32 * settings.cell_size;
        let span = settings.bounds_max - settings.bounds_min;
        let middle_tile = ((span * 0.5) / tile).floor();
        let middle = settings.bounds_min
            + ackee_engine::core::math::Vec3::new(
                (middle_tile.x + 0.5) * tile,
                span.y * 0.5,
                (middle_tile.z + 0.5) * tile,
            );
        let half = ackee_engine::core::math::Vec3::new(0.05, span.y, 0.05);
        let mut rebake_ms = f64::INFINITY;
        let mut rebaked = 0;
        for version in 1..=20 {
            let started = Instant::now();
            rebaked = data.rebake(&input, middle - half, middle + half, version);
            rebake_ms = rebake_ms.min(started.elapsed().as_secs_f64() * 1000.0);
        }

        // Sixty agents' paths for a second: from seeded random points to points reachable
        // from them (as an enemy's to the player), and between random points anywhere (many of
        // them cut off, the worst case: a partial path searches all it can reach).
        let nav = NavWorld::new(data, filters(&desc), area_names(&desc));
        let frac = |s: u64, k: u64| {
            ((s.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (k * 20)) & 0xfffff) as f32 / 1_048_576.0
        };
        let mut anywhere = Vec::new();
        let mut reachable = Vec::new();
        let mut seed = 1u64;
        while (anywhere.len() < 120 || reachable.len() < 120) && seed < 20_000 {
            let guess = settings.bounds_min
                + ackee_engine::core::math::Vec3::new(
                    span.x * frac(seed, 0),
                    span.y * 0.3,
                    span.z * frac(seed, 1),
                );
            if let Some(p) = nav.random_point(0, guess, 8.0, seed) {
                if anywhere.len() < 120 {
                    anywhere.push(p);
                }
                if reachable.len() < 120
                    && let Some(q) = nav.random_point(0, p, 80.0, seed ^ 0x5eed)
                {
                    reachable.push(p);
                    reachable.push(q);
                }
            }
            seed += 1;
        }
        let time_paths = |points: &[ackee_engine::core::math::Vec3]| {
            let mut queries = 0u64;
            let mut complete = 0u64;
            let started = Instant::now();
            while started.elapsed().as_secs_f64() < 1.0 && points.len() >= 2 {
                for i in 0..60.min(points.len() / 2) {
                    if let Some(path) = nav.find_path(0, points[2 * i], points[2 * i + 1]) {
                        complete += u64::from(!path.partial);
                    }
                    queries += 1;
                }
            }
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            (
                queries as f64 / ms,
                ms / queries.max(1) as f64 * 60.0,
                100.0 * complete as f64 / queries.max(1) as f64,
            )
        };
        let (reach_rate, reach_sixty, reach_complete) = time_paths(&reachable);
        let (any_rate, any_sixty, any_complete) = time_paths(&anywhere);
        println!(
            "{scene_path}: spawn {spawn_ms:.0} ms, collect {collect_ms:.1} ms ({} triangles), bake {bake_ms:.1} ms ({} agent types, {tiles} tiles each: {}), file {:.0} KiB; one tile rebaked for every agent type: {rebake_ms:.2} ms ({rebaked} tiles); reachable goals: {reach_rate:.0} paths a millisecond ({reach_sixty:.3} ms for sixty, {reach_complete:.0}% complete); goals anywhere: {any_rate:.0} a millisecond ({any_sixty:.2} ms for sixty, {any_complete:.0}% complete)",
            input.triangles.len(),
            agents.len(),
            polys.join(", "),
            bytes as f64 / 1024.0,
        );
    }
}
