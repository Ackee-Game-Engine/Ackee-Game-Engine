//! Opacity micromaps in the ray scene (Phase 28h): that the hardware reads the bake's layout,
//! that the traversal takes the alpha test's work off the shader, and that it answers what the
//! alpha test answered — ray for ray, in the reflections and in the probes.
//!
//! Skips (passes with a message) without a GPU, without ray queries, or where the device builds
//! no micromaps (`RenderCaps::why_no_opacity_micromaps` says why) — unless
//! `ACKEE_REQUIRE_MICROMAPS=1`, which fails instead. On D3D12 micromaps need DXC 1.9 and the
//! Agility SDK 1.619 (`ACKEE_DXC_DIR`, `ACKEE_AGILITY_DIR`).
//!
//! Every test here makes its renderers under one lock: whether a renderer may build micromaps
//! is the process's ([`allow_opacity_micromaps`]), read when its device is made.
#![expect(
    unsafe_code,
    reason = "a test sets an environment variable the renderer reads when it is made"
)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_geometry::micromap::{
    AlphaPlane, BakeInput, BakeSettings, FORMAT_4_STATE, MaterialKey, MicroState, MicromapDesc,
    OpacityMicromap, bake, micro_triangle,
};
use ackee_render::mega_geometry::{Ray, TracedHit};
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MaterialTemplate, MaterialTexture, MeshRenderer,
    OpacityMicromapBinding, PostSettings, ProbeSettings, ReflectionMode, Reflections, RenderError,
    Renderer, TextureOptions, VoxelSettings, allow_opacity_micromaps,
};
use ackee_scene::Transform;

const WIDTH: u32 = 192;
const HEIGHT: u32 = 144;

static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn required() -> bool {
    std::env::var("ACKEE_REQUIRE_MICROMAPS").is_ok_and(|value| value == "1")
}

