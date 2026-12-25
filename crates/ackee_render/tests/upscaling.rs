//! Phase 22: the frame an upscaler draws. The scene below the output's size with a longer
//! jitter and a mip bias, the reactive mask, and the output at the output's size.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set. The DLSS tests skip where the renderer cannot run DLSS (no
//! NVIDIA GPU, or no NVIDIA Streamline beside the test binary), unless
//! `ACKEE_REQUIRE_DLSS=1` is set.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_core::{cvar, profile};
use ackee_ecs::{Entity, World};
use ackee_render::{
    AntiAliasing, Camera, DebugView, MaterialDesc, MaterialTemplate, MeshRenderer, PostSettings,
    RenderCaps, RenderError, Renderer, Tier, UpscalerQuality,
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

    // The Downlevel tier has no temporal upscaler: FSR draws with TAA there, at the size the
    // quality mode asks for, and FSR 1 takes it to the output. TAA's jitter and no mip bias.
    renderer.set_tier(Tier::Downlevel).unwrap();
    set(&mut renderer, upscaler(UpscalerQuality::Performance));
    assert!(!renderer.upscaling());
    assert!(renderer.spatial_upscaling());
    assert!(renderer.upscaler_available(AntiAliasing::Fsr), "FSR 1");
    assert!(!renderer.upscaler_available(AntiAliasing::Dlss));
    assert_eq!(renderer.active_upscaler(), None);
    let spatial = render(&mut renderer, &world);
    assert_eq!((spatial.width, spatial.height), OUTPUT);
    assert_eq!(renderer.render_size(), (96, 64));
    assert_eq!(renderer.render_scale(), 0.5);
    assert_eq!(renderer.jitter_phases(), 8);
    assert_eq!(renderer.texture_mip_bias().to_bits(), 0.0f32.to_bits());
    renderer.set_tier(Tier::Full).unwrap();
    assert!(renderer.upscaling());
    assert!(!renderer.spatial_upscaling());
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

// ----- DLSS through the renderer ----------------------------------------------------------------

/// The output the DLSS tests draw at: DLSS is not asked about the small sizes above.
const DLSS_OUTPUT: (u32, u32) = (640, 360);

/// Asks for DLSS for the renderers a test makes while it holds this ([`ackee_render::allow_dlss`]),
/// and takes the request back after, so the other tests here make theirs as they always did.
/// Only made while the GPU lock is held, which every test here takes first.
struct DlssAllowed;

impl DlssAllowed {
    fn new() -> Self {
        ackee_render::allow_dlss(true);
        Self
    }
}

impl Drop for DlssAllowed {
    fn drop(&mut self) {
        ackee_render::allow_dlss(false);
    }
}

/// A renderer on `backends`, where DLSS can run on it; `None` (with the reason) where it
/// cannot, unless `ACKEE_REQUIRE_DLSS` asks for a failure instead.
fn dlss_renderer(
    backends: ackee_render::wgpu::Backends,
) -> Option<(ackee_render::wgpu::Instance, Renderer)> {
    let instance = Renderer::create_instance_on(backends);
    let renderer = match pollster::block_on(Renderer::offscreen(
        &instance,
        None,
        DLSS_OUTPUT.0,
        DLSS_OUTPUT.1,
    )) {
        Ok(renderer) => renderer,
        Err(error) if std::env::var_os("ACKEE_REQUIRE_DLSS").is_none() => {
            eprintln!("skipping DLSS test: no {backends:?} adapter ({error})");
            return None;
        }
        Err(error) => panic!("no {backends:?} renderer: {error}"),
    };
    if !renderer.caps().dlss {
        let why =
            RenderCaps::why_no_dlss(renderer.adapter(), renderer.device(), renderer.caps().tier)
                .unwrap_or_default();
        assert!(
            std::env::var_os("ACKEE_REQUIRE_DLSS").is_none(),
            "ACKEE_REQUIRE_DLSS is set, but DLSS cannot run on {backends:?}: {why}"
        );
        eprintln!("skipping DLSS test on {backends:?}: {why}");
        return None;
    }
    Some((instance, renderer))
}

/// DLSS drawing the renderer's frames: at the render size DLSS recommends for Quality, to the
/// output's size, close to native TAA; then DLAA at Native. The GPU timer is on for part of it,
/// since DLSS swaps the frame's encoder in the middle of the graph and the timer's closing
/// timestamp for the pass goes into the new one.
#[cfg_attr(
    not(windows),
    expect(
        clippy::drop_non_drop,
        reason = "off Windows DLSS is a stub with nothing to release; on Windows the drop ends its session"
    )
)]
fn dlss_draws_the_frames(backends: ackee_render::wgpu::Backends, backend_name: &str) {
    let _gpu = one_at_a_time();
    let _dlss = DlssAllowed::new();
    let Some((instance, mut renderer)) = dlss_renderer(backends) else {
        return;
    };
    assert_eq!(renderer.info().backend, backend_name);
    assert!(renderer.info().dlss);
    assert!(renderer.upscaler_available(AntiAliasing::Dlss));
    let world = edge_scene(&mut renderer);

    // DLSS's own answer, from a feature of the test's.
    let asked = ackee_upscale::dlss::Dlss::new(renderer.device()).unwrap();
    let output = [DLSS_OUTPUT.0, DLSS_OUTPUT.1];
    let recommended = asked
        .optimal_render_size(output, UpscalerQuality::Quality)
        .expect("DLSS recommends a size for Quality");
    drop(asked);

    set(&mut renderer, |s| {
        s.anti_aliasing = AntiAliasing::Dlss;
        s.upscaler_quality = UpscalerQuality::Quality;
    });
    assert!(renderer.upscaling());
    assert_eq!(renderer.render_size(), (recommended[0], recommended[1]));
    let frames: Vec<ImageData> = (0..24).map(|_| render(&mut renderer, &world)).collect();
    assert_eq!(renderer.active_upscaler(), Some("dlss"));
    assert_eq!(renderer.render_size(), (recommended[0], recommended[1]));
    let upscaled = frames.last().unwrap();
    assert_eq!((upscaled.width, upscaled.height), DLSS_OUTPUT);
    save(
        upscaled,
        &format!("upscale_dlss_quality_{backend_name}.png"),
    );

    let mut reference = pollster::block_on(Renderer::offscreen(
        &instance,
        None,
        DLSS_OUTPUT.0,
        DLSS_OUTPUT.1,
    ))
    .unwrap();
    let reference_world = edge_scene(&mut reference);
    set(&mut reference, |s| s.anti_aliasing = AntiAliasing::Taa);
    let native = (0..24)
        .map(|_| render(&mut reference, &reference_world))
        .last()
        .unwrap();
    let similarity = ssim(upscaled, &native);
    let difference = mean_difference(upscaled, &native);
    eprintln!(
        "{backend_name}: DLSS Quality at {recommended:?} against native TAA: SSIM {similarity:.4}, \
         mean difference {difference:.3}"
    );
    // The FSR test's threshold.
    assert!(similarity > 0.9, "SSIM against native TAA: {similarity}");
    assert!(upscaled.pixel(DLSS_OUTPUT.0 / 2, DLSS_OUTPUT.1 / 2)[0] > 150);

    // DLAA: the output's own size, DLSS as the anti-aliasing alone, with the GPU timer on.
    set(&mut renderer, |s| {
        s.anti_aliasing = AntiAliasing::Dlss;
        s.upscaler_quality = UpscalerQuality::Native;
    });
    assert_eq!(renderer.render_size(), DLSS_OUTPUT);
    let timed = renderer.gpu_timing_supported();
    if timed {
        profile::set_enabled(true);
        profile::clear();
    }
    let mut dlaa = None;
    for frame in 0..24 {
        if timed {
            profile::begin_frame(frame);
        }
        dlaa = Some(render(&mut renderer, &world));
        if timed {
            profile::end_frame();
        }
    }
    let upscale_scopes = if timed {
        let frames = profile::frames();
        profile::set_enabled(false);
        frames
            .iter()
            .flat_map(|f| f.scopes.iter())
            .filter(|s| s.thread == profile::GPU_THREAD && s.name == "GPU upscale")
            .count()
    } else {
        0
    };
    let dlaa = dlaa.unwrap();
    assert_eq!(renderer.active_upscaler(), Some("dlss"));
    assert_eq!((dlaa.width, dlaa.height), DLSS_OUTPUT);
    save(&dlaa, &format!("upscale_dlaa_{backend_name}.png"));
    let similarity = ssim(&dlaa, &native);
    eprintln!("{backend_name}: DLAA against native TAA: SSIM {similarity:.4}");
    assert!(
        similarity > 0.9,
        "DLAA SSIM against native TAA: {similarity}"
    );
    if timed {
        assert!(
            upscale_scopes > 0,
            "the GPU timer timed no upscale pass across DLSS's encoder swap"
        );
    }
}

