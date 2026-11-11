//! The deferred pipeline beside the forward one (Phase 72, ADR 0069).
//!
//! Each source of the choice picks what it names, in order (the setting over the camera over
//! the project); a frame that asks for deferred and cannot take it draws forward and says why;
//! the Downlevel tier draws forward byte for byte; and a deferred frame matches the forward one
//! within D8's tolerance (SSIM at least 0.98 and a mean difference of at most 2/255 a channel)
//! on lit scenes, toon shading, decals, a non-deferrable material and an unlit one. The G-buffer
//! debug views show the G-buffer as the CPU decodes it. Skips (passes with a message) when no
//! GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_render::decals::DecalDesc;
use ackee_render::deferred::{GBufferPixel, GBufferView, ShadingModel};
use ackee_render::testing::{mean_error, ssim};
use ackee_render::{
    AmbientOcclusion, Camera, Decal, DeferredFallback, DirectionalLight, Exposure, MaterialDesc,
    MaterialTemplate, MeshRenderer, PointLight, PostSettings, RenderError, RenderPipeline,
    Renderer, SpotLight, Tier,
};
use ackee_scene::Transform;

const SIZE: u32 = 160;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A renderer on `tier` that draws linear light (no tonemapping, no bloom, a manual exposure),
/// with ambient occlusion so the forward frames draw a pre-pass too.
fn headless_renderer(tier: Tier) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(SIZE, SIZE)) {
        Ok(mut renderer) => {
            if renderer.caps().tier != tier
                && let Err(message) = renderer.set_tier(tier)
            {
                eprintln!("skipping {tier:?}: {message}");
                return None;
            }
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
                tonemapping: false,
                exposure: Exposure::Manual(1.0),
                ambient_occlusion: Some(AmbientOcclusion {
                    radius: 0.6,
                    intensity: 1.0,
                }),
                ..Default::default()
            });
            Some(renderer)
        }
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

fn lit(renderer: &mut Renderer, colour: [f32; 3], roughness: f32, metallic: f32) -> MaterialDesc {
    let _ = renderer;
    MaterialDesc {
        base_color: [colour[0], colour[1], colour[2], 1.0],
        roughness,
        metallic,
        ..Default::default()
    }
}

