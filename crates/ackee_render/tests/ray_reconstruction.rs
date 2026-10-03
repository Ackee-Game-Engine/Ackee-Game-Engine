//! Phase 22f: DLSS Ray Reconstruction denoising the traced reflections in the renderer.
//!
//! Skips (passes with a message) where Ray Reconstruction cannot run -- no NVIDIA GPU, no
//! `ackee_ngx.dll` of interface 2 built with the SDK and `nvngx_dlssd.dll` beside the test
//! binary, or no ray queries on the backend -- unless `ACKEE_REQUIRE_DLSS=1` is set. D3D12 traces
//! only with DXC beside the binary (`scripts/fetch-dxc.ps1`); without it the D3D12 half says so
//! and skips.
#![expect(
    unsafe_code,
    reason = "a test sets an environment variable the renderer reads"
)]

use std::path::PathBuf;

use ackee_asset::environment::{Environment, EnvironmentSettings, HdrImage};
use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_core::profile;
use ackee_ecs::{Entity, World};
use ackee_render::wgpu::Backends;
use ackee_render::{
    AntiAliasing, Camera, DirectionalLight, MaterialDesc, MeshRenderer, PostSettings,
    ReflectionMode, Reflections, RenderCaps, Renderer, UpscalerQuality,
};
use ackee_scene::Transform;

/// The output the tests draw at: NGX is not asked about small sizes.
const OUTPUT: (u32, u32) = (640, 360);

/// The floor's base colour and metalness.
const FLOOR_COLOUR: [f32; 4] = [0.5, 0.45, 0.4, 1.0];
const FLOOR_METALLIC: f32 = 0.8;
const FLOOR_ROUGHNESS: f32 = 0.45;

/// Where the camera stands, and what it looks at.
const EYE: Vec3 = Vec3::new(0.0, 1.4, 5.0);
const TARGET: Vec3 = Vec3::new(0.0, 0.7, 0.0);

/// The tests take turns on the GPU; DLSS is asked for while one holds this, and the D3D12
/// backend is kept off mesh shaders (see [`gpu`]).
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Asks for DLSS for the renderers made while it is held, and takes the request back after.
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

/// The GPU lock and DLSS asked for. With DXC beside the binary the D3D12 backend offers mesh
/// shaders, and naga's HLSL for the meshlet mesh shader declares a parameter twice, which DXC
/// refuses; these tests draw no meshlets, so the compute path stands in on every backend.
fn gpu() -> (std::sync::MutexGuard<'static, ()>, DlssAllowed) {
    let lock = one_at_a_time();
    // SAFETY: every test in this binary sets it to the same value, under the lock, before any
    // renderer reads it.
    unsafe { std::env::set_var("ACKEE_MESH_SHADERS", "off") };
    (lock, DlssAllowed::new())
}

fn required() -> bool {
    std::env::var_os("ACKEE_REQUIRE_DLSS").is_some()
}

