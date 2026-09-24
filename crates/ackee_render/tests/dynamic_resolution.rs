//! Phase 22h: dynamic resolution through the renderer. A renderer that presents moves its render
//! scale to hold a frame budget while the output stays the size it is; an upscaler keeps its
//! history across a change inside its pooled textures; and a renderer that does not present, or
//! is held, draws exactly what it draws with the setting off.
//!
//! The controller's own rules are unit-tested in `src/dynamic_resolution.rs`. Here the frame
//! times come from a source the test installs ([`Renderer::set_frame_time_source`]), except in
//! the one test that loads the GPU for real and reads its timestamps.
//!
//! These tests present through [`Renderer::recording`], the stand-in for a window. Skips
//! (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is
//! set; the upscaler tests skip below the Full tier, and the real-load test skips on a device
//! without timestamps inside encoders.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_render::{
    AntiAliasing, Camera, DynamicResolution, FrameTiming, MaterialDesc, MaterialTemplate,
    MeshRenderer, PostSettings, RenderError, Renderer, Tier, UpscalerQuality,
};
use ackee_scene::Transform;

/// The output the injected tests draw at.
const OUTPUT: (u32, u32) = (256, 144);

/// These tests take turns on the GPU.
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn made(result: Result<Renderer, RenderError>) -> Option<Renderer> {
    match result {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create a renderer: {e}"),
    }
}

fn recording_at((width, height): (u32, u32)) -> Option<Renderer> {
    made(pollster::block_on(Renderer::recording(
        &Renderer::create_instance(),
        width,
        height,
    )))
}

fn full(renderer: Option<Renderer>) -> Option<Renderer> {
    let renderer = renderer?;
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

fn set(renderer: &mut Renderer, anti_aliasing: AntiAliasing) {
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        anti_aliasing,
        upscaler_quality: UpscalerQuality::Quality,
        ..Default::default()
    });
}

/// Draws a frame and returns what the recording renderer presented for it.
fn present(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    let mut images = renderer.take_presented_images();
    assert_eq!(
        images.len(),
        1,
        "one image a frame without frame generation"
    );
    images.pop().unwrap().image
}

/// A frame time source whose cost is `per_frame` milliseconds (in thousandths, changeable
/// while it runs) times the fraction of the output's pixels drawn.
fn pixel_cost(per_frame: &Arc<AtomicU32>) -> ackee_render::dynamic_resolution::FrameTimeSource {
    let per_frame = per_frame.clone();
    Box::new(move |[width, height]| {
        let full = per_frame.load(Ordering::Relaxed) as f32 / 1000.0;
        full * (width * height) as f32 / (OUTPUT.0 * OUTPUT.1) as f32
    })
}

/// A bright unlit cube turned against a black background: all edges and no shading.
fn edge_scene(renderer: &mut Renderer) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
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

/// Mean structural similarity of two images' luminance over 8×8 windows (as in
/// `tests/upscaling.rs`).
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

