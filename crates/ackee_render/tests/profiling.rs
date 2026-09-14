//! GPU timings per render pass in the profiler.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set, and when the adapter has no timestamp queries.

use ackee_asset::MeshData;
use ackee_core::math::Vec3;
use ackee_core::profile;
use ackee_ecs::World;
use ackee_render::{Camera, DirectionalLight, MaterialDesc, MeshRenderer, RenderError, Renderer};
use ackee_scene::Transform;

fn headless_renderer(width: u32, height: u32) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(width, height)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

#[test]
fn render_passes_get_gpu_timings_in_the_profiler() {
    let Some(mut renderer) = headless_renderer(128, 96) else {
        return;
    };
    if !renderer.gpu_timing_supported() {
        eprintln!("skipping: the adapter has no timestamp queries inside encoders");
        return;
    }
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 2.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.5), Vec3::Y),
        DirectionalLight::default(),
    ));
    let mesh = renderer.upload_mesh(&MeshData::cube(1.0));
    let material = renderer.create_material(MaterialDesc::default());
    world.spawn_bundle((Transform::default(), MeshRenderer { mesh, material }));

    // Without the profiler, frames stay untimed.
    renderer.render_world(&world).unwrap();

    profile::set_enabled(true);
    profile::clear();
    for frame in 0..6 {
        profile::begin_frame(frame);
        renderer.render_world(&world).unwrap();
        // Reading the frame back waits for the GPU, so the next frame collects the timings.
        renderer.read_pixels().unwrap();
        profile::end_frame();
    }
    let frames = profile::frames();
    profile::set_enabled(false);

    let gpu_scopes: Vec<_> = frames
        .iter()
        .flat_map(|f| f.scopes.iter().filter(|s| s.thread == profile::GPU_THREAD))
        .collect();
    assert!(
        !gpu_scopes.is_empty(),
        "no GPU timings reached the profiler"
    );
    let names: Vec<&str> = gpu_scopes.iter().map(|s| s.name.as_ref()).collect();
    for pass in [
        "GPU shadow cascades",
        "GPU forward pass",
        "GPU post-processing",
    ] {
        assert!(names.contains(&pass), "{pass} missing from {names:?}");
    }
    let forward = gpu_scopes
        .iter()
        .find(|s| s.name == "GPU forward pass")
        .unwrap();
    assert!(forward.duration.as_nanos() > 0);
    // GPU scopes are attached to the frame that was rendered, not the one that read them.
    let first_timed = frames
        .iter()
        .find(|f| f.scopes.iter().any(|s| s.thread == profile::GPU_THREAD))
        .unwrap();
    assert!(first_timed.index <= 1, "frame {}", first_timed.index);
    let trace = profile::chrome_trace_json(&frames);
    assert!(trace.contains("GPU forward pass"));
}

#[test]
fn pipeline_caches_persist_between_renderers() {
    let dir = std::env::temp_dir().join(format!("ackee-pipeline-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    ackee_render::set_pipeline_cache_directory(Some(dir.clone()));
    let Some(renderer) = headless_renderer(64, 64) else {
        ackee_render::set_pipeline_cache_directory(None);
        return;
    };
    if renderer.pipeline_cache_state().is_none() {
        eprintln!("skipping: the adapter has no pipeline cache (Vulkan only)");
        ackee_render::set_pipeline_cache_directory(None);
        return;
    }
    assert_eq!(
        renderer.pipeline_cache_state(),
        Some(false),
        "nothing saved yet"
    );
    drop(renderer);
    let files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
    assert_eq!(files.len(), 1, "one cache file for the adapter");
    assert!(files[0].metadata().unwrap().len() > 0);

    let again = headless_renderer(64, 64).unwrap();
    ackee_render::set_pipeline_cache_directory(None);
    assert_eq!(
        again.pipeline_cache_state(),
        Some(true),
        "started from the saved cache"
    );
    again.save_pipeline_cache().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