/// A headless renderer made with micromaps allowed or not, or `None` (with a message) where
/// the machine cannot run the test.
fn renderer(micromaps: bool) -> Option<Renderer> {
    allow_opacity_micromaps(micromaps);
    let made = pollster::block_on(Renderer::headless(WIDTH, HEIGHT));
    allow_opacity_micromaps(false);
    let renderer = match made {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return None;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    if !renderer.caps().ray_query {
        assert!(
            !required(),
            "ACKEE_REQUIRE_MICROMAPS=1, and the device has no ray queries"
        );
        eprintln!(
            "skipping: {} has no ray queries",
            renderer.info().adapter_name
        );
        return None;
    }
    if micromaps && !renderer.caps().opacity_micromaps {
        let why = renderer
            .why_no_opacity_micromaps()
            .unwrap_or("unknown")
            .to_owned();
        assert!(!required(), "ACKEE_REQUIRE_MICROMAPS=1, and: {why}");
        eprintln!(
            "skipping: no opacity micromaps on {}: {why}",
            renderer.info().backend
        );
        return None;
    }
    eprintln!(
        "{} on {}: opacity micromaps {}",
        renderer.info().adapter_name,
        renderer.info().backend,
        renderer.caps().opacity_micromaps
    );
    Some(renderer)
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

fn traced() -> PostSettings {
    PostSettings {
        bloom_intensity: 0.0,
        reflections: Some(Reflections {
            mode: ReflectionMode::RayTraced,
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn render(renderer: &mut Renderer, world: &World, frames: u32) -> ImageData {
    for _ in 0..frames {
        renderer.render_world(world).unwrap();
    }
    renderer.read_pixels().unwrap()
}

/// A camera and a sun.
fn stage(camera: Transform) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        camera,
        Camera {
            far: 100.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.4), Vec3::Y),
        DirectionalLight::default(),
    ));
    world
}

/// One ray straight down onto the point with barycentrics `(u, v)` of triangle `triangle` of a
/// mesh lying flat at `origin`.
fn ray_down_at(mesh: &MeshData, origin: Vec3, triangle: usize, u: f64, v: f64) -> Ray {
    let corner = |k: usize| Vec3::from(mesh.positions[mesh.indices[triangle * 3 + k] as usize]);
    let (p0, p1, p2) = (corner(0), corner(1), corner(2));
    let point = p0 + (p1 - p0) * u as f32 + (p2 - p0) * v as f32 + origin;
    Ray {
        origin: (point + Vec3::Y).to_array(),
        tmin: 0.0,
        direction: [0.0, -1.0, 0.0],
        tmax: 2.0,
    }
}

/// The state the layout proof writes for micro-triangle `micro` of triangle `triangle`: a
/// pattern with no symmetry, and a different one for each triangle.
fn pattern(triangle: usize, micro: u32) -> MicroState {
    let seed = micro * 7 + micro / 5 + triangle as u32 * 3 + (micro >> 6) * triangle as u32;
    match seed % 4 {
        0 => MicroState::Transparent,
        1 => MicroState::Opaque,
        2 => MicroState::UnknownOpaque,
        _ => MicroState::UnknownTransparent,
    }
}

/// The layout proof: micromaps written by hand — one a triangle, each a pattern with no
/// symmetry, side by side in the data — over a quad a level, whose material passes the alpha
/// test everywhere. A ray at the centre of each micro-triangle, found through `micro_triangle`,
/// must come back as its state says: through a transparent one with nothing, off an opaque one
/// with a hit and no candidate, off an unknown one with a hit the shader confirmed. Wrong
/// bird-curve order, the barycentrics read the wrong way round, a descriptor's offset misread or
/// a driver ignoring the micromap in a ray query all fail it.
fn layout_proof(levels: &[u32]) {
    // So the renderer's warning says why, where a micromap could not be made.
    ackee_core::log::init();
    let _lock = lock();
    let Some(mut renderer) = renderer(true) else {
        return;
    };
    let quad = MeshData::plane(2.0, 1.0);
    let material = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Masked,
        alpha_cutoff: 0.5,
        base_color: [0.8, 0.8, 0.8, 1.0],
        double_sided: true,
        ..Default::default()
    });
    let mut world = stage(Transform::from_xyz(0.0, 3.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y));
    let mut rays = Vec::new();
    let mut expected = Vec::new();
    for (slot, &level) in levels.iter().enumerate() {
        let count = 1u32 << (2 * level);
        let bytes = OpacityMicromap::data_bytes(level);
        let mut data = vec![0u8; bytes * 2];
        for triangle in 0..2 {
            for micro in 0..count {
                data[triangle * bytes + micro as usize / 4] |=
                    (pattern(triangle, micro) as u8) << ((micro % 4) * 2);
            }
        }
        let micromap = OpacityMicromap {
            descs: (0..2)
                .map(|triangle| MicromapDesc {
                    offset: (triangle * bytes) as u32,
                    level: level as u16,
                    format: FORMAT_4_STATE,
                })
                .collect(),
            data,
            indices: vec![0, 1],
        };
        micromap.validate().unwrap();
        let mesh = renderer.upload_mesh(&quad);
        renderer.set_opacity_micromap(
            mesh,
            &quad,
            Some(OpacityMicromapBinding {
                micromap: Arc::new(micromap),
                texture: None,
                key: MaterialKey::new(None, (0, 0, 0), 0, 0.5, 1.0),
            }),
        );
        let origin = Vec3::new(slot as f32 * 3.0, 0.0, 0.0);
        world.spawn_bundle((
            Transform::from_translation(origin),
            MeshRenderer { mesh, material },
        ));
        for triangle in 0..2 {
            for micro in 0..count {
                let [u, v] = micro_triangle(micro, level).centroid(level);
                rays.push(ray_down_at(&quad, origin, triangle, u, v));
                expected.push((level, pattern(triangle, micro)));
            }
        }
    }
    renderer.set_post_settings(traced());
    let trace = |renderer: &mut Renderer, on: bool| -> Vec<TracedHit> {
        renderer.set_opacity_micromaps(on);
        render(renderer, &world, 2);
        renderer.trace_rays(&rays).expect("the renderer traces")
    };
    let with = trace(&mut renderer, true);
    let without = trace(&mut renderer, false);
    let mut wrong = Vec::new();
    for (index, ((hit, (level, state)), plain)) in
        with.iter().zip(&expected).zip(&without).enumerate()
    {
        let (should_hit, candidates) = match state {
            MicroState::Transparent => (false, 0),
            MicroState::Opaque => (true, 0),
            MicroState::UnknownOpaque | MicroState::UnknownTransparent => (true, 1),
        };
        if hit.is_hit() != should_hit || hit.candidates != candidates {
            wrong.push((index, *level, *state, hit.is_hit(), hit.candidates));
        }
        // Without the micromap every ray is a candidate the shader confirms.
        assert!(
            plain.is_hit() && plain.candidates == 1,
            "ray {index} without: {plain:?}"
        );
    }
    assert!(
        wrong.is_empty(),
        "{} of {} micro-triangles answered against their state (index, level, state, hit, \
         candidates): {:?}",
        wrong.len(),
        rays.len(),
        &wrong[..wrong.len().min(16)]
    );
}

