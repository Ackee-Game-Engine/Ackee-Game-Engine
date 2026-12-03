//! Pipelines warmed before play (Phase 100A13): a level's first frames build no pipeline once
//! the pipelines a test run recorded are built at load.
//!
//! The Downlevel tier -- the mobile tier -- builds its morph pipelines the first frame a
//! morphing mesh is drawn. Skips (passes with a message) when no GPU adapter is available,
//! unless `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{MeshData, MorphTarget};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, MaterialDesc, MaterialTemplate, MeshRenderer, MorphWeights, PipelineWarmList,
    RenderError, Renderer, Tier,
};
use ackee_scene::Transform;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn downlevel_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(96, 96)) {
        Ok(mut renderer) => match renderer.set_tier(Tier::Downlevel) {
            Ok(()) => Some(renderer),
            Err(message) => {
                eprintln!("skipping: {message}");
                None
            }
        },
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

fn morphing_cube() -> MeshData {
    let mut mesh = MeshData::cube(0.5);
    let deltas: Vec<[f32; 3]> = mesh
        .positions
        .iter()
        .map(|p| {
            if p[0] > 0.0 {
                [0.4, 0.0, 0.0]
            } else {
                [0.0; 3]
            }
        })
        .collect();
    mesh.morph_targets
        .push(MorphTarget::from_dense("stretch", &deltas, None, None));
    mesh
}

/// The level: a camera, a lit morphing cube that casts onto a floor, and the sun.
fn level(renderer: &mut Renderer) -> World {
    let mesh = renderer.upload_mesh_with_morphs(&morphing_cube(), &["stretch".to_owned()]);
    let floor = renderer.upload_mesh(&MeshData::cube(2.0));
    let material = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Lit,
        base_color: [0.8, 0.6, 0.4, 1.0],
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_translation(Vec3::new(0.0, 1.5, -4.0)).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer { mesh, material },
        MorphWeights { weights: vec![0.7] },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, -2.6, 0.0),
        MeshRenderer {
            mesh: floor,
            material,
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_at(Vec3::new(-0.3, -1.0, 0.2), Vec3::Y),
        ackee_render::DirectionalLight::default(),
    ));
    world
}

#[test]
fn a_warmed_level_builds_no_pipelines_in_its_first_frames() {
    let _lock = gpu_lock();
    // The test run: the first frame builds the morph pipelines, and the list records them.
    let Some(mut recording) = downlevel_renderer() else {
        return;
    };
    let world = level(&mut recording);
    recording.mark_loaded();
    for _ in 0..3 {
        recording.render_world(&world).unwrap();
    }
    let built = recording.pipelines_built_since_load();
    assert!(
        built > 0,
        "a downlevel morphing mesh builds its pipelines in its first frame"
    );
    let list = recording.pipeline_warm_list();
    assert!(!list.is_empty());
    let first = recording.read_pixels().unwrap();
    drop(recording);

    // Saved and loaded as the file beside the scene is.
    let text = ron::to_string(&list).unwrap();
    let list: PipelineWarmList = ron::from_str(&text).unwrap();

    // The next run warms them at load: no pipeline is built in play, and the frame is the same.
    let mut warmed = downlevel_renderer().expect("an adapter, as a moment ago");
    let world = level(&mut warmed);
    assert_eq!(warmed.warm_pipelines(&list), built as usize);
    warmed.mark_loaded();
    for _ in 0..3 {
        warmed.render_world(&world).unwrap();
    }
    assert_eq!(
        warmed.pipelines_built_since_load(),
        0,
        "the warm list {list:?} left a pipeline to build in play"
    );
    assert_eq!(warmed.read_pixels().unwrap().rgba8, first.rgba8);
    // Warming again builds nothing.
    assert_eq!(warmed.warm_pipelines(&list), 0);
}