#[test]
fn dlss_draws_the_frames_on_vulkan() {
    dlss_draws_the_frames(ackee_render::wgpu::Backends::VULKAN, "Vulkan");
}

#[test]
fn dlss_draws_the_frames_on_d3d12() {
    if !cfg!(windows) {
        return;
    }
    dlss_draws_the_frames(ackee_render::wgpu::Backends::DX12, "Dx12");
}

/// A renderer made after another is gone draws the same frames with DLSS, byte for byte: NVIDIA
/// Streamline serves one device at a time and starts again for the next.
fn dlss_repeats_its_frames(backends: ackee_render::wgpu::Backends, backend_name: &str) {
    let _gpu = one_at_a_time();
    let _dlss = DlssAllowed::new();
    let draw = || -> Option<Vec<ImageData>> {
        let (_instance, mut renderer) = dlss_renderer(backends)?;
        let world = edge_scene(&mut renderer);
        set(&mut renderer, |s| {
            s.anti_aliasing = AntiAliasing::Dlss;
            s.upscaler_quality = UpscalerQuality::Quality;
        });
        let frames = (0..12).map(|_| render(&mut renderer, &world)).collect();
        assert_eq!(renderer.active_upscaler(), Some("dlss"));
        Some(frames)
    };
    let Some(first) = draw() else { return };
    let again = draw().expect("Streamline starts again");
    let differing = first.iter().zip(&again).filter(|(a, b)| a != b).count();
    assert_eq!(differing, 0, "{backend_name}: of {} frames", first.len());
}

