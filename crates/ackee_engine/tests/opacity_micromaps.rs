//! Cooking opacity micromaps (Phase 28h): a model with a masked material comes out of the cook
//! with a `<model>.omm` side-car beside it, baked from the textures as they were cooked, and
//! cached between cooks by everything the bake reads; a model with none gets none.

mod support;

use std::path::Path;

use ackee_asset::{
    AlphaMode, ImageData, MaterialData, MeshData, ModelData, Primitive, TextureData, TextureRef,
};
use ackee_engine::cook::{CookKind, CookOptions, CookReport, cook_to_file};
use ackee_engine::vfs;

const LEVEL: &str = r#"(entities: [
    (name: Some("Leaves"), mesh: Some(Gltf("models/leaves.glb"))),
    (name: Some("Crate"), transform: (translation: (4.0, 0.0, 0.0)), mesh: Some(Gltf("models/crate.glb"))),
])"#;

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// A card with a leaf's alpha, 256 texels square, and the material that cuts it out.
fn leaves(alpha_mode: AlphaMode) -> ModelData {
    let mut rgba8 = Vec::new();
    for y in 0..256u32 {
        for x in 0..256u32 {
            let (dx, dy) = (x as f32 - 128.0, y as f32 - 128.0);
            let r = (dx * dx + dy * dy).sqrt() / 128.0;
            let alpha = ((0.8 - r) * 1024.0).clamp(0.0, 255.0) as u8;
            rgba8.extend_from_slice(&[50, 130, 40, alpha]);
        }
    }
    ModelData {
        primitives: vec![Primitive::new(MeshData::plane(1.0, 1.0), Some(0), IDENTITY)],
        materials: vec![MaterialData {
            alpha_mode,
            alpha_cutoff: 0.5,
            base_color_texture: Some(TextureRef {
                image: 0,
                uv_set: 0,
            }),
            double_sided: true,
            ..Default::default()
        }],
        images: vec![TextureData::Image(ImageData {
            width: 256,
            height: 256,
            rgba8,
        })],
        ..Default::default()
    }
}

fn assets(scratch: &Path) -> std::path::PathBuf {
    let assets = scratch.join("assets");
    std::fs::create_dir_all(assets.join("models")).unwrap();
    std::fs::write(
        assets.join("models/leaves.glb"),
        ackee_asset::export_glb(&leaves(AlphaMode::Mask)),
    )
    .unwrap();
    std::fs::write(
        assets.join("models/crate.glb"),
        ackee_asset::export_glb(&leaves(AlphaMode::Opaque)),
    )
    .unwrap();
    std::fs::write(assets.join("level.ron"), LEVEL).unwrap();
    assets
}

fn cook(assets: &Path, pack: &Path, cache: Option<&Path>, compress: bool) -> CookReport {
    cook_to_file(
        &CookOptions {
            root: assets.to_owned(),
            scene: Some(assets.join("level.ron")),
            input: None,
            compress_textures: compress,
            cache: cache.map(Path::to_owned),
            ..Default::default()
        },
        pack,
    )
    .unwrap()
}

#[test]
fn a_masked_model_is_cooked_with_its_micromaps() {
    let scratch = support::scratch("opacity_micromaps", "cook");
    let assets = assets(&scratch);
    let pack = scratch.join("game.ackpak");
    let report = cook(&assets, &pack, None, true);
    assert_eq!(report.count(CookKind::Model), 2);
    assert_eq!(
        report.count(CookKind::OpacityMicromap),
        1,
        "the masked model alone"
    );

    let mounted = scratch.join("mounted");
    vfs::mount(&mounted, vfs::Pack::open(&pack).unwrap());
    let bytes = vfs::read(mounted.join("models/leaves.glb.omm")).expect("the side-car");
    let file = ackee_geometry::micromap::decode(&bytes).expect("a side-car that decodes");
    assert!(file.is_current());
    assert_eq!(file.primitives.len(), 1);
    // Baked from the cooked model: the side-car is valid for the model the pack holds.
    let model =
        ackee_asset::cooked::decode_model(&vfs::read(mounted.join("models/leaves.glb")).unwrap())
            .expect("a cooked model");
    assert!(ackee_asset::micromap::still_valid(&file, &model, 0));
    assert!(vfs::read(mounted.join("models/crate.glb.omm")).is_err());
}

