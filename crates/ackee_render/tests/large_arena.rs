//! The geometry arena past the WebGPU-class buffer (ADR 0065, "Large arenas"): a scene of more
//! than 256 MiB of static geometry loads and draws, and a device whose arena is full keeps
//! drawing the meshes past its ceiling from their own buffers instead of failing.
//!
//! Phase 33a: the arena is every mesh's only copy. No mesh keeps buffers of its own, the ones
//! past the ceiling are given theirs by the frame (the overflow), and a renderer switched to the
//! Downlevel tier draws from the arena too.
//!
//! The Full tier's (the Downlevel tier has no arena). Skips (passes with a message) when no GPU
//! adapter is available, unless `ACKEE_REQUIRE_GPU=1` is set; `WGPU_BACKEND=dx12` runs it on
//! Direct3D 12.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, MaterialDesc, MaterialTemplate, MeshRenderer, RenderError, Renderer, Tier,
};
use ackee_scene::Transform;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 128;

fn full_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(SIZE, SIZE)) {
        Ok(renderer) if renderer.caps().tier != Tier::Full => {
            eprintln!("skipping: the arena is the Full tier's");
            None
        }
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A row of `count` balls of `mesh`, unlit white, across a camera's view.
fn row(renderer: &mut Renderer, meshes: &[ackee_core::Handle<ackee_render::GpuMesh>]) -> World {
    let white = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color: [1.0; 4],
        ..Default::default()
    });
    let mut world = World::new();
    let width = meshes.len() as f32 * 2.5;
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, width * 0.9).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    for (i, &mesh) in meshes.iter().enumerate() {
        world.spawn_bundle((
            Transform::from_xyz(-width / 2.0 + 1.25 + 2.5 * i as f32, 0.0, 0.0),
            MeshRenderer {
                mesh,
                material: white,
            },
        ));
    }
    world
}

/// How many of the row's balls show at their middles.
fn balls_drawn(image: &ImageData, count: usize) -> usize {
    (0..count)
        .filter(|&i| {
            let x = ((i as f32 + 0.5) / count as f32 * SIZE as f32) as u32;
            let p = image.pixel(x.min(SIZE - 1), SIZE / 2);
            u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]) > 300
        })
        .count()
}

/// Ten balls of 525,000 vertices: 294 MiB of arena vertices, past the 256 MiB buffer a device
/// at the WebGPU floor allows. The renderer asks the adapter for its own limits, so all of it
/// is placed, drawn, and nothing is left out.
#[test]
fn geometry_past_256_mib_is_placed_and_drawn() {
    let _guard = gpu_lock();
    let Some(mut renderer) = full_renderer() else {
        return;
    };
    let Some((_, limit, _)) = renderer.geometry_arena_report() else {
        eprintln!("skipping: this device has no geometry arena");
        return;
    };
    if limit < 512 << 20 {
        eprintln!(
            "skipping: this device allows only {} MiB a buffer",
            limit >> 20
        );
        return;
    }
    let ball = MeshData::sphere(1.0, 1024, 512);
    let meshes: Vec<_> = (0..10).map(|_| renderer.upload_mesh(&ball)).collect();
    drop(ball);
    let world = row(&mut renderer, &meshes);
    renderer.render_world(&world).unwrap();
    let image = renderer.read_pixels().unwrap();
    let (held, limit, unplaced) = renderer.geometry_arena_report().unwrap();
    assert!(
        held > 256 << 20,
        "the arena holds {} MiB, past the 256 MiB floor",
        held >> 20
    );
    assert!(held <= limit);
    assert_eq!(unplaced, 0, "everything fits a desktop GPU's arena");
    let memory = renderer.geometry_memory_report();
    assert_eq!(memory.mesh_buffer_bytes, 0, "the arena is the only copy");
    assert_eq!(memory.overflow_meshes, 0);
    assert!(memory.arena_bytes >= held);
    assert_eq!(
        balls_drawn(&image, meshes.len()),
        meshes.len(),
        "every ball is drawn"
    );
}