#[test]
fn dlss_repeats_its_frames_on_vulkan() {
    dlss_repeats_its_frames(ackee_render::wgpu::Backends::VULKAN, "Vulkan");
}

#[test]
fn dlss_repeats_its_frames_on_d3d12() {
    if !cfg!(windows) {
        return;
    }
    dlss_repeats_its_frames(ackee_render::wgpu::Backends::DX12, "Dx12");
}

/// A renderer on the other graphics API after one is gone, as where the window's first backend
/// does not come up. NVIDIA Streamline runs for one API in a process, so from there on DLSS's
/// frames are drawn with FSR, on either, and the reason is told.
#[test]
fn a_renderer_on_the_other_backend_draws_without_streamline() {
    use ackee_render::wgpu::Backends;
    if !cfg!(windows) {
        return;
    }
    let _gpu = one_at_a_time();
    let _dlss = DlssAllowed::new();
    let first_frames = |renderer: &mut Renderer| {
        let world = edge_scene(renderer);
        set(renderer, |s| s.anti_aliasing = AntiAliasing::Dlss);
        for _ in 0..4 {
            render(renderer, &world);
        }
        renderer.active_upscaler()
    };
    let Some((instance, mut renderer)) = dlss_renderer(Backends::VULKAN) else {
        return;
    };
    assert_eq!(first_frames(&mut renderer), Some("dlss"));
    drop((renderer, instance));
    for backends in [Backends::DX12, Backends::VULKAN] {
        let instance = Renderer::create_instance_on(backends);
        let made = Renderer::offscreen(&instance, None, DLSS_OUTPUT.0, DLSS_OUTPUT.1);
        let mut renderer = pollster::block_on(made).expect("a renderer without Streamline");
        let (adapter, device) = (renderer.adapter(), renderer.device());
        let why = RenderCaps::why_no_dlss(adapter, device, renderer.caps().tier);
        assert!(
            why.is_some_and(|why| why.contains("Vulkan")),
            "{backends:?}"
        );
        assert_ne!(first_frames(&mut renderer), Some("dlss"), "{backends:?}");
    }
}

