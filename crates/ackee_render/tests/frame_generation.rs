//! Phase 22g: frame generation through the renderer. A renderer that presents shows a generated
//! frame between every two it draws, with the UI composited over both and never interpolated;
//! every other renderer draws exactly what it draws without it.
//!
//! These tests present through [`Renderer::recording`], the stand-in for a window that keeps
//! every image it is handed, so what a window would show can be read back and compared. The
//! windowed player's own test (`runtime/ackee_player/tests/frame_generation.rs`) opens a real
//! window.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set. The DLSS test skips where DLSS Frame Generation cannot run (no NVIDIA RTX 40 series
//! GPU, no `ackee_ngx.dll` built with the SDK, no `nvngx_dlssg.dll`, or hardware-accelerated GPU
//! scheduling off), unless `ACKEE_REQUIRE_DLSS=1` is set.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_render::{
    AntiAliasing, Camera, MaterialDesc, MaterialTemplate, MaterialTexture, MeshRenderer,
    PostSettings, PresentedImage, RenderCaps, RenderError, Renderer, TextureOptions, Tier,
    UpscalerQuality,
};
use ackee_scene::Transform;
use ackee_scene::ui::UiCanvas;

/// The output the tests draw at: 16:9, so the UI's 720 units tall are 0.2 of a pixel each and
/// the rectangles below land on whole pixels.
const OUTPUT: (u32, u32) = (256, 144);
/// The midpoint tests' output: large enough that the generator's one- and two-pixel fringes at
/// moving edges do not decide the score.
const MIDPOINT_OUTPUT: (u32, u32) = (640, 360);
/// How many frames a run draws.
const FRAMES: usize = 12;

/// The opaque rectangle, in UI units and in pixels (x0, y0, x1, y1).
const OPAQUE_UI: [f32; 4] = [100.0, 100.0, 300.0, 150.0];
const OPAQUE_PIXELS: [u32; 4] = [20, 20, 80, 50];
/// The translucent rectangle, likewise.
const TRANSLUCENT_UI: [f32; 4] = [900.0, 400.0, 250.0, 200.0];
const TRANSLUCENT_PIXELS: [u32; 4] = [180, 80, 230, 120];

/// These tests take turns on the GPU.
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn skip_without_adapter(error: RenderError) -> Option<Renderer> {
    match error {
        RenderError::NoAdapter(e) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        e => panic!("failed to create a renderer: {e}"),
    }
}

/// A Full-tier renderer of `make`'s, or `None` (with a message) where there is none: frame
/// generation is the Full tier's.
fn full(made: Result<Renderer, RenderError>) -> Option<Renderer> {
    let renderer = made.map_or_else(skip_without_adapter, Some)?;
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: frame generation needs the Full tier");
        return None;
    }
    Some(renderer)
}

fn recording() -> Option<Renderer> {
    recording_at(OUTPUT)
}

fn recording_at((width, height): (u32, u32)) -> Option<Renderer> {
    full(pollster::block_on(Renderer::recording(
        &Renderer::create_instance(),
        width,
        height,
    )))
}

fn headless() -> Option<Renderer> {
    headless_at(OUTPUT)
}