/// An arena held to 16 MiB a region, as a small device would have it: the meshes past the
/// ceiling are left out of it with a warning and drawn from their own buffers, so the frame is
/// whole and nothing panics.
#[test]
fn a_full_arena_leaves_meshes_on_their_own_buffers() {
    let _guard = gpu_lock();
    let Some(mut renderer) = full_renderer() else {
        return;
    };
    if renderer.geometry_arena_report().is_none() {
        eprintln!("skipping: this device has no geometry arena");
        return;
    }
    renderer.cap_geometry_arena(16 << 20);
    // Twelve balls of 33,000 vertices: 1.8 MiB each, 22 MiB in all.
    let ball = MeshData::sphere(1.0, 256, 128);
    let meshes: Vec<_> = (0..12).map(|_| renderer.upload_mesh(&ball)).collect();
    let world = row(&mut renderer, &meshes);
    renderer.render_world(&world).unwrap();
    let image = renderer.read_pixels().unwrap();
    let (held, limit, unplaced) = renderer.geometry_arena_report().unwrap();
    assert!(held <= limit, "{held} past {limit}");
    assert!(unplaced > 0, "some balls are past the ceiling");
    // The ones past it are in buffers the frame built them, and no mesh has any of its own.
    let memory = renderer.geometry_memory_report();
    assert_eq!(memory.overflow_meshes, unplaced, "{memory:?}");
    assert!(memory.overflow_bytes > 0);
    assert_eq!(memory.mesh_buffer_bytes, 0, "{memory:?}");
    assert_eq!(
        balls_drawn(&image, meshes.len()),
        meshes.len(),
        "every ball is drawn, the ones past the ceiling from their own buffers"
    );
    // And the next frame, with the arena as it is, is the same frame.
    renderer.render_world(&world).unwrap();
    assert!(renderer.read_pixels().unwrap().rgba8 == image.rgba8);
}

/// Phase 33a: a renderer switched to the Downlevel tier draws from the arena it keeps (the arena
/// follows the adapter, not the tier), the meshes past the ceiling from the overflow, and a mesh
/// replaced or removed takes its overflow buffers with it.
#[test]
fn the_downlevel_tier_and_hot_reload_draw_from_the_arena_and_its_overflow() {
    let _guard = gpu_lock();
    let Some(mut renderer) = full_renderer() else {
        return;
    };
    if renderer.geometry_arena_report().is_none() {
        eprintln!("skipping: this device has no geometry arena");
        return;
    }
    renderer.cap_geometry_arena(16 << 20);
    let ball = MeshData::sphere(1.0, 256, 128);
    let meshes: Vec<_> = (0..12).map(|_| renderer.upload_mesh(&ball)).collect();
    let world = row(&mut renderer, &meshes);
    renderer.render_world(&world).unwrap();
    let full = renderer.read_pixels().unwrap();
    assert_eq!(balls_drawn(&full, meshes.len()), meshes.len());
    let overflow = renderer.geometry_memory_report().overflow_meshes;
    assert!(overflow > 0, "some balls are past the ceiling");

    // Downlevel, from the same arena and overflow: every ball, and nothing of their own.
    renderer.set_tier(Tier::Downlevel).unwrap();
    renderer.render_world(&world).unwrap();
    let downlevel = renderer.read_pixels().unwrap();
    assert_eq!(
        balls_drawn(&downlevel, meshes.len()),
        meshes.len(),
        "every ball is drawn on the Downlevel tier"
    );
    assert_eq!(renderer.geometry_memory_report().mesh_buffer_bytes, 0);
    renderer.set_tier(Tier::Full).unwrap();

    // The last ball, past the ceiling, reloaded as a smaller one and then freed.
    let last = *meshes.last().unwrap();
    assert!(renderer.replace_mesh(last, &MeshData::sphere(1.0, 64, 32)));
    renderer.render_world(&world).unwrap();
    assert_eq!(
        balls_drawn(&renderer.read_pixels().unwrap(), meshes.len()),
        meshes.len(),
        "the reloaded ball is drawn"
    );
    let reloaded = renderer.geometry_memory_report();
    assert!(
        reloaded.overflow_meshes <= overflow,
        "the old overflow buffers went with the old mesh: {reloaded:?}"
    );
    assert!(renderer.remove_mesh(last));
    renderer.render_world(&world).unwrap();
    assert!(renderer.geometry_memory_report().overflow_meshes < overflow.max(1));
}