/// Where NVIDIA Streamline cannot be used the renderer is made all the same, draws DLSS's frames
/// with FSR, and says why: no files, or files that are not NVIDIA's.
#[test]
fn without_streamline_fsr_draws_and_the_reason_is_told() {
    let _gpu = one_at_a_time();
    let _dlss = DlssAllowed::new();
    let folder = std::env::temp_dir().join(format!("ackee-no-streamline-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let draw = || {
        let instance = Renderer::create_instance();
        let made = Renderer::offscreen(&instance, None, DLSS_OUTPUT.0, DLSS_OUTPUT.1);
        let Ok(mut renderer) = pollster::block_on(made) else {
            eprintln!("skipping: no adapter");
            return None;
        };
        let (adapter, device) = (renderer.adapter(), renderer.device());
        let why = RenderCaps::why_no_dlss(adapter, device, renderer.caps().tier);
        let world = edge_scene(&mut renderer);
        set(&mut renderer, |s| s.anti_aliasing = AntiAliasing::Dlss);
        for _ in 0..3 {
            render(&mut renderer, &world);
        }
        let nvidia = renderer.adapter().get_info().vendor == ackee_upscale::dlss::NVIDIA_VENDOR;
        let upscaler = renderer.active_upscaler();
        Some((
            why,
            upscaler,
            nvidia && renderer.caps().tier == ackee_render::Tier::Full,
        ))
    };
    // In place of whatever is beside the test: the interposer without the rest, then all of
    // Super Resolution's files, none of which NVIDIA signed.
    let there = folder.to_str().expect("a UTF-8 path");
    cvar::set("r.dlss_dir", there, cvar::Source::Console).unwrap();
    std::fs::write(folder.join("sl.interposer.dll"), b"not NVIDIA's").unwrap();
    let alone = draw();
    for name in ["sl.common.dll", "sl.dlss.dll", "nvngx_dlss.dll"] {
        std::fs::write(folder.join(name), b"not NVIDIA's").unwrap();
    }
    let unsigned = draw();
    cvar::reset("r.dlss_dir", cvar::Source::Console).unwrap();
    let _ = std::fs::remove_dir_all(&folder);
    for (drawn, reason) in [(alone, "sl.common.dll"), (unsigned, "signature")] {
        let Some((why, upscaler, nvidia)) = drawn else {
            return;
        };
        let why = why.expect("DLSS does not run from files NVIDIA never signed");
        eprintln!("as expected: {why}");
        assert_ne!(upscaler, Some("dlss"));
        if nvidia && cfg!(windows) {
            assert!(why.contains(reason), "{why}");
            assert!(
                upscaler.is_some_and(|name| name.contains("fsr")),
                "{upscaler:?}"
            );
        }
    }
}

/// With DLSS turned off -- `ACKEE_DLSS=off` for the process, `set_dlss(false)` for one
/// renderer -- asking for it draws with the portable FSR at FSR's scale, and the setting by
/// name reads 0. On a machine without DLSS this is simply what it always does.
#[test]
fn dlss_turned_off_draws_with_fsr() {
    let _gpu = one_at_a_time();
    let _dlss = DlssAllowed::new();
    let Some(mut renderer) = full_renderer() else {
        return;
    };
    let could = renderer.caps().dlss;
    renderer.set_dlss(false).unwrap();
    assert!(!renderer.dlss());
    assert!(!renderer.info().dlss);
    assert!(!renderer.upscaler_available(AntiAliasing::Dlss));
    assert!(renderer.upscaler_available(AntiAliasing::Fsr));
    let world = edge_scene(&mut renderer);
    set(&mut renderer, |s| {
        s.anti_aliasing = AntiAliasing::Dlss;
        s.upscaler_quality = UpscalerQuality::Quality;
    });
    let frame = render(&mut renderer, &world);
    assert_eq!(renderer.active_upscaler(), Some("fsr3"));
    assert_eq!(renderer.render_size(), (128, 85), "FSR's own Quality scale");
    assert_eq!((frame.width, frame.height), OUTPUT);
    // And back, where the device can.
    assert_eq!(renderer.set_dlss(true).is_ok(), could);
    if could {
        render(&mut renderer, &world);
        assert_eq!(renderer.active_upscaler(), Some("dlss"));
    }
}

/// A renderer made without DLSS asked for is made the plain way and has no DLSS, whatever sits
/// beside the test binary: asking for DLSS draws with FSR, and nothing says why at startup.
#[test]
fn dlss_is_off_unless_asked_for() {
    let _gpu = one_at_a_time();
    if RenderCaps::dlss_forced_off()
        || std::env::var("ACKEE_DLSS").is_ok_and(|value| value.eq_ignore_ascii_case("on"))
    {
        eprintln!("skipping: ACKEE_DLSS decides for the whole process");
        return;
    }
    let Some(mut renderer) = full_renderer() else {
        return;
    };
    assert!(!renderer.caps().dlss);
    assert!(!renderer.info().dlss);
    assert!(!renderer.upscaler_available(AntiAliasing::Dlss));
    assert!(renderer.set_dlss(true).is_err());
    let why = RenderCaps::why_no_dlss(renderer.adapter(), renderer.device(), Tier::Full)
        .expect("a reason");
    assert!(why.contains("allow_dlss"), "{why}");
    let world = edge_scene(&mut renderer);
    set(&mut renderer, |s| s.anti_aliasing = AntiAliasing::Dlss);
    render(&mut renderer, &world);
    assert_eq!(renderer.active_upscaler(), Some("fsr3"));
}

// ----- FSR 1 on the Downlevel tier --------------------------------------------------------------

/// Thin bright bars, a few pixels wide at the output, leaning at small angles over black: what a
/// plain stretch smears and an edge-adaptive upscale keeps.
fn thin_edge_scene(renderer: &mut Renderer) -> World {
    let mut world = World::new();
    camera(&mut world);
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let material = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color: [0.9, 0.9, 0.9, 1.0],
        ..Default::default()
    });
    for (i, angle) in [-0.25f32, -0.1, 0.05, 0.2, 0.35].into_iter().enumerate() {
        world.spawn_bundle((
            Transform {
                translation: Vec3::new(-1.6 + 0.8 * i as f32, 0.0, 0.0),
                rotation: Quat::from_rotation_z(angle),
                scale: Vec3::new(0.035, 2.4, 0.035),
            },
            MeshRenderer {
                mesh: cube,
                material,
            },
        ));
    }
    world
}

