//! Phase 22: the frame an upscaler draws. The scene below the output's size with a longer
//! jitter and a mip bias, the reactive mask, and the output at the output's size.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_render::{
    AntiAliasing, Camera, DebugView, MaterialDesc, MaterialTemplate, MeshRenderer, PostSettings,
    RenderError, Renderer, Tier, UpscalerQuality,
};
use ackee_scene::Transform;

/// The output every test here draws at. 192 x 128 at Quality is 128 x 85.
const OUTPUT: (u32, u32) = (192, 128);

/// These tests take turns on the GPU, like the TAA tests they are compared with.
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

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

/// A renderer on the Full tier, or `None` (with a message) where there is none: the upscalers
/// are the Full tier's.
fn full_renderer() -> Option<Renderer> {
    let renderer = headless_renderer(OUTPUT.0, OUTPUT.1)?;
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: the upscalers need the Full tier");
        return None;
    }
    Some(renderer)
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

fn set(renderer: &mut Renderer, change: impl FnOnce(&mut PostSettings)) {
    let mut settings = PostSettings {
        bloom_intensity: 0.0,
        ..Default::default()
    };
    change(&mut settings);
    renderer.set_post_settings(settings);
}

fn upscaler(quality: UpscalerQuality) -> impl FnOnce(&mut PostSettings) {
    move |s: &mut PostSettings| {
        s.anti_aliasing = AntiAliasing::Fsr;
        s.upscaler_quality = quality;
    }
}

fn mean_difference(a: &ImageData, b: &ImageData) -> f64 {
    a.rgba8
        .iter()
        .zip(&b.rgba8)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum::<u64>() as f64
        / a.rgba8.len() as f64
}

/// Mean structural similarity of two images' luminance over 8×8 windows (as in
/// `tests/clustered.rs`).
fn ssim(a: &ImageData, b: &ImageData) -> f64 {
    let luma = |image: &ImageData, x: u32, y: u32| {
        let p = image.pixel(x, y);
        0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
    };
    let (c1, c2) = ((0.01 * 255.0f64).powi(2), (0.03 * 255.0f64).powi(2));
    let mut total = 0.0;
    let mut windows = 0;
    for wy in (0..a.height - 8).step_by(8) {
        for wx in (0..a.width - 8).step_by(8) {
            let (mut ma, mut mb, mut va, mut vb, mut cov) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for y in wy..wy + 8 {
                for x in wx..wx + 8 {
                    ma += luma(a, x, y);
                    mb += luma(b, x, y);
                }
            }
            ma /= 64.0;
            mb /= 64.0;
            for y in wy..wy + 8 {
                for x in wx..wx + 8 {
                    let (da, db) = (luma(a, x, y) - ma, luma(b, x, y) - mb);
                    va += da * da;
                    vb += db * db;
                    cov += da * db;
                }
            }
            let (va, vb, cov) = (va / 63.0, vb / 63.0, cov / 63.0);
            total += ((2.0 * ma * mb + c1) * (2.0 * cov + c2))
                / ((ma * ma + mb * mb + c1) * (va + vb + c2));
            windows += 1;
        }
    }
    total / f64::from(windows)
}

/// A camera looking at the origin from four metres, over black.
fn camera(world: &mut World) {
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
}

/// A bright unlit cube turned against a black background: all edges and no shading, the scene
/// the TAA tests converge on.
fn edge_scene(renderer: &mut Renderer) -> World {
    let mut world = World::new();
    camera(&mut world);
    let cube = renderer.upload_mesh(&MeshData::cube(1.5));
    let material = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color: [0.8, 0.8, 0.8, 1.0],
        ..Default::default()
    });
    world.spawn_bundle((
        Transform {
            rotation: Quat::from_rotation_z(0.35) * Quat::from_rotation_y(0.5),
            ..Default::default()
        },
        MeshRenderer {
            mesh: cube,
            material,
        },
    ));
    world
}

/// A glowing transparent cube and nothing behind it: what a particle or a pane of glass is to
/// an upscaler, a colour with no motion vector of its own.
fn glass_scene(renderer: &mut Renderer) -> World {
    let mut world = World::new();
    camera(&mut world);
    let cube = renderer.upload_mesh(&MeshData::cube(1.5));
    let glass = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Transparent,
        base_color: [0.0, 0.0, 0.0, 0.5],
        emissive: [0.9, 0.9, 0.9],
        metallic: 0.0,
        roughness: 1.0,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: cube,
            material: glass,
        },
    ));
    world
}