/// The cache is transparent: a cook that reads the side-car back gives the pack a cook that
/// baked it gives, byte for byte; and two cooks without one agree.
#[test]
fn the_micromap_cache_gives_back_what_a_bake_would() {
    let scratch = support::scratch("opacity_micromaps", "cache");
    let assets = assets(&scratch);
    let cache = scratch.join("cache");
    let cold = scratch.join("cold.ackpak");
    cook(&assets, &cold, Some(&cache), false);
    let cached = std::fs::read_dir(&cache)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "omm"))
        .count();
    assert_eq!(cached, 1, "one side-car in the cache");
    let warm = scratch.join("warm.ackpak");
    cook(&assets, &warm, Some(&cache), false);
    assert_eq!(std::fs::read(&cold).unwrap(), std::fs::read(&warm).unwrap());
    let once = scratch.join("once.ackpak");
    cook(&assets, &once, None, false);
    assert_eq!(std::fs::read(&cold).unwrap(), std::fs::read(&once).unwrap());
}

/// A loose run has no pack, so the micromaps are baked when the model loads and attached to its
/// mesh; a frame that traces then traces the masked mesh through them.
#[test]
fn a_loose_masked_model_traces_through_micromaps_baked_at_load() {
    use ackee_engine::game::{attach_opacity_micromaps, spawn_scene};
    use ackee_engine::prelude::*;
    use ackee_engine::render::{
        PostSettings, ReflectionMode, Reflections, RenderError, allow_opacity_micromaps,
    };
    use ackee_engine::scene::format::SceneFile;

    allow_opacity_micromaps(true);
    let made = pollster::block_on(Renderer::headless(96, 64));
    allow_opacity_micromaps(false);
    let renderer = match made {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    if !renderer.caps().opacity_micromaps {
        eprintln!(
            "skipping: {}",
            renderer
                .why_no_opacity_micromaps()
                .unwrap_or("no micromaps")
        );
        return;
    }
    let scratch = support::scratch("opacity_micromaps", "loose");
    let assets = assets(&scratch);
    let file = SceneFile::parse(LEVEL, &assets.join("level.ron")).unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    spawn_scene(&mut world, &file, &assets).unwrap();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 2.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    // After the scene, whose environment sets the post settings.
    world
        .resource_mut::<Renderer>()
        .unwrap()
        .set_post_settings(PostSettings {
            reflections: Some(Reflections {
                mode: ReflectionMode::RayTraced,
                ..Default::default()
            }),
            ..Default::default()
        });
    attach_opacity_micromaps(&mut world);
    // The micromap the attachment queued reaches the frame with the next one.
    for _ in 0..3 {
        world.resource_scope::<Renderer, _>(|world, renderer| {
            renderer.render_world(world).unwrap();
        });
    }
    let stats = world.resource::<Renderer>().unwrap().stats();
    eprintln!(
        "{} ray instances, micromaps {:?}",
        stats.ray_instances, stats.opacity_micromaps
    );
    assert_eq!(
        stats.opacity_micromaps.meshes, 1,
        "the masked card traces through its micromap"
    );
}

/// The cook with the micromaps baked with the GPU looking at the texels (Phase 57g), with
/// `--verify`: the GPU's bake held to the CPU's byte for byte, and the pack the CPU's cook
/// gives. Skipped with a message where there is no GPU, unless `ACKEE_REQUIRE_GPU=1`.
#[test]
fn a_cook_on_the_gpu_with_verify_gives_the_cpus_pack() {
    if let Err(reason) = ackee_gpu_jobs::GpuJobs::new_allowing_software() {
        if std::env::var_os("ACKEE_REQUIRE_GPU").is_some_and(|v| v == "1") {
            panic!("ACKEE_REQUIRE_GPU=1, but there is no GPU for the tools: {reason}");
        }
        eprintln!("skipped: no GPU for the tools ({reason})");
        return;
    }
    let scratch = support::scratch("opacity_micromaps", "gpu");
    let assets = assets(&scratch);
    let cpu = scratch.join("cpu.ackpak");
    let options = |device, verify| CookOptions {
        root: assets.to_owned(),
        scene: Some(assets.join("level.ron")),
        input: None,
        compress_textures: false,
        tool_device: device,
        verify_gpu: verify,
        ..Default::default()
    };
    cook_to_file(&options(ackee_gpu_jobs::ToolDevice::Cpu, false), &cpu).unwrap();
    let verified = scratch.join("verified.ackpak");
    cook_to_file(&options(ackee_gpu_jobs::ToolDevice::Gpu, true), &verified).unwrap();
    assert_eq!(
        std::fs::read(&cpu).unwrap(),
        std::fs::read(&verified).unwrap()
    );
    let gpu = scratch.join("gpu.ackpak");
    cook_to_file(&options(ackee_gpu_jobs::ToolDevice::Gpu, false), &gpu).unwrap();
    assert_eq!(
        std::fs::read(&cpu).unwrap(),
        std::fs::read(&gpu).unwrap(),
        "the GPU's micromaps are the CPU's bytes"
    );
}