/// The mean absolute difference in luma between neighbouring pixels, across and down: how much
/// edge contrast an image keeps.
fn edge_contrast(image: &ImageData) -> f64 {
    let luma = |x: u32, y: u32| {
        let p = image.pixel(x, y);
        0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
    };
    let mut total = 0.0;
    let mut count = 0u64;
    for y in 0..image.height - 1 {
        for x in 0..image.width - 1 {
            total += (luma(x + 1, y) - luma(x, y)).abs() + (luma(x, y + 1) - luma(x, y)).abs();
            count += 2;
        }
    }
    total / count as f64
}

/// On the Downlevel tier, FSR at Quality draws with TAA at two thirds of the output and FSR 1
/// takes it to the output: the same size as a plain stretch at that scale, with more of the
/// native frame's edge contrast kept. A Full-tier device without what the temporal upscalers
/// need falls back the same way.
#[test]
fn downlevel_fsr_is_fsr_1_and_sharper_than_the_stretch() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = headless_renderer(OUTPUT.0, OUTPUT.1) else {
        return;
    };
    renderer.set_tier(Tier::Downlevel).unwrap();
    let world = thin_edge_scene(&mut renderer);
    let converge =
        |renderer: &mut Renderer| (0..16).map(|_| render(renderer, &world)).last().unwrap();

    // Native: TAA at the output's size.
    set(&mut renderer, |s| s.anti_aliasing = AntiAliasing::Taa);
    let native = converge(&mut renderer);
    // The plain stretch: TAA at two thirds, stretched by the composite.
    renderer.set_render_scale(1.0 / 1.5);
    assert_eq!(renderer.render_size(), (128, 85));
    let stretched = converge(&mut renderer);
    renderer.set_render_scale(1.0);
    // FSR 1 at the same render size.
    set(&mut renderer, upscaler(UpscalerQuality::Quality));
    assert!(renderer.spatial_upscaling());
    assert_eq!(renderer.render_size(), (128, 85));
    let fsr1 = converge(&mut renderer);
    assert_eq!((fsr1.width, fsr1.height), OUTPUT);
    save(&native, "fsr1_native_taa.png");
    save(&stretched, "fsr1_stretch.png");
    save(&fsr1, "fsr1_quality.png");

    let (native_contrast, stretch_contrast, fsr1_contrast) = (
        edge_contrast(&native),
        edge_contrast(&stretched),
        edge_contrast(&fsr1),
    );
    let (stretch_ssim, fsr1_ssim) = (ssim(&stretched, &native), ssim(&fsr1, &native));
    eprintln!(
        "Downlevel at 0.67: edge contrast native {native_contrast:.3}, stretch \
         {stretch_contrast:.3} ({:.0} %), FSR 1 {fsr1_contrast:.3} ({:.0} %); SSIM against \
         native: stretch {stretch_ssim:.4}, FSR 1 {fsr1_ssim:.4}",
        100.0 * stretch_contrast / native_contrast,
        100.0 * fsr1_contrast / native_contrast,
    );
    assert!(
        fsr1_contrast > stretch_contrast * 1.05,
        "FSR 1 keeps more edge contrast than the stretch: {fsr1_contrast} vs {stretch_contrast}"
    );
    assert!(
        fsr1_ssim > stretch_ssim,
        "FSR 1 is closer to native than the stretch: {fsr1_ssim} vs {stretch_ssim}"
    );
    // No sharpening is EASU alone, and still an upscale.
    set(&mut renderer, |s| {
        s.anti_aliasing = AntiAliasing::Fsr;
        s.upscaler_quality = UpscalerQuality::Quality;
        s.sharpness = 0.0;
    });
    let easu = converge(&mut renderer);
    assert_eq!((easu.width, easu.height), OUTPUT);
    assert!(edge_contrast(&easu) < fsr1_contrast, "RCAS sharpens");
    // Native quality draws at the output's size: nothing to upscale, TAA alone.
    set(&mut renderer, upscaler(UpscalerQuality::Native));
    assert_eq!(renderer.render_size(), OUTPUT);
    let at_native = converge(&mut renderer);
    assert_eq!(
        at_native.rgba8, native.rgba8,
        "FSR at Native is TAA at the output's size"
    );

    // A Full-tier device that cannot run a temporal upscaler takes the same path.
    renderer.set_tier(Tier::Full).unwrap();
    if renderer.caps().tier == Tier::Full && renderer.set_float_render_targets(false).is_ok() {
        set(&mut renderer, upscaler(UpscalerQuality::Quality));
        assert!(!renderer.upscaling());
        assert!(renderer.spatial_upscaling());
        let fallback = converge(&mut renderer);
        assert_eq!((fallback.width, fallback.height), OUTPUT);
        assert_eq!(renderer.render_size(), (128, 85));
        renderer.set_float_render_targets(true).unwrap();
    }
}

