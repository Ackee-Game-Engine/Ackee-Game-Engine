//! The geometry arena past the WebGPU-class buffer (ADR 0065, "Large arenas"): a scene of more
//! than 256 MiB of static geometry loads and draws, and a device whose arena is full keeps
//! drawing the meshes past its ceiling from their own buffers instead of failing.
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
    assert_eq!(
        balls_drawn(&image, meshes.len()),
        meshes.len(),
        "every ball is drawn, the ones past the ceiling from their own buffers"
    );
    // And the next frame, with the arena as it is, is the same frame.
    renderer.render_world(&world).unwrap();
    assert!(renderer.read_pixels().unwrap().rgba8 == image.rgba8);
}