/// Under an injected load the render size drops until the frame fits, the output never
/// changes, and the render size comes back to the top when the load goes. With FSR drawing, none
/// of the changes starts its history over: they are inside the pooled textures.
#[test]
fn the_render_size_follows_the_load_and_the_output_stays() {
    let _gpu = one_at_a_time();
    for anti_aliasing in [AntiAliasing::Fsr, AntiAliasing::Taa] {
        let Some(mut renderer) = full(recording_at(OUTPUT)) else {
            return;
        };
        let world = edge_scene(&mut renderer);
        set(&mut renderer, anti_aliasing);
        let budget = 10.0;
        renderer.set_dynamic_resolution_settings(DynamicResolution {
            budget_ms: budget,
            min: 0.5,
            max: 1.0,
        });
        renderer.set_dynamic_resolution(true);
        // 20 ms at full size: 0.7 of the scale (49% of the pixels) is the most that fits, and
        // the controller, which steps up only with a margin, settles at 0.65 or 0.7.
        let per_frame = Arc::new(AtomicU32::new(20_000));
        renderer.set_frame_time_source(Some(pixel_cost(&per_frame)));

        let mut sizes = Vec::new();
        for frame in 0..240 {
            if frame == 120 {
                // The load goes.
                per_frame.store(4_000, Ordering::Relaxed);
            }
            let image = present(&mut renderer, &world);
            assert_eq!((image.width, image.height), OUTPUT, "the output stays");
            assert_eq!(renderer.size(), OUTPUT);
            sizes.push(renderer.render_size());
        }
        assert!(renderer.dynamic_resolution_running());
        assert_eq!(
            renderer.dynamic_resolution_timing(),
            Some(FrameTiming::Injected)
        );
        let cost = |(w, h): (u32, u32)| 20.0 * (w * h) as f32 / (OUTPUT.0 * OUTPUT.1) as f32;
        let settled = sizes[119];
        eprintln!(
            "{anti_aliasing:?}: settled at {settled:?} ({:.2} ms of {budget}), back at {:?}; \
             {} changes, {} upscaler resets",
            cost(settled),
            sizes[239],
            renderer.dynamic_resolution_changes(),
            renderer.upscaler_resets(),
        );
        assert_eq!(sizes[0], OUTPUT, "it starts at the top");
        assert!(cost(settled) <= budget, "{settled:?} is over the budget");
        assert!(
            cost(settled) >= 0.85 * 0.85 * budget,
            "{settled:?} is far under the budget"
        );
        // Settled well within two seconds, and still.
        assert!(
            sizes[60..120].iter().all(|size| *size == settled),
            "{sizes:?}"
        );
        assert_eq!(sizes[239], OUTPUT, "back at the top: {:?}", &sizes[120..]);
        assert!(renderer.dynamic_resolution_changes() >= 2);
        if anti_aliasing == AntiAliasing::Fsr {
            assert_eq!(renderer.active_upscaler(), Some("fsr3"));
            assert_eq!(
                renderer.upscaler_resets(),
                1,
                "only the first frame starts the history"
            );
        }
    }
}