/// A floor, three cubes and a sphere under a shadowing sun, two lamps and a spotlight.
fn stage(renderer: &mut Renderer) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 3.5, 9.0).looking_at(Vec3::new(0.0, 0.8, 0.0), Vec3::Y),
        Camera {
            near: 0.05,
            far: 200.0,
            clear_color: [0.02, 0.03, 0.05, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -0.8, -0.5), Vec3::Y),
        DirectionalLight {
            intensity: 1.0,
            shadows: true,
            ..Default::default()
        },
    ));
    let floor = renderer.upload_mesh(&MeshData::plane(40.0, 1.0));
    let grey = lit(renderer, [0.5, 0.5, 0.5], 0.8, 0.0);
    let grey = renderer.create_material(grey);
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: grey,
        },
    ));
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    for (i, (colour, roughness, metallic)) in [
        ([0.8, 0.2, 0.2], 0.7, 0.0),
        ([0.2, 0.8, 0.2], 0.35, 0.0),
        ([0.9, 0.8, 0.5], 0.3, 1.0),
    ]
    .into_iter()
    .enumerate()
    {
        let desc = lit(renderer, colour, roughness, metallic);
        let material = renderer.create_material(desc);
        world.spawn_bundle((
            Transform {
                rotation: Quat::from_rotation_y(0.4 * i as f32),
                ..Transform::from_xyz(-1.8 + i as f32 * 1.6, 0.5, -(i as f32) * 0.6)
            },
            MeshRenderer {
                mesh: cube,
                material,
            },
        ));
    }
    let sphere = renderer.upload_mesh(&MeshData::sphere(0.7, 32, 16));
    let blue = lit(renderer, [0.2, 0.3, 0.9], 0.5, 0.0);
    let blue = renderer.create_material(blue);
    world.spawn_bundle((
        Transform::from_xyz(0.4, 0.7, 1.6),
        MeshRenderer {
            mesh: sphere,
            material: blue,
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(-2.0, 1.5, 1.5),
        PointLight {
            color: [1.0, 0.6, 0.3],
            intensity: 60.0,
            range: 8.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(2.5, 1.2, 0.5),
        PointLight {
            color: [0.3, 0.6, 1.0],
            intensity: 40.0,
            range: 6.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 4.0, 2.0).looking_at(Vec3::new(0.4, 0.0, 1.0), Vec3::Y),
        SpotLight {
            color: [1.0, 1.0, 0.9],
            intensity: 120.0,
            range: 10.0,
            ..Default::default()
        },
    ));
    world
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    // Two frames: the second is the one compared, with the probes, the exposure and the
    // reflections' history settled the same way in both pipelines.
    renderer.render_world(world).unwrap();
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// SSIM at least `ssim_floor` and a mean absolute difference at most 2/255 a channel.
fn assert_close(name: &str, forward: &ImageData, deferred: &ImageData, ssim_floor: f64) {
    let similarity = ssim(forward, deferred);
    // In eight-bit levels a channel.
    let mean = mean_error(forward, deferred);
    eprintln!("{name}: SSIM {similarity:.4}, mean difference {mean:.3}/255");
    if similarity < ssim_floor || mean > 2.0 {
        let dir = std::env::temp_dir().join("ackee-deferred");
        std::fs::create_dir_all(&dir).unwrap();
        forward
            .save_png(dir.join(format!("{name}_forward.png")))
            .unwrap();
        deferred
            .save_png(dir.join(format!("{name}_deferred.png")))
            .unwrap();
        panic!(
            "{name}: deferred is SSIM {similarity:.4} and a mean {mean:.3}/255 from forward (frames in {})",
            dir.display()
        );
    }
}

/// Renders `world` forward, then deferred through the setting, and checks both drew what they
/// were asked.
fn both(renderer: &mut Renderer, world: &World) -> (ImageData, ImageData) {
    renderer.set_render_pipeline(Some(RenderPipeline::Forward));
    let forward = render(renderer, world);
    assert!(!renderer.stats().deferred.drawn);
    renderer.set_render_pipeline(Some(RenderPipeline::Deferred));
    let deferred = render(renderer, world);
    let stats = renderer.stats().deferred;
    assert!(
        stats.drawn,
        "deferred was asked for and not drawn: {:?}",
        stats.fallback.map(DeferredFallback::reason)
    );
    assert!(stats.gbuffer_draws > 0, "{stats:?}");
    renderer.set_render_pipeline(None);
    (forward, deferred)
}

#[test]
fn forward_is_the_default_and_each_source_picks_in_order() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let mut world = stage(&mut renderer);
    if std::env::var_os(ackee_render::deferred::PIPELINE_ENV).is_none() {
        renderer.render_world(&world).unwrap();
        assert_eq!(renderer.render_pipeline_active(), RenderPipeline::Forward);
        assert!(!renderer.stats().deferred.asked);
    }
    // The project asks.
    renderer.set_project_pipeline(Some(RenderPipeline::Deferred));
    renderer.render_world(&world).unwrap();
    assert_eq!(renderer.render_pipeline_active(), RenderPipeline::Deferred);
    // The active camera says forward, over the project.
    for camera in world.query::<&mut Camera>() {
        camera.pipeline = Some(RenderPipeline::Forward);
    }
    renderer.render_world(&world).unwrap();
    assert_eq!(renderer.render_pipeline_active(), RenderPipeline::Forward);
    // The setting says deferred, over the camera.
    renderer.set_render_pipeline(Some(RenderPipeline::Deferred));
    renderer.render_world(&world).unwrap();
    assert_eq!(renderer.render_pipeline_active(), RenderPipeline::Deferred);
    // Handed back, the camera decides again.
    renderer.set_render_pipeline(None);
    renderer.render_world(&world).unwrap();
    assert_eq!(renderer.render_pipeline_active(), RenderPipeline::Forward);
    assert!(renderer.deferred_available());
}

#[test]
fn deferred_on_downlevel_draws_forward_byte_for_byte() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Downlevel) else {
        return;
    };
    let world = stage(&mut renderer);
    renderer.set_render_pipeline(Some(RenderPipeline::Forward));
    let forward = render(&mut renderer, &world);
    renderer.set_render_pipeline(Some(RenderPipeline::Deferred));
    let asked = render(&mut renderer, &world);
    let stats = renderer.stats().deferred;
    assert!(stats.asked && !stats.drawn);
    assert_eq!(stats.fallback, Some(DeferredFallback::Downlevel));
    assert!(!renderer.deferred_available());
    assert_eq!(renderer.render_pipeline_active(), RenderPipeline::Forward);
    assert!(
        forward.rgba8 == asked.rgba8,
        "Downlevel's frame changed when deferred was asked for"
    );
}