// ----- Cost --------------------------------------------------------------------------------------

/// The upscale pass's GPU time at 1920 x 1080 output, Quality, for the portable FSR and (where
/// it runs) DLSS, from the profiler's GPU scopes. A measurement rather than a check: run with
/// `cargo test -p ackee_render --test upscaling -- --ignored --nocapture upscale_cost`.
#[test]
#[ignore = "a measurement; run it on a quiet GPU with --ignored --nocapture"]
fn upscale_cost_at_1080p() {
    let _gpu = one_at_a_time();
    let _dlss = DlssAllowed::new();
    for backends in [
        ackee_render::wgpu::Backends::VULKAN,
        ackee_render::wgpu::Backends::DX12,
    ] {
        let instance = Renderer::create_instance_on(backends);
        let Ok(mut renderer) = pollster::block_on(Renderer::offscreen(&instance, None, 1920, 1080))
        else {
            eprintln!("no {backends:?} adapter");
            continue;
        };
        if !renderer.gpu_timing_supported() {
            eprintln!("{backends:?}: no timestamp queries");
            continue;
        }
        let world = edge_scene(&mut renderer);
        // The portable FSR's shaders do not build under FXC, which is what wgpu's D3D12
        // backend compiles with where DXC is not beside the binary (naga writes one of its
        // helper functions twice), so it is measured on Vulkan.
        let mut modes = Vec::new();
        if backends == ackee_render::wgpu::Backends::VULKAN {
            modes.push(AntiAliasing::Fsr);
        }
        if renderer.caps().dlss {
            modes.push(AntiAliasing::Dlss);
        }
        for mode in modes {
            set(&mut renderer, |s| {
                s.anti_aliasing = mode;
                s.upscaler_quality = UpscalerQuality::Quality;
            });
            for _ in 0..10 {
                render(&mut renderer, &world);
            }
            profile::set_enabled(true);
            profile::clear();
            for frame in 0..60 {
                profile::begin_frame(frame);
                render(&mut renderer, &world);
                profile::end_frame();
            }
            let frames = profile::frames();
            profile::set_enabled(false);
            let mut times: Vec<f64> = frames
                .iter()
                .flat_map(|f| f.scopes.iter())
                .filter(|s| s.thread == profile::GPU_THREAD && s.name == "GPU upscale")
                .map(|s| s.duration.as_secs_f64() * 1000.0)
                .collect();
            times.sort_by(f64::total_cmp);
            let median = times.get(times.len() / 2).copied().unwrap_or(f64::NAN);
            let mean = times.iter().sum::<f64>() / times.len().max(1) as f64;
            eprintln!(
                "{backends:?} {mode:?} Quality {:?} -> 1920x1080 ({}): upscale pass median \
                 {median:.3} ms, mean {mean:.3} ms over {} frames",
                renderer.render_size(),
                renderer.active_upscaler().unwrap_or("none"),
                times.len()
            );
        }
    }
}