/// A renderer on `backends` that can draw with Ray Reconstruction, with the instance it was
/// made on; `None` (with the reason) where it cannot, unless `ACKEE_REQUIRE_DLSS` asks for a
/// failure instead. D3D12 without ray queries (no DXC) always skips.
fn rr_renderer(backends: Backends, name: &str) -> Option<(ackee_render::wgpu::Instance, Renderer)> {
    let instance = Renderer::create_instance_on(backends);
    let renderer =
        match pollster::block_on(Renderer::offscreen(&instance, None, OUTPUT.0, OUTPUT.1)) {
            Ok(renderer) => renderer,
            Err(error) if !required() => {
                eprintln!("skipping on {name}: no adapter ({error})");
                return None;
            }
            Err(error) => panic!("no {name} renderer: {error}"),
        };
    if backends == Backends::DX12 && !renderer.caps().ray_query {
        eprintln!(
            "skipping on {name}: no ray queries (put DXC beside the test binary, \
             scripts/fetch-dxc.ps1)"
        );
        return None;
    }
    if !renderer.ray_reconstruction_available() {
        let why =
            RenderCaps::why_no_dlss(renderer.adapter(), renderer.device(), renderer.caps().tier)
                .or_else(|| {
                    RenderCaps::why_no_ray_reconstruction(renderer.adapter(), renderer.caps())
                })
                .unwrap_or_else(|| "ray tracing is switched off".to_owned());
        assert!(
            !required(),
            "ACKEE_REQUIRE_DLSS is set, but Ray Reconstruction cannot run on {name}: {why}"
        );
        eprintln!("skipping on {name}: {why}");
        return None;
    }
    Some((instance, renderer))
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

/// DLSS at Quality with traced reflections, and Ray Reconstruction on or off.
fn settings(ray_reconstruction: bool) -> PostSettings {
    PostSettings {
        bloom_intensity: 0.0,
        anti_aliasing: AntiAliasing::Dlss,
        upscaler_quality: UpscalerQuality::Quality,
        ray_reconstruction,
        reflections: Some(Reflections {
            mode: ReflectionMode::RayTraced,
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// A sky brighter overhead than at the horizon, with a warm band, so a rough floor reflects
/// something with structure and a mirror shows where it points.
fn sky() -> Environment {
    let (width, height) = (64u32, 32u32);
    let rgb = (0..height)
        .flat_map(|y| {
            (0..width).map(move |x| {
                let up = 1.0 - y as f32 / (height - 1) as f32;
                let band = if (8..12).contains(&(x % 32)) {
                    6.0
                } else {
                    0.0
                };
                [
                    0.08 + 0.3 * up + band,
                    0.1 + 0.3 * up + 0.4 * band,
                    0.14 + 0.4 * up,
                ]
            })
        })
        .collect();
    Environment::from_equirectangular(
        &HdrImage { width, height, rgb },
        EnvironmentSettings {
            skybox_size: 32,
            specular_size: 32,
            specular_mips: 5,
            samples: 64,
        },
    )
}

/// The roadmap's scene: a mirror sphere on a rough floor, with two coloured blocks for the two
/// to reflect, under a sky and a sun. Returns the world and the camera entity.
fn mirror_and_rough_floor(renderer: &mut Renderer) -> (World, Entity) {
    renderer.set_environment(Some(&sky()));
    let mut world = World::new();
    let camera = world.spawn_bundle((
        Transform::from_xyz(EYE.x, EYE.y, EYE.z).looking_at(TARGET, Vec3::Y),
        Camera {
            far: 100.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.4), Vec3::Y),
        DirectionalLight::default(),
    ));
    let plane = renderer.upload_mesh(&MeshData::plane(30.0, 4.0));
    let sphere = renderer.upload_mesh(&MeshData::sphere(0.8, 64, 48));
    let block = renderer.upload_mesh(&MeshData::cube(0.9));
    // Rough and metallic enough that what it reflects is most of what it shows: the noise a ray
    // a pixel leaves is then the floor's to lose.
    let floor = renderer.create_material(MaterialDesc {
        base_color: FLOOR_COLOUR,
        metallic: FLOOR_METALLIC,
        roughness: FLOOR_ROUGHNESS,
        ..Default::default()
    });
    let mirror = renderer.create_material(MaterialDesc {
        base_color: [0.95, 0.95, 0.95, 1.0],
        metallic: 1.0,
        roughness: 0.02,
        ..Default::default()
    });
    let red = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.1, 0.05, 1.0],
        emissive: [8.0, 0.6, 0.3],
        ..Default::default()
    });
    let blue = renderer.create_material(MaterialDesc {
        base_color: [0.05, 0.2, 0.9, 1.0],
        emissive: [0.3, 1.2, 8.0],
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: plane,
            material: floor,
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.8, 0.0),
        MeshRenderer {
            mesh: sphere,
            material: mirror,
        },
    ));
    for (x, material) in [(-1.9, red), (1.9, blue)] {
        world.spawn_bundle((
            Transform {
                translation: Vec3::new(x, 0.45, -0.6),
                rotation: Quat::from_rotation_y(0.5),
                ..Default::default()
            },
            MeshRenderer {
                mesh: block,
                material,
            },
        ));
    }
    (world, camera)
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

fn luma(image: &ImageData, x: u32, y: u32) -> f64 {
    let p = image.pixel(x, y);
    0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
}

/// The floor in front of the sphere and between the blocks: rough, traced, and nothing but
/// floor in any of the frames (the camera moves a little in the motion test).
fn floor_region() -> (std::ops::Range<u32>, std::ops::Range<u32>) {
    let (w, h) = OUTPUT;
    (w * 3 / 10..w * 7 / 10, h * 80 / 100..h * 95 / 100)
}

/// The mean over the floor of each pixel's variance from frame to frame, in 8-bit luma levels
/// squared: what a static camera sees of the noise that is left.
fn temporal_variance(frames: &[ImageData]) -> f64 {
    let (xs, ys) = floor_region();
    let n = frames.len() as f64;
    let mut total = 0.0;
    let mut pixels = 0.0;
    for y in ys {
        for x in xs.clone() {
            let values: Vec<f64> = frames.iter().map(|f| luma(f, x, y)).collect();
            let mean = values.iter().sum::<f64>() / n;
            total += values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0);
            pixels += 1.0;
        }
    }
    total / pixels
}