fn headless_at((width, height): (u32, u32)) -> Option<Renderer> {
    full(pollster::block_on(Renderer::headless(width, height)))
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

/// The moving scene: a checkered backdrop, and three cubes crossing it at different speeds and
/// depths, all unlit, seen by a camera that may pan.
struct Scene {
    world: World,
    cubes: [Entity; 3],
    camera: Entity,
    /// Whether the camera pans as well.
    pan: bool,
}

impl Scene {
    fn new(renderer: &mut Renderer, pan: bool) -> Self {
        let mut world = World::new();
        let camera = world.spawn_bundle((
            Transform::from_xyz(0.0, 0.0, 6.0),
            Camera {
                clear_color: [0.02, 0.02, 0.03, 1.0],
                ..Default::default()
            },
        ));
        // A 64 x 64 checker in two greys with a coloured stripe, so the flow has something to
        // match everywhere.
        let size = 64u32;
        let mut rgba8 = Vec::with_capacity((size * size * 4) as usize);
        for y in 0..size {
            for x in 0..size {
                let checker = ((x / 8) + (y / 8)) % 2 == 0;
                let value = if checker { 200 } else { 70 };
                let stripe = (x + 2 * y) % 32 < 3;
                rgba8.extend_from_slice(&match stripe {
                    true => [220, 120, 40, 255],
                    false => [value, value, value, 255],
                });
            }
        }
        let checker = renderer.upload_texture_with(
            &ImageData {
                width: size,
                height: size,
                rgba8,
            },
            TextureOptions::COLOR,
        );
        let backdrop = renderer.create_material(MaterialDesc {
            template: MaterialTemplate::Unlit,
            base_color_texture: Some(MaterialTexture {
                texture: checker,
                uv_set: 0,
            }),
            double_sided: true,
            ..Default::default()
        });
        let plane = renderer.upload_mesh(&MeshData::plane(16.0, 4.0));
        world.spawn_bundle((
            Transform {
                translation: Vec3::new(0.0, 0.0, -2.0),
                rotation: Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
                ..Default::default()
            },
            MeshRenderer {
                mesh: plane,
                material: backdrop,
            },
        ));
        let cube = renderer.upload_mesh(&MeshData::cube(1.0));
        let colours = [
            [0.9, 0.2, 0.2, 1.0],
            [0.2, 0.8, 0.3, 1.0],
            [0.3, 0.4, 0.95, 1.0],
        ];
        let cubes = colours.map(|base_color| {
            let material = renderer.create_material(MaterialDesc {
                template: MaterialTemplate::Unlit,
                base_color,
                ..Default::default()
            });
            world.spawn_bundle((
                Transform::default(),
                MeshRenderer {
                    mesh: cube,
                    material,
                },
            ))
        });
        let mut scene = Self {
            world,
            cubes,
            camera,
            pan,
        };
        scene.place(0.0);
        scene
    }

    /// Everything where it is at frame `t` (which may be halfway between two).
    fn place(&mut self, t: f32) {
        let speeds = [0.3, -0.2, 0.12];
        for (i, (&cube, speed)) in self.cubes.iter().zip(speeds).enumerate() {
            let transform = self.world.get_mut::<Transform>(cube).unwrap();
            transform.translation =
                Vec3::new(-1.6 + speed * t, 0.9 - 0.9 * i as f32, 0.4 * i as f32);
            transform.rotation = Quat::from_rotation_y(0.3 + 0.05 * t) * Quat::from_rotation_x(0.4);
        }
        let camera = self.world.get_mut::<Transform>(self.camera).unwrap();
        let x = if self.pan { 0.04 * t } else { 0.0 };
        *camera = Transform::from_xyz(x, 0.0, 6.0).looking_at(Vec3::new(x, 0.0, 0.0), Vec3::Y);
    }

    /// The UI: an opaque rectangle and a translucent one.
    fn add_ui(&mut self) {
        let mut canvas = UiCanvas::default();
        canvas.rect(OPAQUE_UI, [0.95, 0.85, 0.1, 1.0]);
        canvas.rect(TRANSLUCENT_UI, [0.1, 0.6, 0.9, 0.5]);
        self.world.insert_resource(canvas);
    }
}

fn inside(rect: [u32; 4], x: u32, y: u32) -> bool {
    (rect[0]..rect[2]).contains(&x) && (rect[1]..rect[3]).contains(&y)
}

/// Mean structural similarity of two images' luminance over 8×8 windows (as in the upscaling
/// tests).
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

/// Draws `FRAMES` frames of `scene` on a presenting renderer, presenting each frame's waiting
/// real frame after it as the windowed runner does, and returns everything presented.
fn present_run(renderer: &mut Renderer, scene: &mut Scene) -> Vec<PresentedImage> {
    for frame in 0..FRAMES {
        scene.place(frame as f32);
        renderer.render_world(&scene.world).unwrap();
        renderer.present_pending().unwrap();
    }
    renderer.take_presented_images()
}

/// The real frames of a run, in order.
fn real_frames(images: &[PresentedImage]) -> Vec<&ImageData> {
    images
        .iter()
        .filter(|presented| !presented.generated)
        .map(|presented| &presented.image)
        .collect()
}

/// A headless renderer with frame generation asked for draws exactly what one without it does,
/// presents nothing and says it cannot generate; the setting reads back as set.
#[test]
fn offscreen_renderers_store_the_setting_and_never_generate() {
    let _gpu = one_at_a_time();
    let (Some(mut asked), Some(mut plain)) = (headless(), headless()) else {
        return;
    };
    asked.set_frame_generation(true);
    assert!(asked.frame_generation());
    assert!(!asked.frame_generation_available());
    assert!(!plain.frame_generation());
    for renderer in [&mut asked, &mut plain] {
        set(renderer, AntiAliasing::Taa);
    }
    let mut scene_a = Scene::new(&mut asked, true);
    let mut scene_b = Scene::new(&mut plain, true);
    scene_a.add_ui();
    scene_b.add_ui();
    for frame in 0..FRAMES {
        scene_a.place(frame as f32);
        scene_b.place(frame as f32);
        asked.render_world(&scene_a.world).unwrap();
        plain.render_world(&scene_b.world).unwrap();
        let (a, b) = (asked.read_pixels().unwrap(), plain.read_pixels().unwrap());
        assert!(
            a.rgba8 == b.rgba8,
            "frame {frame} differs with the setting on"
        );
        assert!(!asked.has_pending_present());
    }
    assert_eq!(asked.presented_frames(), 0);
    assert_eq!(asked.frame_generator(), None);
    assert!(asked.take_presented_images().is_empty());
}

/// A presenting renderer shows a generated frame between every two it draws: the first frame
/// starts the generator over and shows once, every later one twice. Its real frames are the
/// frames it draws without frame generation: byte for byte outside the translucent UI, and within
/// a step of rounding inside it. Under the opaque UI both kinds of frame hold the UI's bytes.
fn presents_twice(anti_aliasing: AntiAliasing, name: &str) {
    let _gpu = one_at_a_time();
    let (Some(mut generating), Some(mut plain)) = (recording(), recording()) else {
        return;
    };
    assert!(generating.frame_generation_available());
    generating.set_frame_generation(true);
    set(&mut generating, anti_aliasing);
    set(&mut plain, anti_aliasing);
    let mut scene = Scene::new(&mut generating, true);
    scene.add_ui();
    let mut plain_scene = Scene::new(&mut plain, true);
    plain_scene.add_ui();

    let images = present_run(&mut generating, &mut scene);
    let reference = present_run(&mut plain, &mut plain_scene);
    assert_eq!(generating.frame_generator(), Some("fsr3 frame generation"));
    assert_eq!(images.len(), 2 * FRAMES - 1, "{name}");
    assert_eq!(generating.presented_frames(), (2 * FRAMES - 1) as u64);
    assert_eq!(generating.generated_frames(), (FRAMES - 1) as u64);
    assert_eq!(reference.len(), FRAMES);
    assert_eq!(plain.generated_frames(), 0);
    // Real, then generated and real in turn.
    for (i, presented) in images.iter().enumerate() {
        assert_eq!(presented.generated, i % 2 == 1, "{name}: present {i}");
    }
    let history: Vec<_> = generating.present_history().collect();
    assert_eq!(history.len(), 2 * FRAMES - 1);
    assert!(history.windows(2).all(|pair| pair[0].at <= pair[1].at));

    let real = real_frames(&images);
    let mut translucent_worst = 0u8;
    for (frame, (generated_run, plain_run)) in real.iter().zip(real_frames(&reference)).enumerate()
    {
        for y in 0..OUTPUT.1 {
            for x in 0..OUTPUT.0 {
                let (a, b) = (generated_run.pixel(x, y), plain_run.pixel(x, y));
                if inside(TRANSLUCENT_PIXELS, x, y) {
                    for c in 0..4 {
                        translucent_worst = translucent_worst.max(a[c].abs_diff(b[c]));
                    }
                } else {
                    assert_eq!(a, b, "{name}: real frame {frame} at ({x}, {y})");
                }
            }
        }
    }
    eprintln!("{name}: translucent UI differs by at most {translucent_worst} in the real frames");
    assert!(translucent_worst <= 1, "{name}: {translucent_worst}");

    let opaque = real[0].pixel(OPAQUE_PIXELS[0], OPAQUE_PIXELS[1]);
    for (i, presented) in images.iter().enumerate() {
        for y in OPAQUE_PIXELS[1]..OPAQUE_PIXELS[3] {
            for x in OPAQUE_PIXELS[0]..OPAQUE_PIXELS[2] {
                assert_eq!(
                    presented.image.pixel(x, y),
                    opaque,
                    "{name}: present {i} at ({x}, {y}) under the opaque UI"
                );
            }
        }
    }
    save(
        &images[images.len() - 2].image,
        &format!("fg_{name}_generated.png"),
    );
    save(
        &images[images.len() - 1].image,
        &format!("fg_{name}_real.png"),
    );
}

#[test]
fn a_presenting_renderer_shows_a_generated_frame_between_every_two_taa() {
    presents_twice(AntiAliasing::Taa, "taa");
}

/// Without TAA the pre-pass runs only because frame generation asks for it, which must not
/// change the frame it draws.
#[test]
fn a_presenting_renderer_shows_a_generated_frame_between_every_two_no_aa() {
    presents_twice(AntiAliasing::None, "none");
}

#[test]
fn a_presenting_renderer_shows_a_generated_frame_between_every_two_fsr() {
    presents_twice(AntiAliasing::Fsr, "fsr");
}

/// A 50/50 blend of two frames, byte by byte: what a generator that knew nothing of motion
/// would show.
fn blend(a: &ImageData, b: &ImageData) -> ImageData {
    ImageData {
        width: a.width,
        height: a.height,
        rgba8: a
            .rgba8
            .iter()
            .zip(&b.rgba8)
            .map(|(x, y)| (u16::from(*x) + u16::from(*y)).div_ceil(2) as u8)
            .collect(),
    }
}

/// Mean SSIMs against the true midpoints of a run: the generated frames', the nearer
/// neighbour's and a 50/50 blend's.
#[derive(Debug, Clone, Copy)]
struct MidpointScores {
    generated: f64,
    nearer_neighbour: f64,
    blend: f64,
}

/// Measures how near the generated frames come to the frame the renderer would draw halfway
/// between two frames, with the cubes moving and, with `pan`, the camera panning too. The
/// halfway frames come from a headless renderer stepping the scene by half frames. Every
/// generated frame must beat both of its neighbours and their 50/50 blend.
fn nearer_the_midpoint(pan: bool) -> Option<MidpointScores> {
    let _gpu = one_at_a_time();
    let (Some(mut generating), Some(mut truth)) =
        (recording_at(MIDPOINT_OUTPUT), headless_at(MIDPOINT_OUTPUT))
    else {
        return None;
    };
    generating.set_frame_generation(true);
    set(&mut generating, AntiAliasing::None);
    set(&mut truth, AntiAliasing::None);
    let mut scene = Scene::new(&mut generating, pan);
    let mut truth_scene = Scene::new(&mut truth, pan);
    let images = present_run(&mut generating, &mut scene);
    let real = real_frames(&images);
    let generated: Vec<&ImageData> = images
        .iter()
        .filter(|p| p.generated)
        .map(|p| &p.image)
        .collect();
    let mut totals = [0.0; 3];
    let mut compared = 0;
    // Generated frame k sits between real frames k and k + 1.
    for (k, generated) in generated.iter().enumerate() {
        truth_scene.place(k as f32 + 0.5);
        truth.render_world(&truth_scene.world).unwrap();
        let midpoint = truth.read_pixels().unwrap();
        let (g, before, after, blended) = (
            ssim(generated, &midpoint),
            ssim(real[k], &midpoint),
            ssim(real[k + 1], &midpoint),
            ssim(&blend(real[k], real[k + 1]), &midpoint),
        );
        eprintln!(
            "pan {pan}, generated frame {k}: SSIM {g:.4}; frame before {before:.4}, after \
             {after:.4}, blend {blended:.4}"
        );
        assert!(
            g > blended,
            "pan {pan}, generated frame {k}: {g:.4} against the blend's {blended:.4}"
        );
        assert!(
            g > before && g > after,
            "pan {pan}, generated frame {k}: {g:.4} against {before:.4} and {after:.4}"
        );
        totals[0] += g;
        totals[1] += before.max(after);
        totals[2] += blended;
        compared += 1;
        if k == 6 {
            save(generated, &format!("fg_pan{pan}_generated.png"));
            save(&midpoint, &format!("fg_pan{pan}_truth.png"));
            save(real[k], &format!("fg_pan{pan}_before.png"));
        }
    }
    let n = f64::from(compared);
    let scores = MidpointScores {
        generated: totals[0] / n,
        nearer_neighbour: totals[1] / n,
        blend: totals[2] / n,
    };
    eprintln!("pan {pan}: mean SSIM against the true midpoint: {scores:?}");
    // With no temporal filter, the real frames are the headless renderer's frames exactly, the
    // pre-pass frame generation asks for included.
    truth_scene.place((FRAMES - 1) as f32);
    truth.render_world(&truth_scene.world).unwrap();
    assert!(truth.read_pixels().unwrap().rgba8 == real[FRAMES - 1].rgba8);
    Some(scores)
}

/// With the cubes moving (about 15 pixels a frame at 640 x 360) and the camera still, the
/// generated frame is nearer the true midpoint than either neighbour. The margin is small: the
/// backdrop, which does not move, is most of the picture, and FSR 3's generator leaves a
/// fringe on the edge a moving object is about to cover. (At 256 x 144 and a few pixels a frame
/// that fringe costs as much as placing the cubes halfway gains, so this is measured larger.)
#[test]
fn the_generated_frame_is_nearer_the_midpoint_when_objects_move() {
    if let Some(scores) = nearer_the_midpoint(false) {
        assert!(
            scores.generated > scores.nearer_neighbour + 0.002,
            "{scores:?}"
        );
        assert!(scores.generated > scores.blend + 0.002, "{scores:?}");
    }
}

/// With the camera panning, the generated frame is nearer the true midpoint than either
/// neighbour, every frame.
#[test]
fn the_generated_frame_is_nearer_the_midpoint_when_the_camera_pans() {
    if let Some(scores) = nearer_the_midpoint(true) {
        assert!(
            scores.generated > scores.nearer_neighbour + 0.03,
            "{scores:?}"
        );
    }
}
/// Two renderers presenting the same frames present the same bytes, generated frames too: FSR 3's
/// generator is the engine's own shader.
#[test]
fn generated_frames_repeat_byte_for_byte() {
    let _gpu = one_at_a_time();
    let (Some(mut a), Some(mut b)) = (recording(), recording()) else {
        return;
    };
    let mut runs = Vec::new();
    for renderer in [&mut a, &mut b] {
        renderer.set_frame_generation(true);
        set(renderer, AntiAliasing::Taa);
        let mut scene = Scene::new(renderer, true);
        scene.add_ui();
        runs.push(present_run(renderer, &mut scene));
    }
    assert_eq!(runs[0].len(), runs[1].len());
    for (i, (x, y)) in runs[0].iter().zip(&runs[1]).enumerate() {
        assert_eq!(x.generated, y.generated);
        assert!(x.image.rgba8 == y.image.rgba8, "present {i} differs");
    }
}

/// A real frame nobody presented goes out at the top of the next frame; a resize drops the one
/// waiting and starts the generator over; turning frame generation off goes back to one present
/// a frame.
#[test]
fn pending_frames_resizes_and_turning_it_off() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = recording() else {
        return;
    };
    renderer.set_frame_generation(true);
    set(&mut renderer, AntiAliasing::Taa);
    let mut scene = Scene::new(&mut renderer, true);
    scene.add_ui();
    let mut draw = |renderer: &mut Renderer, frame: usize| {
        scene.place(frame as f32);
        renderer.render_world(&scene.world).unwrap();
    };
    // Nobody presents the waiting frames: each goes out before the next frame's.
    for frame in 0..4 {
        draw(&mut renderer, frame);
    }
    assert!(renderer.has_pending_present());
    let kinds: Vec<bool> = renderer
        .take_presented_images()
        .iter()
        .map(|p| p.generated)
        .collect();
    assert_eq!(kinds, [false, true, false, true, false, true]);
    assert!(renderer.present_pending().unwrap());
    assert!(!renderer.present_pending().unwrap(), "only once");

    // A resize drops the waiting frame and starts over at the new size.
    draw(&mut renderer, 4);
    assert!(renderer.has_pending_present());
    renderer.resize(192, 108);
    assert!(!renderer.has_pending_present());
    renderer.take_presented_images();
    draw(&mut renderer, 5);
    draw(&mut renderer, 6);
    renderer.present_pending().unwrap();
    let after: Vec<(bool, u32)> = renderer
        .take_presented_images()
        .iter()
        .map(|p| (p.generated, p.image.width))
        .collect();
    assert_eq!(after, [(false, 192), (true, 192), (false, 192)]);

    // Off: one present a frame, and the generator is let go.
    renderer.set_frame_generation(false);
    draw(&mut renderer, 7);
    draw(&mut renderer, 8);
    assert!(!renderer.has_pending_present());
    assert_eq!(renderer.frame_generator(), None);
    let kinds: Vec<bool> = renderer
        .take_presented_images()
        .iter()
        .map(|p| p.generated)
        .collect();
    assert_eq!(kinds, [false, false]);
}