/// FSR keeps its history across a render size changed by dynamic resolution. A static scene is
/// converged at full scale; the load arrives and the first frame at the scale the controller
/// steps down to is kept. That frame, reconstructed from the history, is compared with the same
/// frame drawn from nothing (a new renderer's first frame at that scale, which is a reset)
/// against the scene converged at that scale: the history makes it much closer.
#[test]
fn fsr_keeps_its_history_across_a_size_change() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = full(recording_at(OUTPUT)) else {
        return;
    };
    let world = edge_scene(&mut renderer);
    set(&mut renderer, AntiAliasing::Fsr);
    renderer.set_dynamic_resolution_settings(DynamicResolution {
        budget_ms: 10.0,
        min: 0.5,
        max: 1.0,
    });
    renderer.set_dynamic_resolution(true);
    // 5 ms at full size: room to spare, so it stays at the top.
    let per_frame = Arc::new(AtomicU32::new(5_000));
    renderer.set_frame_time_source(Some(pixel_cost(&per_frame)));
    let mut before = None;
    for _ in 0..32 {
        before = Some(present(&mut renderer, &world));
    }
    let before = before.unwrap();
    assert_eq!(renderer.render_size(), OUTPUT);
    // 15 ms at full size: over the budget, so the scale steps down.
    per_frame.store(15_000, Ordering::Relaxed);
    let resets = renderer.upscaler_resets();
    let mut kept = None;
    for _ in 0..16 {
        let image = present(&mut renderer, &world);
        if renderer.render_size() != OUTPUT {
            kept = Some(image);
            break;
        }
    }
    let kept = kept.expect("the load moved the render size");
    let (size, scale) = (renderer.render_size(), renderer.render_scale());
    assert!(size.0 < OUTPUT.0 && size.1 < OUTPUT.1, "{size:?}");
    assert_eq!(
        renderer.upscaler_resets(),
        resets,
        "the change inside the pool did not reset the history"
    );
    save(&kept, "dynamic_resolution_kept.png");

    // The same frame from nothing: a renderer drawing its first frame at that scale.
    let Some(mut fresh) = recording_at(OUTPUT) else {
        return;
    };
    let fresh_world = edge_scene(&mut fresh);
    set(&mut fresh, AntiAliasing::Fsr);
    fresh.set_render_scale(scale);
    let reset = present(&mut fresh, &fresh_world);
    assert_eq!(fresh.render_size(), size);
    save(&reset, "dynamic_resolution_reset.png");
    // And converged at it.
    let converged = (0..32)
        .map(|_| present(&mut fresh, &fresh_world))
        .last()
        .unwrap();
    save(&converged, "dynamic_resolution_converged.png");

    // Against the scene as it was converged before the change, and as it converges at the new
    // scale: the frame drawn with the history is the converged picture carried over, and the
    // frame drawn from nothing is one jittered sample, aliased at every edge.
    for (name, reference) in [
        ("before the change", &before),
        ("converged there", &converged),
    ] {
        eprintln!(
            "at {size:?}, against the scene {name}: SSIM {:.4} and mean difference {:.3} with \
             the history kept, SSIM {:.4} and {:.3} from a reset",
            ssim(&kept, reference),
            mean_difference(&kept, reference),
            ssim(&reset, reference),
            mean_difference(&reset, reference),
        );
    }
    let (with_history, from_nothing) = (ssim(&kept, &before), ssim(&reset, &before));
    let (kept_off, reset_off) = (
        mean_difference(&kept, &before),
        mean_difference(&reset, &before),
    );
    assert!(
        (1.0 - with_history) < 0.6 * (1.0 - from_nothing),
        "the history made no difference: SSIM {with_history} against {from_nothing}"
    );
    assert!(
        kept_off < 0.6 * reset_off,
        "the history made no difference: {kept_off} against {reset_off}"
    );
    assert!(
        ssim(&kept, &converged) > ssim(&reset, &converged),
        "the frame drawn from nothing is closer to the converged one"
    );
}

fn mean_difference(a: &ImageData, b: &ImageData) -> f64 {
    a.rgba8
        .iter()
        .zip(&b.rgba8)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum::<u64>() as f64
        / a.rgba8.len() as f64
}

/// A renderer that does not present, and a presenting one that is held (a replay in a
/// window), draw exactly what they draw with dynamic resolution off, whatever the frame times
/// say.
#[test]
fn offscreen_and_held_renderers_keep_the_fixed_scale() {
    let _gpu = one_at_a_time();
    let draw = |renderer: &mut Renderer, dynamic: bool, recording: bool| -> Vec<ImageData> {
        let world = edge_scene(renderer);
        set(renderer, AntiAliasing::Taa);
        renderer.set_render_scale(0.75);
        renderer.set_dynamic_resolution(dynamic);
        renderer.set_dynamic_resolution_settings(DynamicResolution {
            budget_ms: 1.0,
            min: 0.25,
            max: 2.0,
        });
        // Far over any budget: were it running, the scale would drop to the floor.
        renderer.set_frame_time_source(Some(Box::new(|_| 500.0)));
        (0..60)
            .map(|_| {
                renderer.render_world(&world).unwrap();
                if recording {
                    renderer.take_presented_images().pop().unwrap().image
                } else {
                    renderer.read_pixels().unwrap()
                }
            })
            .collect()
    };
    let headless = |dynamic: bool| {
        let mut renderer = made(pollster::block_on(Renderer::headless(OUTPUT.0, OUTPUT.1)))?;
        let images = draw(&mut renderer, dynamic, false);
        assert!(!renderer.dynamic_resolution_running());
        assert_eq!(renderer.render_size(), (192, 108));
        assert_eq!(renderer.dynamic_resolution_scale(), 0.75);
        Some(images)
    };
    let Some(off) = headless(false) else {
        return;
    };
    let on = headless(true).unwrap();
    assert!(
        off == on,
        "a headless renderer drew differently with the setting on"
    );

    let held = |dynamic: bool| {
        let mut renderer = recording_at(OUTPUT).unwrap();
        renderer.hold_dynamic_resolution(true);
        let images = draw(&mut renderer, dynamic, true);
        assert!(!renderer.dynamic_resolution_running());
        assert_eq!(renderer.render_size(), (192, 108));
        images
    };
    assert!(
        held(false) == held(true),
        "a held renderer drew differently with the setting on"
    );

    // Unheld, the same recording renderer does move: the test above is not vacuous.
    let mut renderer = recording_at(OUTPUT).unwrap();
    draw(&mut renderer, true, true);
    assert!(renderer.dynamic_resolution_running());
    assert_eq!(renderer.dynamic_resolution_scale(), 0.25);
}