/// Mean structural similarity of two images' luminance over 8×8 windows (as in
/// `tests/upscaling.rs`).
fn ssim(a: &ImageData, b: &ImageData) -> f64 {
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

/// A static camera: once both have settled, the rough floor flickers less from frame to frame
/// under Ray Reconstruction than under Super Resolution with the engine's denoiser -- the
/// roadmap's check. The guides carry what the module documentation says they do.
fn converges_with_less_noise(backends: Backends, name: &str) {
    let _gpu = gpu();
    let Some((_instance, mut renderer)) = rr_renderer(backends, name) else {
        return;
    };
    let (world, _) = mirror_and_rough_floor(&mut renderer);
    let mut measure = |ray_reconstruction: bool| {
        renderer.set_post_settings(settings(ray_reconstruction));
        for _ in 0..48 {
            render(&mut renderer, &world);
        }
        assert_eq!(
            renderer.ray_reconstruction_active(),
            ray_reconstruction,
            "{name}: Ray Reconstruction draws exactly when it is asked for"
        );
        assert_eq!(renderer.active_upscaler(), Some("dlss"));
        let frames: Vec<ImageData> = (0..24).map(|_| render(&mut renderer, &world)).collect();
        (temporal_variance(&frames), frames)
    };
    let (sr_noise, sr_frames) = measure(false);
    let (rr_noise, rr_frames) = measure(true);
    let (sr_last, rr_last) = (sr_frames.last().unwrap(), rr_frames.last().unwrap());
    save(sr_last, &format!("rr_static_sr_{name}.png"));
    save(rr_last, &format!("rr_static_rr_{name}.png"));
    let agreement = ssim(rr_last, sr_last);
    eprintln!(
        "{name}: floor variance frame to frame (luma levels squared), static camera: \
         SR + denoiser {sr_noise:.3}, Ray Reconstruction {rr_noise:.3}; SSIM between the two \
         {agreement:.4}; render size {:?}",
        renderer.render_size()
    );
    // The same scene either way: the reflections are denoised, not changed.
    assert!(
        agreement > 0.85,
        "{name}: RR against SR SSIM {agreement:.4}"
    );

    // The guides of the last frame.
    let guides = renderer
        .read_ray_reconstruction_guides()
        .unwrap()
        .expect("a frame drew with Ray Reconstruction");
    let (width, height) = renderer.render_size();
    assert_eq!(
        (guides.diffuse_albedo.width, guides.diffuse_albedo.height),
        (width, height)
    );
    let hit = |x: u32, y: u32| guides.hit_distance[(y * width + x) as usize];
    save(
        &guides.diffuse_albedo,
        &format!("rr_guide_diffuse_{name}.png"),
    );
    save(
        &guides.specular_albedo,
        &format!("rr_guide_specular_{name}.png"),
    );
    // The hit distance as grey: white at the surface, black at ten metres and for the sky.
    let mut distances = guides.diffuse_albedo.clone();
    let pixels = distances.rgba8.as_chunks_mut::<4>().0;
    for (pixel, &d) in pixels.iter_mut().zip(&guides.hit_distance) {
        let grey = (255.0 * (1.0 - (d / 10.0).clamp(0.0, 1.0))) as u8;
        *pixel = [grey, grey, grey, 255];
    }
    save(&distances, &format!("rr_guide_hit_distance_{name}.png"));
    // The top row is sky: NVIDIA's values.
    let sky_diffuse = guides.diffuse_albedo.pixel(width / 2, 0);
    let sky_specular = guides.specular_albedo.pixel(width / 2, 0);
    assert!(
        sky_diffuse[..3].iter().all(|&c| c.abs_diff(128) <= 1),
        "{sky_diffuse:?}"
    );
    assert_eq!(&sky_specular[..3], &[0, 0, 0]);
    assert_eq!(hit(width / 2, 0), ackee_upscale::dlss::SKY_HIT_DISTANCE);
    // The mirror, below its middle: a metal, so no diffuse albedo and a bright specular one,
    // and its rays go down to the floor a metre or so away.
    let (sx, sy) = (width / 2, height * 58 / 100);
    let mirror_diffuse = guides.diffuse_albedo.pixel(sx, sy);
    let mirror_specular = guides.specular_albedo.pixel(sx, sy);
    assert!(
        mirror_diffuse[..3].iter().all(|&c| c < 8),
        "{mirror_diffuse:?}"
    );
    assert!(
        mirror_specular[..3].iter().all(|&c| c > 200),
        "{mirror_specular:?}"
    );
    // The floor: its colour times what is not metal, and a mostly metallic specular albedo.
    let (fx, fy) = (width / 2, height * 90 / 100);
    let floor_diffuse = guides.diffuse_albedo.pixel(fx, fy);
    let floor_specular = guides.specular_albedo.pixel(fx, fy);
    for (channel, colour) in floor_diffuse[..3].iter().zip(FLOOR_COLOUR) {
        let expected = f64::from(colour * (1.0 - FLOOR_METALLIC));
        assert!(
            (f64::from(*channel) / 255.0 - expected).abs() < 0.02,
            "{floor_diffuse:?}"
        );
    }
    assert!(
        floor_specular[..3].iter().all(|&c| (60..200).contains(&c)),
        "{floor_specular:?}"
    );
    let traced_floor = (0..width)
        .map(|x| hit(x, fy))
        .filter(|&d| d < ackee_upscale::dlss::SKY_HIT_DISTANCE)
        .count();
    eprintln!(
        "{name}: guides at the mirror {mirror_diffuse:?} / {mirror_specular:?} hit {:.2} m, \
         at the floor {floor_diffuse:?} / {floor_specular:?}, {traced_floor} of {width} floor \
         rays hit something",
        hit(sx, sy)
    );
    assert!(
        (0.1..10.0).contains(&hit(sx, sy)),
        "the mirror's ray hits the floor"
    );
    // The specular motion NGX is handed: every pixel's, and with nothing in the scene moving
    // and the camera held still for seventy frames, none of it moves.
    assert_eq!(
        guides.specular_motion.len(),
        (width * height) as usize,
        "{name}: a specular motion a pixel"
    );
    let still = guides
        .specular_motion
        .iter()
        .map(|m| m[0].abs().max(m[1].abs()))
        .fold(0.0f32, f32::max);
    assert!(
        still < 1e-4,
        "{name}: a still camera's reflections moved by {still} NDC"
    );
    assert!(
        rr_noise < sr_noise,
        "{name}: Ray Reconstruction leaves more temporal noise on the rough floor \
         ({rr_noise:.3}) than SR with the denoiser ({sr_noise:.3})"
    );
}

#[test]
fn ray_reconstruction_converges_with_less_noise_on_vulkan() {
    converges_with_less_noise(Backends::VULKAN, "Vulkan");
}

#[test]
fn ray_reconstruction_converges_with_less_noise_on_d3d12() {
    if !cfg!(windows) {
        return;
    }
    converges_with_less_noise(Backends::DX12, "Dx12");
}

/// Where the camera is `frame` frames into a slow move: a quarter turn of a degree and two
/// centimetres sideways a frame, about a metre a second at 60 Hz.
/// 28e: Ray Reconstruction spliced into the frame graph draws byte for byte what its older
/// submitting path draws (`ACKEE_DLSS_SPLICE=off`), and submits nothing of the frame early.
/// Two runs of the older path are compared first, so a difference is the path's alone.
fn splices_and_draws_what_submitting_draws(backends: Backends, name: &str) {
    let _gpu = gpu();
    let draw = |splice: bool| -> Option<(Vec<ImageData>, Vec<bool>)> {
        ackee_upscale::dlss::set_splicing(Some(splice));
        let drawn = rr_renderer(backends, name).map(|(_instance, mut renderer)| {
            let (world, _) = mirror_and_rough_floor(&mut renderer);
            renderer.set_post_settings(settings(true));
            let mut early = Vec::new();
            let frames: Vec<ImageData> = (0..16)
                .map(|_| {
                    let frame = render(&mut renderer, &world);
                    early.push(renderer.frame_submitted_early());
                    frame
                })
                .collect();
            assert!(renderer.ray_reconstruction_active(), "{name}: RR draws");
            (frames, early)
        });
        ackee_upscale::dlss::set_splicing(None);
        drawn
    };
    let Some((submitting, submitting_early)) = draw(false) else {
        return;
    };
    assert!(
        submitting_early.iter().all(|early| *early),
        "{name}: ACKEE_DLSS_SPLICE=off submits the frame up to Ray Reconstruction early"
    );
    let (again, _) = draw(false).expect("the renderer is still there");
    let deterministic = again == submitting;
    let (spliced, spliced_early) = draw(true).expect("the renderer is still there");
    if spliced_early.iter().any(|early| *early) {
        assert_ne!(backends, Backends::VULKAN, "Vulkan always splices");
        eprintln!("{name}: this ackee_ngx.dll is older than interface 6; D3D12 still submits");
    }
    let differing = spliced
        .iter()
        .zip(&submitting)
        .filter(|(a, b)| a != b)
        .count();
    eprintln!(
        "{name}: two submitting runs {}; spliced against submitting: {differing} of {} \
         frames differ",
        if deterministic {
            "are byte-identical"
        } else {
            "DIFFER"
        },
        spliced.len()
    );
    if deterministic {
        assert_eq!(differing, 0, "{name}: splicing changes no frame");
    }
}

#[test]
fn ray_reconstruction_splices_and_draws_what_submitting_draws_on_vulkan() {
    splices_and_draws_what_submitting_draws(Backends::VULKAN, "Vulkan");
}

#[test]
fn ray_reconstruction_splices_and_draws_what_submitting_draws_on_d3d12() {
    if !cfg!(windows) {
        return;
    }
    splices_and_draws_what_submitting_draws(Backends::DX12, "D3D12");
}

fn moving_eye(frame: u32) -> Transform {
    let angle = 0.004 * frame as f32;
    let offset = Vec3::new(0.02 * frame as f32, 0.0, 0.0);
    let eye = Quat::from_rotation_y(angle) * EYE + offset;
    Transform::from_xyz(eye.x, eye.y, eye.z).looking_at(TARGET + offset, Vec3::Y)
}

/// A slow camera move: the frame at the end of it is close to the same view held still until
/// it converged, so the reconstruction follows the reflections rather than smearing them.
/// Super Resolution with the engine's denoiser is measured beside it for the record.
fn follows_a_moving_camera(backends: Backends, name: &str) {
    ackee_core::log::init();
    let _gpu = gpu();
    let Some((instance, mut renderer)) = rr_renderer(backends, name) else {
        return;
    };
    let (mut world, camera) = mirror_and_rough_floor(&mut renderer);
    const FRAMES: u32 = 40;
    let mut run = |ray_reconstruction: bool| -> (ImageData, ImageData, f64) {
        renderer.set_post_settings(settings(ray_reconstruction));
        // Settled at the start, then moving.
        *world.get_mut::<Transform>(camera).unwrap() = moving_eye(0);
        for _ in 0..32 {
            render(&mut renderer, &world);
        }
        let mut moved = None;
        for frame in 1..=FRAMES {
            *world.get_mut::<Transform>(camera).unwrap() = moving_eye(frame);
            moved = Some(render(&mut renderer, &world));
        }
        assert_eq!(renderer.ray_reconstruction_active(), ray_reconstruction);
        let moved = moved.unwrap();
        // The reference: a renderer of its own, still at the end of the move for long enough to
        // converge.
        let mut still =
            pollster::block_on(Renderer::offscreen(&instance, None, OUTPUT.0, OUTPUT.1)).unwrap();
        let (mut reference_world, reference_camera) = mirror_and_rough_floor(&mut still);
        *reference_world
            .get_mut::<Transform>(reference_camera)
            .unwrap() = moving_eye(FRAMES);
        still.set_post_settings(settings(ray_reconstruction));
        let reference = (0..64)
            .map(|_| render(&mut still, &reference_world))
            .last()
            .unwrap();
        let similarity = ssim(&moved, &reference);
        (moved, reference, similarity)
    };
    let (sr_moved, _, sr_similarity) = run(false);
    let (rr_moved, rr_reference, rr_similarity) = run(true);
    // The last frame of the move handed NGX the reflections' own motion. The camera moved
    // that frame, so everything but the sky did; the sky's is zero, as NVIDIA's guide asks;
    // and it is the pre-pass's NDC motion, a fraction of the screen a frame, not pixels.
    let guides = renderer
        .read_ray_reconstruction_guides()
        .unwrap()
        .expect("a frame drew with Ray Reconstruction");
    let (width, height) = renderer.render_size();
    let motion = |x: u32, y: u32| guides.specular_motion[(y * width + x) as usize];
    assert_eq!(motion(width / 2, 0), [0.0, 0.0], "{name}: the sky's");
    let mut surface = 0;
    let mut moving = 0;
    for y in height / 2..height {
        for x in 0..width {
            let [mx, my] = motion(x, y);
            assert!(
                mx.is_finite() && my.is_finite() && mx.abs() < 0.1 && my.abs() < 0.1,
                "{name}: specular motion {:?} at ({x}, {y})",
                [mx, my]
            );
            surface += 1;
            if mx.abs().max(my.abs()) > 1e-4 {
                moving += 1;
            }
        }
    }
    // The mirror and the floor across the bottom half.
    eprintln!("{name}: {moving} of {surface} pixels' reflections moved on the last frame");
    assert!(
        moving * 10 > surface * 9,
        "{name}: only {moving} of {surface} reflections moved under a moving camera"
    );
    save(&sr_moved, &format!("rr_moving_sr_{name}.png"));
    save(&rr_moved, &format!("rr_moving_rr_{name}.png"));
    save(&rr_reference, &format!("rr_moving_reference_{name}.png"));
    eprintln!(
        "{name}: after a {FRAMES}-frame camera move, SSIM against the same view converged: \
         Ray Reconstruction {rr_similarity:.4}, SR + denoiser {sr_similarity:.4}"
    );
    assert!(
        rr_similarity > 0.9,
        "{name}: Ray Reconstruction smears under a moving camera: SSIM {rr_similarity:.4}"
    );
}

#[test]
fn ray_reconstruction_follows_a_moving_camera_on_vulkan() {
    follows_a_moving_camera(Backends::VULKAN, "Vulkan");
}

#[test]
fn ray_reconstruction_follows_a_moving_camera_on_d3d12() {
    if !cfg!(windows) {
        return;
    }
    follows_a_moving_camera(Backends::DX12, "Dx12");
}

/// Nothing of Ray Reconstruction is made until a frame draws with it: not with DLSS alone, not
/// with traced reflections under TAA, not with the setting off. When it is on, what it made
/// stays, and turning it off goes back to Super Resolution with the engine's denoiser. What the
/// machine can do is what `upscaler_available_ray_reconstruction` reads.
#[test]
fn nothing_is_made_until_a_frame_uses_it() {
    let _gpu = gpu();
    // Both backends, as every renderer test that takes one (Phase 28a).
    for (backends, name) in [(Backends::VULKAN, "Vulkan"), (Backends::DX12, "Dx12")] {
        let Some((_instance, mut renderer)) = rr_renderer(backends, name) else {
            continue;
        };
        assert!(
            renderer.caps().ray_reconstruction && renderer.caps().dlss,
            "{name}"
        );
        let (world, _) = mirror_and_rough_floor(&mut renderer);
        let frames = |renderer: &mut Renderer, settings: PostSettings| {
            renderer.set_post_settings(settings);
            for _ in 0..3 {
                render(renderer, &world);
            }
        };
        frames(
            &mut renderer,
            PostSettings {
                anti_aliasing: AntiAliasing::Taa,
                ..settings(true)
            },
        );
        frames(
            &mut renderer,
            PostSettings {
                reflections: None,
                ..settings(true)
            },
        );
        frames(&mut renderer, settings(false));
        assert!(!renderer.ray_reconstruction_active());
        assert!(
            !renderer.ray_reconstruction_resources(),
            "a renderer that never drew with Ray Reconstruction made some of it"
        );
        assert!(renderer.read_ray_reconstruction_guides().unwrap().is_none());

        frames(&mut renderer, settings(true));
        assert!(renderer.ray_reconstruction_active());
        assert!(renderer.ray_reconstruction_resources());
        frames(&mut renderer, settings(false));
        assert!(!renderer.ray_reconstruction_active());
        assert_eq!(renderer.active_upscaler(), Some("dlss"));

        // Ray tracing switched off takes it away, as the name reads.
        renderer.set_ray_tracing(false).unwrap();
        assert!(!renderer.ray_reconstruction_available());
        frames(&mut renderer, settings(true));
        assert!(!renderer.ray_reconstruction_active());
        renderer.set_ray_tracing(true).unwrap();
        // As does DLSS switched off.
        renderer.set_dlss(false).unwrap();
        assert!(!renderer.ray_reconstruction_available());
        frames(&mut renderer, settings(true));
        assert!(!renderer.ray_reconstruction_active());
        renderer.set_dlss(true).unwrap();
        assert!(renderer.ray_reconstruction_available());
    }
}

// ----- Cost --------------------------------------------------------------------------------------

/// The GPU time of the passes Ray Reconstruction changes, at 1920 x 1080 output, Quality: the
/// trace, the engine's denoiser (inside the trace's pass), the pre-pass, the guides and the
/// upscale, for Super Resolution and for Ray Reconstruction. A measurement rather than a check:
/// `cargo test -p ackee_render --test ray_reconstruction -- --ignored --nocapture cost`.
#[test]
#[ignore = "a measurement; run it on a quiet GPU with --ignored --nocapture"]
fn ray_reconstruction_cost_at_1080p() {
    let _gpu = gpu();
    for (backends, name) in [(Backends::VULKAN, "Vulkan"), (Backends::DX12, "Dx12")] {
        let instance = Renderer::create_instance_on(backends);
        let Ok(mut renderer) = pollster::block_on(Renderer::offscreen(&instance, None, 1920, 1080))
        else {
            eprintln!("no {name} adapter");
            continue;
        };
        if !renderer.ray_reconstruction_available() || !renderer.gpu_timing_supported() {
            eprintln!("{name}: no Ray Reconstruction or no timestamp queries");
            continue;
        }
        let (world, _) = mirror_and_rough_floor(&mut renderer);
        for ray_reconstruction in [false, true] {
            renderer.set_post_settings(settings(ray_reconstruction));
            for _ in 0..20 {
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
            let median = |pass: &str| {
                let scope = format!("GPU {pass}");
                let mut times: Vec<f64> = frames
                    .iter()
                    .flat_map(|f| f.scopes.iter())
                    .filter(|s| s.thread == profile::GPU_THREAD && s.name == scope)
                    .map(|s| s.duration.as_secs_f64() * 1000.0)
                    .collect();
                times.sort_by(f64::total_cmp);
                times.get(times.len() / 2).copied().unwrap_or(0.0)
            };
            let passes = [
                "depth and motion",
                "ray-traced reflections",
                "ray reconstruction guides",
                "upscale",
            ];
            let times: Vec<f64> = passes.iter().map(|pass| median(pass)).collect();
            let label = if ray_reconstruction {
                "Ray Reconstruction"
            } else {
                "SR + denoiser"
            };
            eprintln!(
                "{name} {label} at {:?} -> 1920x1080: {} = {:.3} ms",
                renderer.render_size(),
                passes
                    .iter()
                    .zip(&times)
                    .map(|(pass, ms)| format!("{pass} {ms:.3} ms"))
                    .collect::<Vec<_>>()
                    .join(", "),
                times.iter().sum::<f64>()
            );
            assert_eq!(renderer.ray_reconstruction_active(), ray_reconstruction);
        }
    }
}

/// The guide buffers' debug view shows what Ray Reconstruction is handed, in quadrants: the
/// diffuse albedo top left, the specular albedo top right, the reflection rays' hit distance
/// bottom left, and black bottom right.
#[test]
fn the_guide_buffers_view_shows_the_guides_in_quadrants() {
    let _gpu = gpu();
    // Both backends, as every renderer test that takes one (Phase 28a).
    for (backends, name) in [(Backends::VULKAN, "Vulkan"), (Backends::DX12, "Dx12")] {
        let Some((_instance, mut renderer)) = rr_renderer(backends, name) else {
            continue;
        };
        let (world, _) = mirror_and_rough_floor(&mut renderer);
        renderer.set_post_settings(settings(true));
        renderer.set_debug_view(ackee_render::DebugView::GuideBuffers);
        let image = (0..16)
            .map(|_| render(&mut renderer, &world))
            .last()
            .unwrap();
        assert!(renderer.ray_reconstruction_active());
        save(&image, &format!("rr_guide_buffers_view_{name}.png"));
        let (half_width, half_height) = (image.width / 2, image.height / 2);
        // The mean and the brightest luma of a quadrant, a few pixels in from its edges.
        let measure = |x0: u32, y0: u32| {
            let (mut total, mut brightest) = (0.0, 0.0f64);
            for y in y0 + 4..y0 + half_height - 4 {
                for x in x0 + 4..x0 + half_width - 4 {
                    let value = luma(&image, x, y);
                    total += value;
                    brightest = brightest.max(value);
                }
            }
            (
                total / f64::from((half_width - 8) * (half_height - 8)),
                brightest,
            )
        };
        let [diffuse, specular, hit, empty] = [
            measure(0, 0),
            measure(half_width, 0),
            measure(0, half_height),
            measure(half_width, half_height),
        ];
        eprintln!(
            "quadrants (mean, brightest luma): diffuse {diffuse:.1?}, specular {specular:.1?}, \
         hit distance {hit:.1?}, empty {empty:.1?}"
        );
        assert!(diffuse.0 > 3.0, "no diffuse albedo: {diffuse:?}");
        assert!(specular.0 > 3.0, "no specular albedo: {specular:?}");
        // Most of the floor reflects the sky, which is a miss and black; the sphere and the
        // blocks in it are hits.
        assert!(hit.1 > 20.0, "no hit distances: {hit:?}");
        assert!(empty.1 < 3.0, "the empty quadrant is not black: {empty:?}");
    }
}