#[test]
fn the_traversal_reads_the_bird_curve() {
    layout_proof(&[0, 1, 2, 3]);
}

/// The finer levels the bake writes, up to its cap.
#[test]
fn the_traversal_reads_every_level_the_bake_writes() {
    layout_proof(&[4, 5, 6, 7, 8, 9]);
}

/// The layout proof after a renderer made without micromaps has traced in the same process,
/// so the ray pipelines were compiled for a device without `VK_EXT_opacity_micromap` first.
/// NVIDIA's Vulkan driver keeps compiled pipelines on disk, one cache per executable, keyed
/// without the device's extensions, and handed those to the device with micromaps, whose
/// traversal then read all but a few micro-triangles as unknown (driver 617.14): this file's
/// tests passed or failed by which of them had compiled a shader first. The renderer now builds
/// a device's ray-query shaders as modules of their own where it has micromaps
/// (`OPACITY_MICROMAPS`, `tests/shaders.rs`). Where the driver already holds the shaders from a
/// device with micromaps this passes either way; from a cold cache it is the order that failed.
#[test]
fn the_traversal_reads_the_states_after_a_renderer_without_micromaps() {
    {
        let _lock = lock();
        let Some(mut plain) = renderer(false) else {
            return;
        };
        let quad = MeshData::plane(2.0, 1.0);
        let mesh = plain.upload_mesh(&quad);
        let masked = plain.create_material(MaterialDesc {
            template: MaterialTemplate::Masked,
            double_sided: true,
            ..Default::default()
        });
        let mut world = stage(Transform::from_xyz(0.0, 3.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y));
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh,
                material: masked,
            },
        ));
        plain.set_post_settings(traced());
        render(&mut plain, &world, 2);
        let hits = plain
            .trace_rays(&[ray_down_at(&quad, Vec3::ZERO, 0, 0.25, 0.25)])
            .expect("the renderer traces");
        assert!(hits[0].is_hit() && hits[0].candidates == 1, "{:?}", hits[0]);
    }
    layout_proof(&[0, 1, 2, 3]);
}

/// An opaque material's geometry is marked opaque (step 0): a ray at it gives the shader no
/// candidate, where a masked one's does.
#[test]
fn opaque_geometry_gives_the_shader_no_candidates() {
    let _lock = lock();
    let Some(mut renderer) = renderer(false) else {
        return;
    };
    let quad = MeshData::plane(2.0, 1.0);
    let mesh = renderer.upload_mesh(&quad);
    let opaque = renderer.create_material(MaterialDesc::default());
    let masked = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Masked,
        ..Default::default()
    });
    let mut world = stage(Transform::from_xyz(0.0, 3.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y));
    world.spawn_bundle((
        Transform::from_xyz(-2.0, 0.0, 0.0),
        MeshRenderer {
            mesh,
            material: opaque,
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(2.0, 0.0, 0.0),
        MeshRenderer {
            mesh,
            material: masked,
        },
    ));
    renderer.set_post_settings(traced());
    render(&mut renderer, &world, 2);
    let rays = [
        ray_down_at(&quad, Vec3::new(-2.0, 0.0, 0.0), 0, 0.25, 0.25),
        ray_down_at(&quad, Vec3::new(2.0, 0.0, 0.0), 0, 0.25, 0.25),
    ];
    let hits = renderer.trace_rays(&rays).expect("the renderer traces");
    assert!(
        hits[0].is_hit() && hits[0].candidates == 0,
        "opaque: {:?}",
        hits[0]
    );
    assert!(
        hits[1].is_hit() && hits[1].candidates == 1,
        "masked: {:?}",
        hits[1]
    );
}