// ----- DLSS Frame Generation through the renderer ----------------------------------------------

/// Asks for DLSS for the renderers a test makes while it holds this.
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

/// DLSS draws the frames and DLSS Frame Generation the ones between, on `backends`: the
/// generated frame is nearer the true midpoint than either neighbour is. The midpoints come from
/// a DLSS renderer stepping the scene by half frames.
fn dlss_generates(backends: ackee_render::wgpu::Backends) {
    ackee_core::log::init();
    let _gpu = one_at_a_time();
    let _dlss = DlssAllowed::new();
    let instance = Renderer::create_instance_on(backends);
    let made = pollster::block_on(Renderer::recording(&instance, 640, 360));
    let mut generating = match made {
        Ok(renderer) => renderer,
        Err(error) if std::env::var_os("ACKEE_REQUIRE_DLSS").is_none() => {
            eprintln!("skipping DLSS test: no {backends:?} adapter ({error})");
            return;
        }
        Err(error) => panic!("no {backends:?} renderer: {error}"),
    };
    if !generating.caps().dlss {
        let why = RenderCaps::why_no_dlss(
            generating.adapter(),
            generating.device(),
            generating.caps().tier,
        )
        .unwrap_or_default();
        assert!(
            std::env::var_os("ACKEE_REQUIRE_DLSS").is_none(),
            "ACKEE_REQUIRE_DLSS is set, but DLSS cannot run on {backends:?}: {why}"
        );
        eprintln!("skipping DLSS test on {backends:?}: {why}");
        return;
    }
    let mut truth = pollster::block_on(Renderer::offscreen(&instance, None, 640, 360)).unwrap();
    generating.set_frame_generation(true);
    set(&mut generating, AntiAliasing::Dlss);
    set(&mut truth, AntiAliasing::Dlss);
    let mut scene = Scene::new(&mut generating, true);
    scene.add_ui();
    let mut truth_scene = Scene::new(&mut truth, true);
    truth_scene.add_ui();

    let frames = 16;
    for frame in 0..frames {
        scene.place(frame as f32);
        generating.render_world(&scene.world).unwrap();
        generating.present_pending().unwrap();
    }
    let generator = generating.frame_generator();
    if generator != Some("dlss frame generation") {
        assert!(
            std::env::var_os("ACKEE_REQUIRE_DLSS").is_none(),
            "ACKEE_REQUIRE_DLSS is set, but DLSS Frame Generation did not start on {backends:?} \
             ({generator:?} draws; see the log for why)"
        );
        eprintln!(
            "skipping DLSS Frame Generation on {backends:?}: {generator:?} draws instead (see the \
             log for why)"
        );
        return;
    }
    assert_eq!(generating.active_upscaler(), Some("dlss"));
    let images = generating.take_presented_images();
    assert_eq!(images.len(), 2 * frames - 1);
    let real = real_frames(&images);
    let generated: Vec<&ImageData> = images
        .iter()
        .filter(|p| p.generated)
        .map(|p| &p.image)
        .collect();
    // The truth steps by halves from the start, so its history is as long as the run's.
    let mut midpoints = Vec::new();
    for half in 0..2 * frames - 1 {
        truth_scene.place(half as f32 * 0.5);
        truth.render_world(&truth_scene.world).unwrap();
        if half % 2 == 1 {
            midpoints.push(truth.read_pixels().unwrap());
        }
    }
    let (mut g_total, mut n_total, mut compared) = (0.0, 0.0, 0);
    for (k, generated) in generated.iter().enumerate().skip(3) {
        let g = ssim(generated, &midpoints[k]);
        let before = ssim(real[k], &midpoints[k]);
        let after = ssim(real[k + 1], &midpoints[k]);
        assert!(
            g > before && g > after,
            "{backends:?}, generated frame {k}: SSIM {g:.4} against {before:.4} and {after:.4}"
        );
        g_total += g;
        n_total += before.max(after);
        compared += 1;
    }
    eprintln!(
        "{backends:?}: DLSS Frame Generation against the true midpoint: SSIM {:.4}, the nearer \
         neighbour {:.4}",
        g_total / f64::from(compared),
        n_total / f64::from(compared)
    );
    // The UI is exact in DLSS's generated frames too.
    let (x0, y0) = (OPAQUE_PIXELS[0] * 640 / 256, OPAQUE_PIXELS[1] * 360 / 144);
    let opaque = real[0].pixel(x0, y0);
    for generated in &generated {
        for y in y0..y0 + 10 {
            for x in x0..x0 + 10 {
                assert_eq!(generated.pixel(x, y), opaque);
            }
        }
    }
    save(generated[generated.len() - 1], "fg_dlss_generated.png");
}

