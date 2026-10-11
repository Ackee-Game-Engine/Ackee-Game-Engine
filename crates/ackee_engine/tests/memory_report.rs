//! Phase 47b: a run's memory report. On the CPU side, every scheduled system and the task
//! pool's work for it count under a subsystem's tag, so little of a frame's allocating lands in
//! `untagged`, and the tags add up to the allocator's total. On the GPU side, the allocator's
//! allocations are filed by kind and add up to its own total -- shadow maps, GI and the rest
//! among them, not only textures, geometry and targets -- and the driver's figures for the
//! process are there beside them.
//!
//! The GPU half skips without a GPU unless `ACKEE_REQUIRE_GPU=1`.

use std::path::Path;

use ackee_engine::core::memory::{self, TrackingAllocator};
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::prelude::*;
use ackee_engine::render::RenderError;

#[global_allocator]
static ALLOCATOR: TrackingAllocator = TrackingAllocator;

fn samples() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples")
}

#[test]
fn a_frames_allocations_land_under_subsystem_tags_and_the_gpus_add_up() {
    assert!(memory::is_installed());
    memory::set_enabled(true);
    let renderer = match pollster::block_on(Renderer::headless(320, 180)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping the GPU half: no adapter ({e})");
            None
        }
        Err(e) => panic!("failed to create a headless renderer: {e}"),
    };
    let has_gpu = renderer.is_some();
    let demo = samples().join("demo_assets");
    let saves = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/memory_report/saves");
    std::fs::create_dir_all(&saves).unwrap();
    let mut app = App::new();
    if let Some(renderer) = renderer {
        ackee_engine::render::insert_renderer(app.world_mut(), renderer);
    }
    app.load_graph_module("demo_graph", samples().join("demo_graph/graphs"))
        .unwrap();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: demo.clone(),
            scene: demo.join("level.ron"),
            save_dir: saves,
        },
        input_map: Some(demo.join("input.ron")),
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let mut sim = app.into_simulation().expect("the demo starts");
    // Warm up, then count what the frames themselves allocate.
    for _ in 0..5 {
        sim.step().unwrap();
    }
    let before = memory::report();
    for _ in 0..30 {
        sim.step().unwrap();
    }
    let after = memory::report();
    let made =
        |report: &memory::MemoryReport, name: &str| report.tag(name).map_or(0, |t| t.allocations);
    let total: u64 = after.tags.iter().map(|t| t.allocations).sum::<u64>()
        - before.tags.iter().map(|t| t.allocations).sum::<u64>();
    let untagged = made(&after, "untagged") - made(&before, "untagged");
    let share = untagged as f64 / total.max(1) as f64;
    let mut by_tag: Vec<(&str, u64)> = after
        .tags
        .iter()
        .map(|t| (t.name, t.allocations - made(&before, t.name)))
        .filter(|(_, n)| *n > 0)
        .collect();
    by_tag.sort_by_key(|t| std::cmp::Reverse(t.1));
    println!(
        "30 frames: {total} allocations; untagged {untagged} ({:.1} %); {by_tag:?}",
        share * 100.0
    );
    assert!(total > 0, "the frames allocated nothing");
    assert!(
        share < 0.10,
        "{:.1} % of a frame's allocations are untagged: {by_tag:?}",
        share * 100.0
    );
    assert!(
        by_tag.iter().any(|(name, _)| *name == "scripts"),
        "the graphs' work is the scripts': {by_tag:?}"
    );
    let report = memory::report();
    let sum: i64 = report.tags.iter().map(|t| t.live_bytes).sum();
    assert!((sum - report.live_bytes).abs() < 1 << 20);

    if !has_gpu {
        return;
    }
    let snapshot = ackee_engine::memory_report::capture(sim.world());
    let gpu = snapshot.gpu.expect("a renderer");
    let allocator = gpu
        .allocator
        .as_ref()
        .expect("D3D12 and Vulkan's allocator keeps a report");
    assert_eq!(
        allocator.kinds.iter().map(|k| k.bytes).sum::<u64>(),
        allocator.allocated,
        "the kinds add up to the allocator's total"
    );
    assert!(allocator.reserved >= allocator.allocated);
    for kind in &allocator.kinds {
        println!(
            "{:>20}: {:8.2} MiB in {:4} allocations {:?}",
            kind.kind,
            ackee_engine::memory_report::mib(kind.bytes),
            kind.allocations,
            kind.largest.first()
        );
    }
    // The demo's sun casts cascaded shadows; their maps are counted, as are the frame's
    // targets and the meshes, none of which the renderer's own three counts cover alone.
    for kind in ["shadows", "render targets", "geometry", "textures"] {
        assert!(
            allocator.kind(kind).is_some_and(|k| k.bytes > 0),
            "nothing counted as {kind}"
        );
    }
    assert!(
        allocator.allocated > gpu.total(),
        "the allocator sees more than the renderer's own counts"
    );
    if cfg!(windows) {
        let device = gpu.device.expect("DXGI answers on Windows");
        assert!(device.local_budget > 0);
        assert!(
            device.local_usage >= allocator.allocated / 2,
            "the driver's figure is the process's: {} against {}",
            device.local_usage,
            allocator.allocated
        );
        assert!(device.source.contains("DXGI"));
    }
    // The run's report file says the same.
    let json = snapshot_json(sim.world());
    assert!(
        json.contains("\"allocator\"") && json.contains("\"shadows\""),
        "{json}"
    );
    memory::set_enabled(false);
}

fn snapshot_json(world: &World) -> String {
    ackee_engine::memory_report::capture(world).to_json()
}