#[test]
fn a_forward_frame_is_the_same_before_and_after_a_deferred_one() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let world = stage(&mut renderer);
    renderer.set_render_pipeline(Some(RenderPipeline::Forward));
    let before = render(&mut renderer, &world);
    renderer.set_render_pipeline(Some(RenderPipeline::Deferred));
    let _ = render(&mut renderer, &world);
    renderer.set_render_pipeline(Some(RenderPipeline::Forward));
    let after = render(&mut renderer, &world);
    assert!(
        before.rgba8 == after.rgba8,
        "a deferred frame left something behind"
    );
}

#[test]
fn deferred_matches_forward_on_a_lit_scene() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let world = stage(&mut renderer);
    let (forward, deferred) = both(&mut renderer, &world);
    assert_close("lit", &forward, &deferred, 0.98);
}

#[test]
fn deferred_matches_forward_under_toon_shading() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let world = stage(&mut renderer);
    renderer.set_toon(Some(ackee_render::toon::ToonSettings::default()));
    let (forward, deferred) = both(&mut renderer, &world);
    assert_close("toon", &forward, &deferred, 0.98);
}

#[test]
fn decals_over_the_gbuffer_match_the_forward_loop() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let mut world = stage(&mut renderer);
    for (i, colour) in [
        [0.9, 0.1, 0.1, 0.9],
        [0.1, 0.9, 0.2, 0.7],
        [0.9, 0.9, 0.1, 1.0],
    ]
    .into_iter()
    .enumerate()
    {
        world.spawn_bundle((
            Transform {
                translation: Vec3::new(-1.5 + i as f32 * 1.4, 0.0, 2.0),
                rotation: Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
                scale: Vec3::new(1.2, 1.2, 0.5),
            },
            Decal {
                desc: DecalDesc {
                    base_color: colour,
                    roughness: 0.2,
                    metallic: 0.0,
                    normal_strength: 0.0,
                    color_blend: 1.0,
                    surface_blend: 0.8,
                    angle_fade: 70.0,
                    edge_fade: 0.1,
                    image: None,
                },
            },
        ));
    }
    let (forward, deferred) = both(&mut renderer, &world);
    assert_close("decals", &forward, &deferred, 0.98);
}

#[test]
fn a_non_deferrable_material_is_drawn_forward_inside_deferred() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let mut world = stage(&mut renderer);
    let mut brushed = MaterialDesc {
        base_color: [0.8, 0.8, 0.85, 1.0],
        metallic: 1.0,
        roughness: 0.3,
        ..Default::default()
    };
    brushed.extensions.anisotropy = 0.7;
    let brushed = renderer.create_material(brushed);
    let unlit = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color: [0.9, 0.5, 0.1, 1.0],
        ..Default::default()
    });
    let sphere = renderer.upload_mesh(&MeshData::sphere(0.5, 32, 16));
    world.spawn_bundle((
        Transform::from_xyz(-1.6, 0.5, 2.2),
        MeshRenderer {
            mesh: sphere,
            material: brushed,
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(1.8, 0.5, 2.2),
        MeshRenderer {
            mesh: sphere,
            material: unlit,
        },
    ));
    let listed = renderer.non_deferrable_materials();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].0, brushed);
    assert!(listed[0].1.contains("anisotropy"));
    let (forward, deferred) = both(&mut renderer, &world);
    renderer.set_render_pipeline(Some(RenderPipeline::Deferred));
    renderer.render_world(&world).unwrap();
    let stats = renderer.stats().deferred;
    assert_eq!(stats.forward_lit_materials, 1, "{stats:?}");
    assert!(stats.forward_lit_draws >= 1, "{stats:?}");
    renderer.set_render_pipeline(None);
    assert_close("forward_inside", &forward, &deferred, 0.98);
}