/// A deterministic pseudo-random sequence.
struct Lcg(u64);

impl Lcg {
    fn unit(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// A leaf's alpha: a lobed disc with a few holes, 32 texels square, uploaded without mips so the
/// traced alpha test samples it at its full size.
fn leaf_image() -> ImageData {
    let size = 32u32;
    let mut rgba8 = Vec::new();
    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 + 0.5) / size as f32 - 0.5;
            let dy = (y as f32 + 0.5) / size as f32 - 0.5;
            let angle = dy.atan2(dx);
            let radius = 0.36 + 0.08 * (angle * 5.0).sin();
            let r = (dx * dx + dy * dy).sqrt();
            let hole = ((x / 6 + y / 7) % 5 == 0) && r < 0.25;
            let inside = r < radius && !hole;
            let edge = ((radius - r) * 40.0).clamp(0.0, 1.0);
            let alpha = if inside { (edge * 255.0) as u8 } else { 0 };
            rgba8.extend_from_slice(&[60, 140, 50, alpha]);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

const CUTOFF: f32 = 0.5;

/// A mirror floor under forty leaf cards, each a masked quad with its micromap baked from the
/// leaf, in front of the camera and above the floor it reflects in.
struct Foliage {
    world: World,
    card: MeshData,
    cards: Vec<Transform>,
}

fn foliage(renderer: &mut Renderer, micromap: bool, probes: bool) -> Foliage {
    if probes {
        renderer.set_voxel_settings(VoxelSettings {
            enabled: true,
            ..Default::default()
        });
        renderer.set_probe_settings(ProbeSettings {
            enabled: true,
            spacing: 1.0,
        });
    }
    let mut world =
        stage(Transform::from_xyz(0.0, 2.5, 7.0).looking_at(Vec3::new(0.0, 0.5, 0.0), Vec3::Y));
    let floor_mesh = renderer.upload_mesh(&MeshData::plane(30.0, 1.0));
    let mirror = renderer.create_material(MaterialDesc {
        base_color: [0.8, 0.8, 0.8, 1.0],
        metallic: 1.0,
        roughness: 0.05,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor_mesh,
            material: mirror,
        },
    ));
    let image = leaf_image();
    let texture = renderer.upload_texture_with(
        &image,
        TextureOptions {
            mipmaps: false,
            ..TextureOptions::COLOR
        },
    );
    let leaf = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Masked,
        alpha_cutoff: CUTOFF,
        base_color: [1.0, 1.0, 1.0, 1.0],
        base_color_texture: Some(MaterialTexture { texture, uv_set: 0 }),
        double_sided: true,
        ..Default::default()
    });
    let card = MeshData::plane(1.2, 1.0);
    let mesh = renderer.upload_mesh(&card);
    if micromap {
        let plane = AlphaPlane::from_rgba8(image.width, image.height, &image.rgba8);
        let baked = bake(
            &BakeInput {
                uvs: &card.uvs,
                indices: &card.indices,
                alpha: Some(&plane),
                base_alpha: 1.0,
                cutoff: CUTOFF,
            },
            &BakeSettings::default(),
        );
        eprintln!("the card's micromap: {:?}", baked.stats());
        renderer.set_opacity_micromap(
            mesh,
            &card,
            Some(OpacityMicromapBinding {
                micromap: Arc::new(baked),
                texture: Some(texture),
                key: MaterialKey::new(Some(&plane), (image.width, image.height, 1), 0, CUTOFF, 1.0),
            }),
        );
    }
    let mut random = Lcg(42);
    let mut cards = Vec::new();
    for _ in 0..40 {
        let transform = Transform {
            translation: Vec3::new(
                random.unit() * 6.0 - 3.0,
                0.4 + random.unit() * 2.0,
                random.unit() * 6.0 - 3.0,
            ),
            rotation: Quat::from_rotation_y(random.unit() * std::f32::consts::TAU)
                * Quat::from_rotation_x(std::f32::consts::FRAC_PI_2 + random.unit() - 0.5),
            ..Default::default()
        };
        world.spawn_bundle((
            transform,
            MeshRenderer {
                mesh,
                material: leaf,
            },
        ));
        cards.push(transform);
    }
    Foliage { world, card, cards }
}