/// 28e: DLSS Super Resolution and Frame Generation spliced into the frame graph present byte
/// for byte what their older submitting path presents (`ACKEE_DLSS_SPLICE=off`), real and
/// generated frames alike, and submit nothing of the frame early. Two runs of the older path
/// are compared first, so a difference is the path's alone.
fn dlss_generation_splices(backends: ackee_render::wgpu::Backends) {
    ackee_core::log::init();
    let _gpu = one_at_a_time();
    let _dlss = DlssAllowed::new();
    let draw = |splice: bool| -> Option<(Vec<PresentedImage>, Vec<bool>)> {
        ackee_upscale::dlss::set_splicing(Some(splice));
        let instance = Renderer::create_instance_on(backends);
        let made = pollster::block_on(Renderer::recording(&instance, 640, 360));
        let drawn = match made {
            Ok(mut renderer) if renderer.caps().dlss => {
                renderer.set_frame_generation(true);
                set(&mut renderer, AntiAliasing::Dlss);
                let mut scene = Scene::new(&mut renderer, true);
                scene.add_ui();
                let mut early = Vec::new();
                for frame in 0..10 {
                    scene.place(frame as f32);
                    renderer.render_world(&scene.world).unwrap();
                    early.push(renderer.frame_submitted_early());
                    renderer.present_pending().unwrap();
                }
                (renderer.frame_generator() == Some("dlss frame generation"))
                    .then(|| (renderer.take_presented_images(), early))
            }
            _ => None,
        };
        ackee_upscale::dlss::set_splicing(None);
        drawn
    };
    let Some((submitting, submitting_early)) = draw(false) else {
        assert!(
            std::env::var_os("ACKEE_REQUIRE_DLSS").is_none(),
            "ACKEE_REQUIRE_DLSS is set, but DLSS Frame Generation cannot run on {backends:?}"
        );
        eprintln!("skipping on {backends:?}: DLSS Frame Generation does not run here");
        return;
    };
    // The first frame generates nothing (there is no frame before it to start from).
    assert!(
        submitting_early.iter().skip(1).all(|early| *early),
        "{backends:?}: ACKEE_DLSS_SPLICE=off submits the frame up to DLSS early"
    );
    let (again, _) = draw(false).expect("the renderer is still there");
    let images = |run: &[PresentedImage]| -> Vec<(bool, ImageData)> {
        run.iter()
            .map(|presented| (presented.generated, presented.image.clone()))
            .collect()
    };
    let deterministic = images(&again) == images(&submitting);
    let (spliced, spliced_early) = draw(true).expect("the renderer is still there");
    if spliced_early.iter().any(|early| *early) {
        assert_ne!(
            backends,
            ackee_render::wgpu::Backends::VULKAN,
            "Vulkan always splices"
        );
        eprintln!("{backends:?}: this ackee_ngx.dll is older than interface 6; D3D12 submits");
    }
    let (spliced, submitting) = (images(&spliced), images(&submitting));
    assert_eq!(spliced.len(), submitting.len());
    let differing = spliced
        .iter()
        .zip(&submitting)
        .filter(|(a, b)| a != b)
        .count();
    eprintln!(
        "{backends:?}: two submitting runs {}; spliced against submitting: {differing} of {} \
         presented frames differ",
        if deterministic {
            "are byte-identical"
        } else {
            "DIFFER"
        },
        spliced.len()
    );
    if deterministic {
        assert_eq!(differing, 0, "{backends:?}: splicing changes no frame");
    }
}