/// The DLSS model switched while DLSS draws: the model asked for is kept, the feature is made
/// again in the next frame, and what runs is reported by name: the model asked for, or the
/// mode's default where NVIDIA's library did not take it. Every frame after a switch is still
/// close to native TAA.
///
/// Whether the library takes a model is the player's setting, not the engine's (the NVIDIA app can
/// choose one for every game), so only `ACKEE_DLSS_EXPECT_MODELS=1`, set on a machine where
/// nothing overrides it, holds the library to what was asked for.
fn the_dlss_model_switches_while_drawing(backends: ackee_render::wgpu::Backends) {
    use ackee_render::DlssModel;
    let _gpu = one_at_a_time();
    let _dlss = DlssAllowed::new();
    let Some((instance, mut renderer)) = dlss_renderer(backends) else {
        return;
    };
    let world = edge_scene(&mut renderer);
    let mut reference = pollster::block_on(Renderer::offscreen(
        &instance,
        None,
        DLSS_OUTPUT.0,
        DLSS_OUTPUT.1,
    ))
    .unwrap();
    let reference_world = edge_scene(&mut reference);
    set(&mut reference, |s| s.anti_aliasing = AntiAliasing::Taa);
    let native = (0..24)
        .map(|_| render(&mut reference, &reference_world))
        .last()
        .unwrap();

    set(&mut renderer, |s| {
        s.anti_aliasing = AntiAliasing::Dlss;
        s.upscaler_quality = UpscalerQuality::Quality;
    });
    assert_eq!(
        renderer.dlss_model(),
        DlssModel::Auto,
        "NVIDIA's choice until one is made"
    );
    assert_eq!(
        renderer.dlss_model_active(),
        None,
        "nothing runs before a frame"
    );
    for model in [
        DlssModel::Auto,
        DlssModel::Transformer2,
        DlssModel::Cnn,
        DlssModel::Transformer,
        DlssModel::Auto,
    ] {
        renderer.set_dlss_model(model);
        assert_eq!(renderer.dlss_model(), model);
        let started = std::time::Instant::now();
        render(&mut renderer, &world);
        let switched = started.elapsed();
        let started = std::time::Instant::now();
        render(&mut renderer, &world);
        let steady = started.elapsed();
        let frame = (0..22)
            .map(|_| render(&mut renderer, &world))
            .last()
            .unwrap();
        let active = renderer
            .dlss_model_active()
            .expect("DLSS draws, so a model runs");
        let similarity = ssim(&frame, &native);
        eprintln!(
            "{backends:?}: DLSS model {model:?} runs {active:?}; the switching frame took \
             {:.1} ms against {:.1} ms; SSIM against native TAA {similarity:.4}",
            switched.as_secs_f64() * 1e3,
            steady.as_secs_f64() * 1e3
        );
        // The first Transformer model is Quality's default.
        let expected = std::env::var_os("ACKEE_DLSS_EXPECT_MODELS").is_some();
        assert!(
            active == model || (active == DlssModel::Transformer && !expected),
            "{backends:?}: {active:?} runs for {model:?}"
        );
        assert!(similarity > 0.9, "SSIM against native TAA: {similarity}");
    }
    // TAA again: no DLSS draws, so no model runs, and the choice is kept for next time.
    set(&mut renderer, |s| s.anti_aliasing = AntiAliasing::Taa);
    render(&mut renderer, &world);
    assert_eq!(renderer.dlss_model_active(), None);
    assert_eq!(renderer.dlss_model(), DlssModel::Auto);
}