/// Rays through the foliage: a fan from the camera, and one through each card's micro-detail
/// from just in front of it.
fn foliage_rays(scene: &Foliage) -> Vec<Ray> {
    let mut rays = Vec::new();
    let eye = Vec3::new(0.0, 2.5, 7.0);
    for y in 0..96 {
        for x in 0..128 {
            let target = Vec3::new(
                (x as f32 + 0.5) / 128.0 * 8.0 - 4.0,
                (y as f32 + 0.5) / 96.0 * 3.0,
                -1.0 + (x * 7 % 13) as f32 * 0.2,
            );
            rays.push(Ray {
                origin: eye.to_array(),
                tmin: 0.0,
                direction: (target - eye).normalize().to_array(),
                tmax: 50.0,
            });
        }
    }
    let mut random = Lcg(7);
    for transform in &scene.cards {
        let matrix = transform.matrix();
        let normal = matrix.transform_vector3(Vec3::Y).normalize();
        for _ in 0..64 {
            let local = Vec3::new(random.unit() * 1.2 - 0.6, 0.0, random.unit() * 1.2 - 0.6);
            let point = matrix.transform_point3(local);
            rays.push(Ray {
                origin: (point + normal * 0.5).to_array(),
                tmin: 0.0,
                direction: (-normal).to_array(),
                tmax: 50.0,
            });
        }
    }
    let _ = &scene.card;
    rays
}

/// The equivalence the phase promises: the same rays meet the same triangles at the same
/// distances with micromaps as without (99.9% at least: a ray grazing a micro-triangle's edge
/// may be found in its neighbour), and with far fewer candidates for the shader.
#[test]
fn micromaps_trace_the_hits_the_alpha_test_traces() {
    let _lock = lock();
    let Some(mut renderer) = renderer(true) else {
        return;
    };
    let scene = foliage(&mut renderer, true, false);
    renderer.set_post_settings(traced());
    let rays = foliage_rays(&scene);
    let mut trace = |on: bool| -> Vec<TracedHit> {
        renderer.set_opacity_micromaps(on);
        render(&mut renderer, &scene.world, 2);
        renderer.trace_rays(&rays).expect("the renderer traces")
    };
    let with = trace(true);
    let without = trace(false);
    let stats = renderer.stats().opacity_micromaps;
    eprintln!("micromaps: {stats:?}");
    let same = with
        .iter()
        .zip(&without)
        .filter(|(a, b)| {
            a.is_hit() == b.is_hit()
                && (!a.is_hit()
                    || (a.object == b.object
                        && a.primitive == b.primitive
                        && (a.t - b.t).abs() <= 1e-4 * a.t.max(1.0)))
        })
        .count();
    let hits = without.iter().filter(|hit| hit.is_hit()).count();
    let candidates = |hits: &[TracedHit]| {
        hits.iter()
            .map(|hit| u64::from(hit.candidates))
            .sum::<u64>()
    };
    let (on, off) = (candidates(&with), candidates(&without));
    eprintln!(
        "{same} of {} rays identical ({hits} hits); candidates {off} without micromaps, {on} \
         with ({:.1}%)",
        rays.len(),
        100.0 * on as f64 / off.max(1) as f64
    );
    assert!(
        same as f64 >= 0.999 * rays.len() as f64,
        "{} of {} rays differ",
        rays.len() - same,
        rays.len()
    );
    assert!(
        off > 1000,
        "the foliage should give the alpha test work: {off}"
    );
    assert!(
        (on as f64) < 0.5 * off as f64,
        "micromaps should take most candidates off the shader: {on} of {off}"
    );
}