#[test]
fn dlss_frame_generation_splices_on_vulkan() {
    dlss_generation_splices(ackee_render::wgpu::Backends::VULKAN);
}

#[test]
fn dlss_frame_generation_splices_on_d3d12() {
    dlss_generation_splices(ackee_render::wgpu::Backends::DX12);
}

#[test]
fn dlss_frame_generation_through_the_renderer_on_vulkan() {
    dlss_generates(ackee_render::wgpu::Backends::VULKAN);
}

#[test]
fn dlss_frame_generation_through_the_renderer_on_d3d12() {
    dlss_generates(ackee_render::wgpu::Backends::DX12);
}

/// The low latency mode's markers around generating frames
/// ([ADR 0126](../../../docs/adr/0126-nvidia-reflex.md)), against a driver that writes down
/// what it is told: each rendered frame sends its simulation and draw markers once, a
/// generated frame's present is marked as one that belongs to no simulation of its own, under
/// the number of the frame it was made with and before that frame's own present, and the
/// engine's own measure runs to the real frame's present.
fn low_latency_markers_follow_generated_frames(pipelined: bool) {
    use ackee_render::LatencyMarker::{
        GeneratedPresentEnd, GeneratedPresentStart, InputSample, PresentEnd, PresentStart,
        RenderSubmitEnd, RenderSubmitStart, SimulationEnd, SimulationStart,
    };
    use ackee_render::low_latency::fake::FakeLatency;
    use std::sync::Arc;

    let _gpu = one_at_a_time();
    let Some(mut renderer) = recording() else {
        return;
    };
    let fake = Arc::new(FakeLatency::default());
    let low_latency = ackee_render::LowLatency::with_backend(Box::new(Arc::clone(&fake)));
    renderer.set_low_latency(Arc::clone(&low_latency));
    renderer.set_frame_generation(true);
    set(&mut renderer, AntiAliasing::Taa);
    let mut scene = Scene::new(&mut renderer, true);
    renderer.set_pipelined(pipelined).unwrap();
    for frame in 0..FRAMES {
        // What the windowed runner does around a frame.
        low_latency.sleep();
        let number = low_latency.begin_frame();
        low_latency.mark(InputSample, number);
        scene.place(frame as f32);
        renderer.render_world(&scene.world).unwrap();
        // A render thread presents the waiting real frame itself.
        if !pipelined {
            renderer.present_pending().unwrap();
        }
    }
    renderer.set_pipelined(false).unwrap();
    let images = renderer.take_presented_images();
    assert_eq!(images.len(), 2 * FRAMES - 1);

    let markers = fake.markers();
    for frame in 1..=FRAMES as u64 {
        let sent: Vec<_> = markers
            .iter()
            .filter(|(_, at)| *at == frame)
            .map(|(marker, _)| *marker)
            .collect();
        let mut expected = vec![
            SimulationStart,
            InputSample,
            SimulationEnd,
            RenderSubmitStart,
            RenderSubmitEnd,
        ];
        // The first frame starts the generator over and is shown alone.
        if frame > 1 {
            expected.extend([GeneratedPresentStart, GeneratedPresentEnd]);
        }
        expected.extend([PresentStart, PresentEnd]);
        assert_eq!(
            sent, expected,
            "frame {frame}, on a render thread: {pipelined}"
        );
    }
    let count = |wanted| {
        markers
            .iter()
            .filter(|(marker, _)| *marker == wanted)
            .count()
    };
    assert_eq!(count(PresentEnd), FRAMES);
    assert_eq!(count(GeneratedPresentEnd), FRAMES - 1);
    assert_eq!(fake.sleeps(), FRAMES, "one sleep a rendered frame");
    assert_eq!(low_latency.report().frame, FRAMES as u64);
    assert_eq!(low_latency.input_to_present_history().len(), FRAMES);
}

#[test]
fn low_latency_markers_follow_generated_frames_on_the_calling_thread() {
    low_latency_markers_follow_generated_frames(false);
}

#[test]
fn low_latency_markers_follow_generated_frames_on_a_render_thread() {
    low_latency_markers_follow_generated_frames(true);
}