/// The mean of the red channel over the middle of the frame, where both scenes' cubes are.
fn middle_red(image: &ImageData) -> f64 {
    let (cx, cy) = (image.width / 2, image.height / 2);
    let mut total = 0u64;
    let mut count = 0u64;
    for y in cy - 8..cy + 8 {
        for x in cx - 8..cx + 8 {
            total += u64::from(image.pixel(x, y)[0]);
            count += 1;
        }
    }
    total as f64 / count as f64
}

#[test]
fn quality_mode_draws_below_the_output_and_reconstructs_it() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = full_renderer() else {
        return;
    };
    let world = edge_scene(&mut renderer);
    set(&mut renderer, upscaler(UpscalerQuality::Quality));
    assert!(renderer.upscaling());
    // 192 / 1.5 and 128 / 1.5, rounded.
    assert_eq!(renderer.render_size(), (128, 85));
    assert_eq!(renderer.size(), OUTPUT);
    assert!((renderer.render_scale() - 1.0 / 1.5).abs() < 1e-6);
    let frames: Vec<ImageData> = (0..24).map(|_| render(&mut renderer, &world)).collect();
    let upscaled = frames.last().unwrap();
    assert_eq!((upscaled.width, upscaled.height), OUTPUT);
    save(upscaled, "upscale_fsr_quality.png");

    // The same static scene, native TAA at the output's size.
    let mut reference = headless_renderer(OUTPUT.0, OUTPUT.1).unwrap();
    let reference_world = edge_scene(&mut reference);
    set(&mut reference, |s| s.anti_aliasing = AntiAliasing::Taa);
    let native = (0..24)
        .map(|_| render(&mut reference, &reference_world))
        .last()
        .unwrap();
    save(&native, "upscale_native_taa.png");
    // Loose enough that the bilinear reference, a plain stretch of one jittered frame, passes
    // too (SSIM 0.985, difference 0.68 when it was measured); the FSR 3.1 port does better
    // (0.993, 0.38).
    let (similarity, difference) = (ssim(upscaled, &native), mean_difference(upscaled, &native));
    eprintln!("Quality against native TAA: SSIM {similarity:.4}, mean difference {difference:.3}");
    assert!(similarity > 0.9, "SSIM against native TAA: {similarity}");
    assert!(difference < 4.0, "mean difference: {difference}");
    // The middle of the cube is the cube, and the corners are the background.
    assert!(
        upscaled.pixel(96, 64)[0] > 150,
        "{:?}",
        upscaled.pixel(96, 64)
    );
    assert_eq!(upscaled.pixel(2, 2), native.pixel(2, 2));
}

#[test]
fn the_jitter_and_the_mip_bias_follow_the_ratio() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = full_renderer() else {
        return;
    };
    let world = edge_scene(&mut renderer);
    for mode in [AntiAliasing::None, AntiAliasing::Fxaa, AntiAliasing::Taa] {
        set(&mut renderer, |s| s.anti_aliasing = mode);
        render(&mut renderer, &world);
        assert_eq!(renderer.render_size(), OUTPUT, "{mode:?}");
        assert_eq!(renderer.jitter_phases(), 8, "{mode:?}");
        assert_eq!(
            renderer.texture_mip_bias().to_bits(),
            0.0f32.to_bits(),
            "{mode:?}"
        );
    }
    for quality in UpscalerQuality::ALL {
        set(&mut renderer, upscaler(quality));
        render(&mut renderer, &world);
        let (width, _) = renderer.render_size();
        let expected = ((OUTPUT.0 as f32 * quality.render_scale()).round()) as u32;
        assert_eq!(width, expected, "{quality:?}");
        assert_eq!(
            renderer.jitter_phases(),
            ackee_upscale::jitter_phases(width, OUTPUT.0),
            "{quality:?}"
        );
        let bias = renderer.texture_mip_bias();
        let formula = (width as f32 / OUTPUT.0 as f32).log2();
        assert!(
            (bias - formula).abs() < 1e-6,
            "{quality:?}: {bias} vs {formula}"
        );
    }
    // The numbers the guides give: 18 phases at 1.5x, 32 at 2x, 72 at 3x.
    set(&mut renderer, upscaler(UpscalerQuality::Performance));
    assert_eq!(renderer.jitter_phases(), 32);
    set(&mut renderer, upscaler(UpscalerQuality::Native));
    render(&mut renderer, &world);
    assert_eq!(renderer.render_size(), OUTPUT);
    assert_eq!(renderer.jitter_phases(), 8);
    assert_eq!(renderer.texture_mip_bias().to_bits(), 0.0f32.to_bits());

    // A render scale set after the quality mode wins, and is held to 1.
    set(&mut renderer, upscaler(UpscalerQuality::Quality));
    renderer.set_render_scale(0.5);
    assert_eq!(renderer.render_size(), (96, 64));
    renderer.set_render_scale(1.5);
    assert_eq!(renderer.render_size(), OUTPUT);
    assert_eq!(renderer.render_scale(), 1.0);

    // Back to TAA: the scale the game had before the upscaler, and no bias at all.
    set(&mut renderer, |s| s.anti_aliasing = AntiAliasing::Taa);
    render(&mut renderer, &world);
    assert_eq!(renderer.render_size(), OUTPUT);
    assert_eq!(renderer.render_scale(), 1.0);
    assert_eq!(renderer.texture_mip_bias().to_bits(), 0.0f32.to_bits());

    // The Downlevel tier has no temporal upscaler: FSR draws with TAA there, at full size.
    renderer.set_tier(Tier::Downlevel).unwrap();
    set(&mut renderer, upscaler(UpscalerQuality::Performance));
    assert!(!renderer.upscaling());
    assert!(!renderer.upscaler_available(AntiAliasing::Fsr));
    render(&mut renderer, &world);
    assert_eq!(renderer.render_size(), OUTPUT);
    assert_eq!(renderer.jitter_phases(), 8);
    assert_eq!(renderer.texture_mip_bias().to_bits(), 0.0f32.to_bits());
    renderer.set_tier(Tier::Full).unwrap();
    assert!(renderer.upscaling());
    assert_eq!(renderer.render_size(), (96, 64));
}