/// A real GPU load: layers of lit transparent cubes over the whole frame, each pixel shaded as
/// many times as there are layers, which costs in proportion to the pixels drawn. The budget is
/// set halfway between what a frame costs at full scale and at half scale, and the GPU's own
/// timestamps drive the scale: within 120 frames (two seconds at 60 Hz) the measured frame is
/// within the budget, and when the layers go the scale returns to the top.
#[test]
fn a_real_gpu_load_settles_within_the_budget_and_returns_to_max() {
    const OUTPUT: (u32, u32) = (1280, 720);
    let _gpu = one_at_a_time();
    let Some(mut renderer) = recording_at(OUTPUT) else {
        return;
    };
    set(&mut renderer, AntiAliasing::None);
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            clear_color: [0.1, 0.1, 0.12, 1.0],
            ..Default::default()
        },
    ));
    let cube = renderer.upload_mesh(&MeshData::cube(6.0));
    let glass = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Transparent,
        base_color: [0.6, 0.7, 0.8, 0.02],
        metallic: 0.0,
        roughness: 0.4,
        ..Default::default()
    });
    let mut layers: Vec<Entity> = Vec::new();
    let add_layers = |world: &mut World, layers: &mut Vec<Entity>, count: usize| {
        for _ in 0..count {
            let i = layers.len();
            layers.push(world.spawn_bundle((
                Transform {
                    scale: Vec3::splat(1.0 - i as f32 * 1e-4),
                    ..Default::default()
                },
                MeshRenderer {
                    mesh: cube,
                    material: glass,
                },
            )));
        }
    };
    renderer.set_dynamic_resolution(true);

    // What a frame costs with the scale pinned, measured by the GPU: the median of the last
    // frames' timestamps.
    let pinned = |renderer: &mut Renderer, world: &World, scale: f32| -> Option<f32> {
        renderer.set_dynamic_resolution_settings(DynamicResolution {
            budget_ms: 1000.0,
            min: scale,
            max: scale,
        });
        let mut times = Vec::new();
        for frame in 0..40 {
            renderer.render_world(world).unwrap();
            renderer.take_presented_images();
            if frame >= 16 {
                times.extend(renderer.frame_time_ms());
            }
        }
        times.sort_by(f32::total_cmp);
        times.get(times.len() / 2).copied()
    };
    pinned(&mut renderer, &world, 1.0);
    if renderer.dynamic_resolution_timing() != Some(FrameTiming::GpuTimestamps) {
        eprintln!("skipping: this device has no timestamps inside encoders");
        return;
    }
    // Enough layers that a full frame costs a few milliseconds on this GPU.
    let (mut high, mut low) = (0.0, 0.0);
    for count in [16, 32, 64, 128, 256] {
        let more = count - layers.len();
        add_layers(&mut world, &mut layers, more);
        high = pinned(&mut renderer, &world, 1.0).expect("frames were timed");
        low = pinned(&mut renderer, &world, 0.5).expect("frames were timed");
        eprintln!("{count} layers: {high:.2} ms at full scale, {low:.2} ms at half scale");
        if high >= 4.0 && high >= 1.8 * low {
            break;
        }
    }
    assert!(
        high >= 1.5 * low,
        "the load does not follow the pixels: {high} ms at full scale, {low} ms at half"
    );
    let budget = (high + low) / 2.0;

    // From the top, with the budget between the two.
    renderer.set_dynamic_resolution(false);
    renderer.render_world(&world).unwrap();
    renderer.take_presented_images();
    renderer.set_dynamic_resolution_settings(DynamicResolution {
        budget_ms: budget,
        min: 0.5,
        max: 1.0,
    });
    renderer.set_dynamic_resolution(true);
    let mut trace = Vec::new();
    for _ in 0..120 {
        renderer.render_world(&world).unwrap();
        renderer.take_presented_images();
        trace.push((
            renderer.dynamic_resolution_scale(),
            renderer.frame_time_ms(),
        ));
    }
    let settled: Vec<f32> = trace[90..].iter().filter_map(|(_, ms)| *ms).collect();
    let mut sorted = settled.clone();
    sorted.sort_by(f32::total_cmp);
    let median = sorted[sorted.len() / 2];
    let scale = trace.last().unwrap().0;
    eprintln!(
        "budget {budget:.2} ms: at frame 120 the scale is {scale:.2}, the last 30 frames' \
         median {median:.2} ms, after {} changes",
        renderer.dynamic_resolution_changes()
    );
    assert!(scale < 1.0, "the scale never came down: {trace:?}");
    assert!(
        median <= budget * 1.05,
        "{median} ms is over the {budget} ms budget: {trace:?}"
    );
    let late_changes = trace[90..].windows(2).filter(|p| p[0].0 != p[1].0).count();
    assert!(late_changes <= 2, "still moving: {trace:?}");

    // The load goes: back to the top within another 120 frames.
    for layer in layers.drain(..) {
        world.despawn(layer);
    }
    let mut back = None;
    for frame in 0..120 {
        renderer.render_world(&world).unwrap();
        renderer.take_presented_images();
        if renderer.dynamic_resolution_scale() == 1.0 {
            back = Some(frame);
            break;
        }
    }
    eprintln!("without the load: back at the top after {back:?} frames");
    assert!(back.is_some(), "the scale did not return to the top");
}