#[test]
fn the_dlss_model_switches_while_drawing_on_vulkan() {
    the_dlss_model_switches_while_drawing(ackee_render::wgpu::Backends::VULKAN);
}

#[test]
fn the_dlss_model_switches_while_drawing_on_d3d12() {
    if !cfg!(windows) {
        return;
    }
    the_dlss_model_switches_while_drawing(ackee_render::wgpu::Backends::DX12);
}

/// The DLSS pass's GPU time for each model at 2560 x 1440 and 3840 x 2160, in Quality, Performance
/// and Ultra Performance, from the profiler's `GPU upscale` scope. A measurement rather than a
/// check: run with
/// `cargo test --release -p ackee_render --test upscaling dlss_model_cost -- --ignored --nocapture`.
/// Each row says which model ran, since the NVIDIA app can replace the one asked for.
#[test]
#[ignore = "a measurement; run it on a quiet GPU with --ignored --nocapture"]
fn dlss_model_cost() {
    use ackee_render::DlssModel;
    let _gpu = one_at_a_time();
    let _dlss = DlssAllowed::new();
    let backends = ackee_render::wgpu::Backends::VULKAN;
    for output in [(2560, 1440), (3840, 2160)] {
        let instance = Renderer::create_instance_on(backends);
        let Ok(mut renderer) =
            pollster::block_on(Renderer::offscreen(&instance, None, output.0, output.1))
        else {
            eprintln!("no {backends:?} adapter");
            return;
        };
        if !renderer.gpu_timing_supported() || !renderer.caps().dlss {
            eprintln!("{backends:?}: no timestamp queries or no DLSS");
            return;
        }
        let world = edge_scene(&mut renderer);
        for quality in [
            UpscalerQuality::Quality,
            UpscalerQuality::Performance,
            UpscalerQuality::UltraPerformance,
        ] {
            set(&mut renderer, |s| {
                s.anti_aliasing = AntiAliasing::Dlss;
                s.upscaler_quality = quality;
            });
            for model in [
                DlssModel::Transformer,
                DlssModel::Transformer2,
                DlssModel::Cnn,
            ] {
                renderer.set_dlss_model(model);
                for _ in 0..10 {
                    render(&mut renderer, &world);
                }
                profile::set_enabled(true);
                profile::clear();
                for frame in 0..60 {
                    profile::begin_frame(frame);
                    render(&mut renderer, &world);
                    profile::end_frame();
                }
                let frames = profile::frames();
                profile::set_enabled(false);
                let mut times: Vec<f64> = frames
                    .iter()
                    .flat_map(|f| f.scopes.iter())
                    .filter(|s| s.thread == profile::GPU_THREAD && s.name == "GPU upscale")
                    .map(|s| s.duration.as_secs_f64() * 1000.0)
                    .collect();
                times.sort_by(f64::total_cmp);
                let median = times.get(times.len() / 2).copied().unwrap_or(f64::NAN);
                eprintln!(
                    "{output:?} {} from {:?}: {} asked for, {} ran, median {median:.3} ms over {} \
                     frames",
                    quality.label(),
                    renderer.render_size(),
                    model.label(),
                    renderer
                        .dlss_model_active()
                        .map_or("none", DlssModel::label),
                    times.len()
                );
            }
        }
    }
}

/// The guide buffers' view is Ray Reconstruction's: where FSR (or anything else) draws the
/// frame there are no guides, and the view says so in black.
#[test]
fn the_guide_buffers_view_is_black_without_ray_reconstruction() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = full_renderer() else {
        return;
    };
    renderer.set_debug_view(DebugView::GuideBuffers);
    assert!(DebugView::ALL.contains(&DebugView::GuideBuffers));
    let world = edge_scene(&mut renderer);
    for mode in [AntiAliasing::Fsr, AntiAliasing::Taa] {
        set(&mut renderer, |s| s.anti_aliasing = mode);
        let image = (0..2)
            .map(|_| render(&mut renderer, &world))
            .last()
            .unwrap();
        assert!(
            image
                .rgba8
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[..3] == [0, 0, 0]),
            "{mode:?}: the guide buffers' view is not black"
        );
    }
}