#[test]
fn the_reactive_mask_marks_what_has_no_motion_of_its_own() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = full_renderer() else {
        return;
    };
    renderer.set_debug_view(DebugView::ReactiveMask);
    set(&mut renderer, upscaler(UpscalerQuality::Quality));
    let opaque = edge_scene(&mut renderer);
    let glass = glass_scene(&mut renderer);
    let opaque_mask = render(&mut renderer, &opaque);
    let glass_mask = render(&mut renderer, &glass);
    save(&opaque_mask, "reactive_opaque.png");
    save(&glass_mask, "reactive_glass.png");
    let brightest = opaque_mask
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p[0])
        .max()
        .unwrap();
    assert!(
        brightest <= 2,
        "an opaque scene is not reactive: {brightest}"
    );
    let reactive = middle_red(&glass_mask);
    assert!(
        reactive > 0.5 * 255.0,
        "a transparent surface is: {reactive}"
    );

    // With no upscaler there is no mask, and the view says so in black.
    set(&mut renderer, |s| s.anti_aliasing = AntiAliasing::Taa);
    let none = render(&mut renderer, &glass);
    assert!(
        none.rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[..3] == [0, 0, 0])
    );
}

#[test]
fn the_motion_vectors_view_shows_the_cameras_motion_in_the_sky() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = full_renderer() else {
        return;
    };
    renderer.set_debug_view(DebugView::MotionVectors);
    for mode in [AntiAliasing::Taa, AntiAliasing::Fsr] {
        set(&mut renderer, |s| s.anti_aliasing = mode);
        let mut world = edge_scene(&mut renderer);
        let still = (0..2)
            .map(|_| render(&mut renderer, &world))
            .last()
            .unwrap();
        assert_eq!(still.pixel(2, 2)[..3], [0, 0, 0], "{mode:?}: nothing moved");
        // Turn the camera a little: the background moves with it.
        let camera = world
            .query_ref::<(Entity, &Camera)>()
            .map(|(e, _)| e)
            .next()
            .unwrap();
        let transform = world.get_mut::<Transform>(camera).unwrap();
        transform.rotation = Quat::from_rotation_y(0.05) * transform.rotation;
        let turned = render(&mut renderer, &world);
        save(&turned, &format!("motion_vectors_{mode:?}.png"));
        let corner = turned.pixel(2, 2);
        assert!(
            corner[..3].iter().any(|&c| c > 32),
            "{mode:?}: the sky moved with the camera: {corner:?}"
        );
    }
}

#[test]
fn upscaled_frames_are_deterministic() {
    let _gpu = one_at_a_time();
    let Some(mut first) = full_renderer() else {
        return;
    };
    let mut second = full_renderer().unwrap();
    let mut frames = Vec::new();
    for renderer in [&mut first, &mut second] {
        let world = edge_scene(renderer);
        set(renderer, upscaler(UpscalerQuality::Balanced));
        frames.push(
            (0..12)
                .map(|_| render(renderer, &world))
                .last()
                .unwrap()
                .rgba8,
        );
    }
    assert!(
        frames[0] == frames[1],
        "two renderers drew different frames"
    );
}