/// D5: in a deferred frame the screen-space reflections run after the G-buffer's decals and
/// weather, reading its normals, and the frame still matches forward within the tolerance.
#[test]
fn the_reflections_read_the_gbuffer_after_its_decals() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let mut settings = renderer.post_settings();
    settings.reflections = Some(ackee_render::Reflections::default());
    renderer.set_post_settings(settings);
    let world = stage(&mut renderer);
    let (forward, deferred) = both(&mut renderer, &world);
    renderer.set_render_pipeline(Some(RenderPipeline::Deferred));
    renderer.render_world(&world).unwrap();
    let passes: Vec<&str> = renderer.frame_passes().iter().map(|p| p.name).collect();
    let at = |name: &str| {
        passes
            .iter()
            .position(|p| *p == name)
            .unwrap_or_else(|| panic!("no {name} pass in {passes:?}"))
    };
    assert!(
        at("deferred surface") < at("g-buffer normals"),
        "{passes:?}"
    );
    assert!(at("g-buffer normals") < at("reflections"), "{passes:?}");
    assert!(at("reflections") < at("deferred lighting"), "{passes:?}");
    renderer.set_render_pipeline(None);
    assert_close("reflections", &forward, &deferred, 0.98);
}

/// The view of every G-buffer pixel against the G-buffer itself, read back after the pass that
/// finished it and decoded on the CPU.
#[test]
fn each_gbuffer_view_shows_the_gbuffer_as_the_cpu_decodes_it() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let world = stage(&mut renderer);
    renderer.set_render_pipeline(Some(RenderPipeline::Deferred));
    renderer.render_world(&world).unwrap();
    assert!(renderer.stats().deferred.drawn);
    // The G-buffer as the surface pass left it: the five words of every pixel.
    let mut words = Vec::new();
    for target in [
        "g-buffer 0",
        "g-buffer 1",
        "g-buffer 2",
        "g-buffer 3",
        "g-buffer 4",
    ] {
        renderer.inspect_pass(Some(ackee_render::graph::PassInspect {
            pass: "deferred surface".into(),
            texture: target.into(),
        }));
        renderer.render_world(&world).unwrap();
        let texels = renderer
            .read_pass_capture_texels()
            .expect("the pass ran")
            .expect("a texture");
        assert_eq!(texels.format, ackee_render::wgpu::TextureFormat::R32Uint);
        assert_eq!((texels.width, texels.height), (SIZE, SIZE));
        words.push(
            texels
                .bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&b| u32::from_le_bytes(b))
                .collect::<Vec<_>>(),
        );
    }
    renderer.inspect_pass(None);
    let pixels: Vec<GBufferPixel> = (0..(SIZE * SIZE) as usize)
        .map(|i| {
            GBufferPixel::decode([
                words[0][i],
                words[1][i],
                words[2][i],
                words[3][i],
                words[4][i],
            ])
        })
        .collect();
    let covered = pixels
        .iter()
        .filter(|p| p.model() != Some(ShadingModel::None))
        .count();
    assert!(
        covered > (SIZE * SIZE / 4) as usize,
        "{covered} pixels in the G-buffer"
    );
    for view in [
        GBufferView::BaseColor,
        GBufferView::ShadingNormal,
        GBufferView::GeometryNormal,
        GBufferView::Roughness,
        GBufferView::Metallic,
        GBufferView::Specular,
        GBufferView::ShadingModel,
        GBufferView::Occlusion,
    ] {
        renderer.set_gbuffer_view(view);
        renderer.render_world(&world).unwrap();
        let image = renderer.read_pixels().unwrap();
        let mut worst = 0.0f32;
        for (i, pixel) in pixels.iter().enumerate() {
            if pixel.model() == Some(ShadingModel::None) {
                continue;
            }
            let expected = view.colour(pixel, [0.0; 3]);
            let shown = &image.rgba8[i * 4..i * 4 + 3];
            for c in 0..3 {
                let linear = srgb_to_linear(shown[c]);
                worst = worst.max((linear - expected[c].clamp(0.0, 1.0)).abs());
            }
        }
        // One step of the output's eight bits, in linear light at the bright end.
        assert!(
            worst <= 0.01,
            "{view:?}: a pixel is {worst} from its G-buffer"
        );
    }
    renderer.set_gbuffer_view(GBufferView::None);
    renderer.set_render_pipeline(None);
}

fn srgb_to_linear(byte: u8) -> f32 {
    let c = f32::from(byte) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}