/// Frame generation and dynamic resolution together: the render size moves under the load
/// while a generated frame is still presented between every two real ones, at the output's
/// size, and the generator keeps generating across the changes.
#[test]
fn frame_generation_keeps_generating_while_the_render_size_moves() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = full(recording_at(OUTPUT)) else {
        return;
    };
    let world = edge_scene(&mut renderer);
    set(&mut renderer, AntiAliasing::Fsr);
    renderer.set_frame_generation(true);
    if !renderer.frame_generation_available() {
        eprintln!("skipping: this renderer cannot generate frames");
        return;
    }
    renderer.set_dynamic_resolution_settings(DynamicResolution {
        budget_ms: 10.0,
        min: 0.5,
        max: 1.0,
    });
    renderer.set_dynamic_resolution(true);
    let per_frame = Arc::new(AtomicU32::new(20_000));
    renderer.set_frame_time_source(Some(pixel_cost(&per_frame)));
    let mut sizes = std::collections::BTreeSet::new();
    for _ in 0..90 {
        renderer.render_world(&world).unwrap();
        renderer.present_pending().unwrap();
        sizes.insert(renderer.render_size());
    }
    let images = renderer.take_presented_images();
    let generated = images.iter().filter(|image| image.generated).count();
    eprintln!(
        "{} render sizes, {} images presented for 90 frames, {generated} generated",
        sizes.len(),
        images.len()
    );
    assert!(sizes.len() >= 3, "the render size did not move: {sizes:?}");
    assert!(
        images
            .iter()
            .all(|image| (image.image.width, image.image.height) == OUTPUT)
    );
    // Every frame generates but the first: a render size change is not a reason for the
    // generator to start over.
    assert_eq!(generated, 90 - 1);
    assert_eq!(images.len(), 2 * 90 - 1);
}