/// The traced reflections of the foliage in the mirror floor, and the probes lit through it,
/// with micromaps and without: within a level on average and an SSIM of 0.995, and the probes'
/// irradiance within 2%.
#[test]
fn reflections_and_probes_agree_with_the_alpha_test() {
    let _lock = lock();
    // Two runs of the same frames from a fresh renderer each, so the denoiser's history and the
    // probes' blend start alike.
    let run = |on: bool| {
        let mut renderer = renderer(true)?;
        let scene = foliage(&mut renderer, true, true);
        renderer.set_post_settings(traced());
        renderer.set_opacity_micromaps(on);
        let image = render(&mut renderer, &scene.world, 12);
        Some((image, renderer.read_probes(0)))
    };
    let Some((reference, probes_off)) = run(false) else {
        return;
    };
    let Some((micromapped, probes_on)) = run(true) else {
        return;
    };
    save(&reference, "omm_reflections_off.png");
    save(&micromapped, "omm_reflections_on.png");
    let error = ackee_render::testing::mean_error(&reference, &micromapped);
    let ssim = ackee_render::testing::ssim(&reference, &micromapped);
    eprintln!("reflections: mean error {error:.3} levels, SSIM {ssim:.5}");
    assert!(error <= 1.0, "mean error {error}");
    assert!(ssim >= 0.995, "SSIM {ssim}");
    match (probes_off, probes_on) {
        (Some(off), Some(on)) => {
            let total = |probes: &ackee_render::ProbeSnapshot| {
                probes
                    .irradiance
                    .iter()
                    .map(|rgb| f64::from(rgb[0] + rgb[1] + rgb[2]))
                    .sum::<f64>()
            };
            let (a, b) = (total(&off), total(&on));
            let differs = (a - b).abs() / a.max(1e-6);
            eprintln!(
                "probe irradiance: {a:.3} without, {b:.3} with ({:.3}%)",
                differs * 100.0
            );
            assert!(
                differs <= 0.02,
                "the probes differ by {:.2}%",
                differs * 100.0
            );
        }
        _ => eprintln!("no probes to compare (the device traces none)"),
    }
}

/// Off is off: a renderer that may build micromaps but is told not to draws the frames of one
/// that never could, byte for byte.
#[test]
fn micromaps_off_draws_the_frames_of_a_renderer_without_them() {
    let _lock = lock();
    let Some(mut plain) = renderer(false) else {
        return;
    };
    let Some(mut able) = renderer(true) else {
        return;
    };
    let scene_plain = foliage(&mut plain, false, false);
    let scene_able = foliage(&mut able, true, false);
    for renderer in [&mut plain, &mut able] {
        renderer.set_post_settings(traced());
    }
    able.set_opacity_micromaps(false);
    let a = render(&mut plain, &scene_plain.world, 6);
    let b = render(&mut able, &scene_able.world, 6);
    save(&a, "omm_off_plain.png");
    save(&b, "omm_off_able.png");
    assert!(a.rgba8 == b.rgba8, "the frames differ");
}

/// Step 0 changes nothing: a scene of opaque and masked materials draws the same frames with
/// opaque geometry marked opaque as with every structure unmarked (as before Phase 28h).
#[test]
fn marking_opaque_geometry_opaque_changes_no_frame() {
    let _lock = lock();
    // SAFETY: under the lock, before the renderer that reads it is made, and taken away after.
    unsafe { std::env::set_var("ACKEE_RAY_OPAQUE_GEOMETRY", "off") };
    let unmarked = renderer(false);
    // SAFETY: as above.
    unsafe { std::env::remove_var("ACKEE_RAY_OPAQUE_GEOMETRY") };
    let (Some(mut unmarked), Some(mut marked)) = (unmarked, renderer(false)) else {
        return;
    };
    let scene_a = foliage(&mut unmarked, false, true);
    let scene_b = foliage(&mut marked, false, true);
    for renderer in [&mut unmarked, &mut marked] {
        renderer.set_post_settings(traced());
    }
    let a = render(&mut unmarked, &scene_a.world, 6);
    let b = render(&mut marked, &scene_b.world, 6);
    save(&a, "omm_step0_unmarked.png");
    save(&b, "omm_step0_marked.png");
    assert!(
        a.rgba8 == b.rgba8,
        "marking opaque geometry opaque changed the frame"
    );
}
