//! Phase 33b: the pipelines a renderer builds at start are built on the worker pool and
//! collected in their own order. A renderer built that way has the same pipelines as one built
//! on a single thread, and draws the same frames, byte for byte.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set; `WGPU_BACKEND=dx12` runs it on Direct3D 12, where it is also the test that DXC's
//! compiles may run at once (the vendored wgpu-hal's compiler pool, third_party/PATCHES.md).

use ackee_asset::MeshData;
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MaterialTemplate, MeshRenderer, RenderError, Renderer,
};
use ackee_scene::Transform;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 128;

/// A renderer whose pipelines were built on the worker pool or on this thread alone.
fn renderer(parallel: bool) -> Option<Renderer> {
    ackee_render::set_parallel_pipelines(Some(parallel));
    let made = pollster::block_on(Renderer::headless(SIZE, SIZE));
    ackee_render::set_parallel_pipelines(None);
    match made {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A row of spheres, one for each of the templates and both sidednesses, over a floor, under a
/// shadowing sun: the forward, meshlet and shadow pipelines of every kind a scene draws with.
fn scene(renderer: &mut Renderer) -> World {
    let sphere = renderer.upload_mesh(&MeshData::sphere(0.5, 32, 16));
    let floor = renderer.upload_mesh(&MeshData::cube(1.0));
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 2.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            clear_color: [0.1, 0.1, 0.2, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.4, -1.0, -0.3).normalize(), Vec3::Y),
        DirectionalLight {
            shadows: true,
            ..Default::default()
        },
    ));
    let floor_material = renderer.create_material(MaterialDesc::default());
    world.spawn_bundle((
        Transform::from_xyz(0.0, -1.0, 0.0).with_scale(Vec3::new(10.0, 0.2, 10.0)),
        MeshRenderer {
            mesh: floor,
            material: floor_material,
        },
    ));
    let templates = [
        MaterialTemplate::Lit,
        MaterialTemplate::Unlit,
        MaterialTemplate::Masked,
        MaterialTemplate::Transparent,
    ];
    for (i, (template, double_sided)) in templates
        .iter()
        .flat_map(|&template| [(template, false), (template, true)])
        .enumerate()
    {
        let material = renderer.create_material(MaterialDesc {
            template,
            double_sided,
            base_color: [0.3 + 0.08 * i as f32, 0.6, 0.9 - 0.08 * i as f32, 0.6],
            ..Default::default()
        });
        world.spawn_bundle((
            Transform::from_xyz(-3.5 + i as f32, 0.0, 0.0),
            MeshRenderer {
                mesh: sphere,
                material,
            },
        ));
    }
    world
}

#[test]
fn pipelines_built_on_the_pool_are_the_same_and_draw_the_same_frames() {
    let _guard = gpu_lock();
    let Some(mut serial) = renderer(false) else {
        return;
    };
    let Some(mut parallel) = renderer(true) else {
        return;
    };
    let pipelines = serial.scene_pipeline_report();
    assert!(
        pipelines.len() >= 30,
        "the scene builds dozens of pipelines: {pipelines:?}"
    );
    assert_eq!(
        pipelines,
        parallel.scene_pipeline_report(),
        "the same pipelines"
    );

    let serial_world = scene(&mut serial);
    let parallel_world = scene(&mut parallel);
    for frame in 0..3 {
        serial.render_world(&serial_world).unwrap();
        parallel.render_world(&parallel_world).unwrap();
        let (a, b) = (
            serial.read_pixels().unwrap(),
            parallel.read_pixels().unwrap(),
        );
        assert!(
            a.rgba8 == b.rgba8,
            "frame {frame}: the renderer built on the pool draws another picture"
        );
    }
}
