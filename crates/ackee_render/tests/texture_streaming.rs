//! Phase 28i: texture streaming (ADR 0068). A texture budget streams material textures by what
//! the frames sample: the shaders write the finest level each texture was sampled at, the
//! renderer reads it back two frames later, and the streamer reads levels in and evicts them
//! under the budget, swapping each texture to its new residency under the same handle.
//!
//! What is checked: a budget of zero draws what the renderer always drew, byte for byte; a
//! scene with more texture data than its budget stays under it and settles; the level the
//! feedback asks for is the one the geometry says; a texture evicted and read back draws the
//! frame it drew before; a settled scene draws the frame the fully resident scene draws;
//! deterministic streaming is the same pipelined as synchronous, and the same run to run and
//! across worker counts; traced reflections draw with streamed textures; and the Downlevel tier
//! loads every level.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set; `WGPU_BACKEND=dx12` runs it on Direct3D 12.

use std::path::PathBuf;

use ackee_asset::{
    CookedTexture, ImageData, MeshData, StreamedTexture, TextureData, TextureEncoding,
};
use ackee_core::Handle;
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, ColorSpace, DirectionalLight, Exposure, GpuTexture, MaterialDesc, MaterialTemplate,
    MeshRenderer, PostSettings, ReflectionMode, Reflections, RenderError, Renderer, Scalability,
    TextureOptions, Tier,
};
use ackee_scene::Transform;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless(size: u32, tier: Tier) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(size, size)) {
        Ok(mut renderer) => {
            if renderer.caps().tier != tier
                && let Err(message) = renderer.set_tier(tier)
            {
                eprintln!("skipping {tier:?}: {message}");
                return None;
            }
            if tier == Tier::Full && !renderer.caps().compressed_textures {
                eprintln!("skipping: the GPU has no BC textures");
                return None;
            }
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
                tonemapping: false,
                exposure: Exposure::Manual(1.0),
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

fn budget(renderer: &mut Renderer, megabytes: u32) {
    renderer.set_scalability(Scalability {
        texture_budget_mb: megabytes,
        ..renderer.scalability()
    });
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        let _ = image.save_png(PathBuf::from(dir).join(name));
    }
}

/// A BC7 block of one colour (mode 6: two equal endpoints, every index zero). Each channel is
/// stored as seven bits and a shared bit, so `rgb` lands on odd values; alpha is opaque.
fn bc7_solid([r, g, b]: [u8; 3]) -> [u8; 16] {
    let mut bits = 0u128;
    let mut at = 0;
    let mut put = |value: u128, width: u32| {
        bits |= value << at;
        at += width;
    };
    put(1 << 6, 7); // mode 6
    for channel in [r, g, b, 255] {
        let seven = u128::from(channel >> 1);
        put(seven, 7);
        put(seven, 7);
    }
    put(1, 1); // the endpoints' shared bits
    put(1, 1);
    bits.to_le_bytes()
}

/// A `size`² BC7 texture whose every level is a pattern of its own: a block's colour depends on
/// the texture, the level and where it is, so sampling the wrong level shows.
fn texture(size: u32, seed: u32) -> StreamedTexture {
    let levels = ackee_asset::mip_level_count(size, size);
    let cooked = CookedTexture {
        width: size,
        height: size,
        encoding: TextureEncoding::Bc7,
        levels: (0..levels)
            .map(|level| {
                let side = (size >> level).max(1);
                let blocks = side.div_ceil(4);
                let mut bytes = Vec::with_capacity((blocks * blocks * 16) as usize);
                for by in 0..blocks {
                    for bx in 0..blocks {
                        // Coarse cells, so a pattern survives a level's filtering as itself.
                        let (cx, cy) = (bx * 4 / 16, by * 4 / 16);
                        let colour = [
                            ((seed * 37 + level * 53 + cx * 11) % 200 + 40) as u8,
                            ((seed * 17 + level * 91 + cy * 23) % 200 + 40) as u8,
                            (((cx ^ cy) * 29 + level * 67 + seed) % 200 + 40) as u8,
                        ];
                        bytes.extend_from_slice(&bc7_solid(colour));
                    }
                }
                bytes
            })
            .collect(),
    };
    cooked.validate().unwrap();
    StreamedTexture::from_cooked(&cooked, 256).expect("large enough to stream")
}

/// A quad lying on the ground, `side` metres across, its UVs repeating `repeat` times.
struct Quad {
    centre: Vec3,
    side: f32,
    repeat: f32,
}

/// A scene seen from straight above at `height`, one quad per texture, each drawn unlit so the
/// frame is the texels themselves.
struct Scene {
    world: World,
    textures: Vec<Handle<GpuTexture>>,
    camera: ackee_ecs::Entity,
}

fn scene(
    renderer: &mut Renderer,
    textures: &[StreamedTexture],
    quads: &[Quad],
    height: f32,
) -> Scene {
    scene_of(renderer, textures, quads, height, MaterialTemplate::Unlit)
}

/// [`scene`] with the quads' material template.
fn scene_of(
    renderer: &mut Renderer,
    textures: &[StreamedTexture],
    quads: &[Quad],
    height: f32,
    template: MaterialTemplate,
) -> Scene {
    let mut world = World::new();
    let camera = world.spawn_bundle((
        Transform::from_xyz(0.0, height, 0.0).looking_at(Vec3::ZERO, -Vec3::Z),
        Camera {
            near: 0.1,
            far: 500.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -0.8, -0.5), Vec3::Y),
        DirectionalLight::default(),
    ));
    let mut handles = Vec::new();
    for (texture, quad) in textures.iter().zip(quads) {
        let handle = renderer.upload_texture_data(
            &TextureData::Streamed(texture.clone()),
            TextureOptions::COLOR,
        );
        handles.push(handle);
        let mesh = renderer.upload_mesh(&MeshData::plane(quad.side, quad.repeat));
        let material = renderer.create_material(MaterialDesc {
            template,
            base_color_texture: Some(handle.into()),
            ..Default::default()
        });
        world.spawn_bundle((
            Transform::from_translation(quad.centre),
            MeshRenderer { mesh, material },
        ));
    }
    Scene {
        world,
        textures: handles,
        camera,
    }
}

fn move_camera(scene: &mut Scene, at: Vec3) {
    let transform = scene
        .world
        .get_mut::<Transform>(scene.camera)
        .expect("the camera");
    *transform = Transform::from_translation(at).looking_at(at - Vec3::Y * at.y, -Vec3::Z);
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// Draws frames until streaming has settled and stays settled for a few frames running, at most
/// `frames` of them; returns the last frame and how many were drawn. Every frame is checked
/// against the budget.
fn settle(renderer: &mut Renderer, world: &World, frames: u32) -> (ImageData, u32) {
    // Each frame waits for its own feedback and the reads it starts, as every headless capture
    // does. Without it, the feedback lands whenever the GPU gets to it, and on a GPU busy with
    // other work a few frames can pass with none: no swaps, so "settled", with the textures
    // still on their tails (found by CI running the tests side by side under nextest).
    renderer.set_deterministic_streaming(true);
    let mut quiet = 0;
    for frame in 1..=frames {
        renderer.render_world(world).unwrap();
        let before = renderer.texture_streaming_stats().swaps;
        let settled = renderer.settle_texture_streaming(8);
        let stats = renderer.texture_streaming_stats();
        assert!(
            stats.committed_bytes <= stats.budget_bytes.max(tails(renderer)),
            "frame {frame}: {stats:?}"
        );
        assert!(stats.resident_bytes <= stats.budget_bytes.max(tails(renderer)));
        quiet = match settled && stats.swaps == before {
            true => quiet + 1,
            false => 0,
        };
        // Two frames of latency and two of hysteresis: quiet for five is settled.
        if quiet >= 5 {
            return (renderer.read_pixels().unwrap(), frame);
        }
    }
    panic!(
        "texture streaming did not settle in {frames} frames: {:?}",
        renderer.texture_streaming_stats()
    );
}

/// What the tails come to, which a budget below them cannot evict.
fn tails(renderer: &Renderer) -> u64 {
    // Generous: every streamed texture's tail is at most 128² of BC7, 22 KiB with its levels.
    u64::from(renderer.texture_streaming_stats().streamed_textures) * 22 * 1024
}

fn different_pixels(a: &ImageData, b: &ImageData) -> usize {
    a.rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.rgba8.as_chunks::<4>().0)
        .filter(|(a, b)| a != b)
        .count()
}

/// Pixels across a quad of `side` metres seen from `height` above by a 60° camera drawing
/// `size` pixels.
fn pixels_across(side: f32, height: f32, size: u32) -> f32 {
    side / (2.0 * height * 30f32.to_radians().tan()) * size as f32
}

/// A budget of zero is the renderer as it was: a streamed texture is read whole as it loads,
/// the shaders are built without feedback, and the frame is the one a whole cooked texture
/// draws, byte for byte.
#[test]
fn a_budget_of_zero_draws_what_the_renderer_always_drew() {
    let _guard = gpu_lock();
    for tier in [Tier::Full, Tier::Downlevel] {
        let textures: Vec<StreamedTexture> = (0..4).map(|seed| texture(512, seed)).collect();
        let quads: Vec<Quad> = (0..4)
            .map(|i| Quad {
                centre: Vec3::new(-3.0 + 2.0 * i as f32, 0.0, 0.0),
                side: 1.8,
                repeat: 0.5,
            })
            .collect();
        let Some(mut streamed) = headless(128, tier) else {
            continue;
        };
        let streamed_scene = scene(&mut streamed, &textures, &quads, 6.0);
        let Some(mut whole) = headless(128, tier) else {
            continue;
        };
        // The same textures as whole cooked textures, the way a pack without streaming has
        // them.
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_xyz(0.0, 6.0, 0.0).looking_at(Vec3::ZERO, -Vec3::Z),
            Camera {
                near: 0.1,
                far: 500.0,
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default().looking_to(Vec3::new(-0.3, -0.8, -0.5), Vec3::Y),
            DirectionalLight::default(),
        ));
        for (texture, quad) in textures.iter().zip(&quads) {
            let cooked = TextureData::Cooked(texture.to_cooked().unwrap());
            let handle = whole.upload_texture_data(&cooked, TextureOptions::COLOR);
            let mesh = whole.upload_mesh(&MeshData::plane(quad.side, quad.repeat));
            let material = whole.create_material(MaterialDesc {
                template: MaterialTemplate::Unlit,
                base_color_texture: Some(handle.into()),
                ..Default::default()
            });
            world.spawn_bundle((
                Transform::from_translation(quad.centre),
                MeshRenderer { mesh, material },
            ));
        }
        for frame in 0..4 {
            let a = render(&mut streamed, &streamed_scene.world);
            let b = render(&mut whole, &world);
            assert_eq!(a, b, "{tier:?} frame {frame}");
        }
        assert!(!streamed.texture_streaming_active());
        assert!(
            !streamed.caps().texture_feedback,
            "{tier:?}: no feedback built"
        );
        assert_eq!(streamed.texture_streaming_stats().streamed_textures, 0);
        for handle in &streamed_scene.textures {
            assert_eq!(streamed.texture_resident_level(*handle), None);
            assert_eq!(streamed.texture_size(*handle), Some((512, 512)));
        }
        assert_eq!(streamed.texture_bytes(), whole.texture_bytes());
    }
}

/// The feedback asks for the level the geometry says: a quad seen straight on from above, whose
/// UVs cover `pixels` pixels with `texels` texels, samples level log2(texels / pixels), and the
/// feedback asks for a quarter of a level finer than that, rounded down.
#[test]
fn the_feedback_asks_for_the_level_the_geometry_says() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(256, Tier::Full) else {
        return;
    };
    budget(&mut renderer, 256);
    let height = 10.0;
    // Three quads, at log2 of 1.5, 2.5 and 3.5 texels a pixel along each side.
    let cases: [(u32, f32); 3] = [(1024, 1.5), (2048, 2.5), (2048, 3.5)];
    let textures: Vec<StreamedTexture> = cases
        .iter()
        .enumerate()
        .map(|(i, (size, _))| texture(*size, i as u32))
        .collect();
    let quads: Vec<Quad> = cases
        .iter()
        .enumerate()
        .map(|(i, (size, lod))| {
            let pixels = *size as f32 / 2f32.powf(*lod);
            let px_per_metre = pixels_across(1.0, height, 256);
            Quad {
                centre: Vec3::new(-3.6 + 3.6 * i as f32, 0.0, 0.0),
                side: pixels / px_per_metre,
                repeat: 1.0,
            }
        })
        .collect();
    let scene = scene(&mut renderer, &textures, &quads, height);
    assert!(renderer.texture_streaming_active());
    let (image, frames) = settle(&mut renderer, &scene.world, 60);
    save(&image, "texture_streaming_analytic.png");
    assert!(
        renderer.caps().texture_feedback,
        "the shaders write feedback"
    );
    for ((handle, (_, lod)), quad) in scene.textures.iter().zip(cases).zip(&quads) {
        let expected = (lod - 0.25).floor() as u32;
        assert_eq!(
            renderer.texture_wanted_level(*handle),
            Some(expected),
            "a quad of {:.2} m at log2 {lod} texels a pixel, settled after {frames} frames",
            quad.side,
        );
        assert_eq!(renderer.texture_resident_level(*handle), Some(expected));
    }
}

/// Phase 28i's own scene: 64 textures of 2048² BC7, 358 MB with their chains, under a budget
/// of 64 MB. Every frame stays under it, streaming settles, and settled stays settled.
#[test]
fn sixty_four_large_textures_settle_under_a_small_budget() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(512, Tier::Full) else {
        return;
    };
    budget(&mut renderer, 64);
    let height = 8.0;
    let textures: Vec<StreamedTexture> = (0..64).map(|seed| texture(2048, seed)).collect();
    // An 8 × 8 grid whose UVs cover a window of each texture: the nearer the centre the
    // smaller the window, so the levels asked for run from the finest to the tail.
    let quads: Vec<Quad> = (0..64)
        .map(|i| {
            let (x, z) = ((i % 8) as f32 - 3.5, (i / 8) as f32 - 3.5);
            let ring = x.abs().max(z.abs()).floor();
            Quad {
                centre: Vec3::new(x * 1.15, 0.0, z * 1.15),
                side: 1.1,
                repeat: 2f32.powf(ring - 5.0),
            }
        })
        .collect();
    let scene = scene(&mut renderer, &textures, &quads, height);
    let (image, frames) = settle(&mut renderer, &scene.world, 160);
    save(&image, "texture_streaming_64.png");
    let stats = renderer.texture_streaming_stats();
    eprintln!("settled after {frames} frames: {stats:?}");
    assert_eq!(stats.streamed_textures, 64);
    assert!(stats.resident_bytes <= 64 << 20);
    assert!(
        stats.resident_bytes > 32 << 20,
        "the budget is used, not left empty: {stats:?}"
    );
    // The scene wants more than fits: something is coarser than it asked for.
    assert!(
        scene
            .textures
            .iter()
            .any(|t| renderer.texture_resident_level(*t) > renderer.texture_wanted_level(*t)),
        "the budget binds"
    );
    // Settled stays settled: more frames read nothing and swap nothing.
    let quiet = renderer.texture_streaming_stats();
    for _ in 0..6 {
        renderer.render_world(&scene.world).unwrap();
        renderer.settle_texture_streaming(8);
    }
    let after = renderer.texture_streaming_stats();
    assert_eq!(
        (after.reads_started, after.swaps),
        (quiet.reads_started, quiet.swaps)
    );
}

/// A scene with more texture data than its budget, every texture far enough away to want
/// only some of it: once streaming settles, the frame is the frame the fully resident scene
/// draws, byte for byte. Unlit, and lit with the forward pass drawn over the pre-pass's depth
/// (ambient occlusion makes the pre-pass, `depth_reuse` the rest), which takes the entry points
/// that force the depth test before the feedback (`fs_*_early`).
#[test]
fn a_settled_scene_draws_the_fully_resident_frame() {
    let _guard = gpu_lock();
    for over_the_pre_pass in [false, true] {
        settled_scene_draws_the_fully_resident_frame(over_the_pre_pass);
    }
}

fn settled_scene_draws_the_fully_resident_frame(over_the_pre_pass: bool) {
    let configure = |renderer: &mut Renderer| {
        if over_the_pre_pass {
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
                tonemapping: false,
                exposure: Exposure::Manual(1.0),
                ambient_occlusion: Some(ackee_render::AmbientOcclusion::default()),
                ..Default::default()
            });
            renderer.set_depth_reuse(true);
        }
    };
    let template = match over_the_pre_pass {
        true => MaterialTemplate::Lit,
        false => MaterialTemplate::Unlit,
    };
    let textures: Vec<StreamedTexture> = (0..64).map(|seed| texture(1024, seed)).collect();
    let quads: Vec<Quad> = (0..64)
        .map(|i| {
            let (x, z) = ((i % 8) as f32 - 3.5, (i / 8) as f32 - 3.5);
            Quad {
                centre: Vec3::new(x * 1.15, 0.0, z * 1.15),
                side: 1.1,
                repeat: 0.25 * (1 + i % 3) as f32,
            }
        })
        .collect();
    let Some(mut whole) = headless(256, Tier::Full) else {
        return;
    };
    configure(&mut whole);
    let resident = scene_of(&mut whole, &textures, &quads, 8.0, template);
    let mut expected = render(&mut whole, &resident.world);
    for _ in 0..3 {
        expected = render(&mut whole, &resident.world);
    }
    let full_bytes: u64 = whole.texture_bytes();

    let Some(mut renderer) = headless(256, Tier::Full) else {
        return;
    };
    configure(&mut renderer);
    budget(&mut renderer, 24);
    let streamed = scene_of(&mut renderer, &textures, &quads, 8.0, template);
    let (image, frames) = settle(&mut renderer, &streamed.world, 80);
    let name = |what: &str| format!("texture_streaming_{what}_{over_the_pre_pass}.png");
    save(&expected, &name("resident"));
    save(&image, &name("settled"));
    if over_the_pre_pass && renderer.caps().early_depth_test {
        assert!(
            renderer.stats().depth_reused,
            "the forward pass drew over the pre-pass"
        );
    }
    let stats = renderer.texture_streaming_stats();
    assert!(
        full_bytes > stats.budget_bytes * 3,
        "the scene's textures ({full_bytes} bytes) are more than the budget"
    );
    assert!(stats.resident_bytes <= stats.budget_bytes);
    assert_eq!(
        different_pixels(&image, &expected),
        0,
        "over the pre-pass {over_the_pre_pass}: settled after {frames} frames: {stats:?}"
    );
}

/// A texture evicted for another and read back again draws exactly what it drew before.
#[test]
fn an_evicted_texture_comes_back_as_it_was() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(192, Tier::Full) else {
        return;
    };
    // Two groups far apart, each wanting most of the budget when it is the one in view.
    let textures: Vec<StreamedTexture> = (0..8).map(|seed| texture(1024, seed)).collect();
    let quads: Vec<Quad> = (0..8)
        .map(|i| Quad {
            centre: Vec3::new(
                (i % 2) as f32 * 1.6 - 0.8 + if i < 4 { -40.0 } else { 40.0 },
                0.0,
                ((i / 2) % 2) as f32 * 1.6 - 0.8,
            ),
            // 83 pixels across, showing 154 texels of the 1024: level 0 is wanted.
            side: 1.5,
            repeat: 0.15,
        })
        .collect();
    // Four textures of 1024² to level 0 is 5.6 MB; eight is twice that.
    budget(&mut renderer, 7);
    let mut scene = scene(&mut renderer, &textures, &quads, 3.0);
    let left = Vec3::new(-40.0, 3.0, 0.0);
    let right = Vec3::new(40.0, 3.0, 0.0);
    move_camera(&mut scene, left);
    let (first, _) = settle(&mut renderer, &scene.world, 60);
    let left_levels: Vec<_> = scene.textures[..4]
        .iter()
        .map(|t| renderer.texture_resident_level(*t))
        .collect();
    assert!(left_levels.iter().all(|l| *l == Some(0)), "{left_levels:?}");
    move_camera(&mut scene, right);
    settle(&mut renderer, &scene.world, 60);
    let evicted: Vec<_> = scene.textures[..4]
        .iter()
        .map(|t| renderer.texture_resident_level(*t).unwrap())
        .collect();
    assert!(
        evicted.iter().any(|level| *level > 0),
        "the left textures gave way to the right ones: {evicted:?}"
    );
    assert!(renderer.texture_streaming_stats().evictions > 0);
    move_camera(&mut scene, left);
    let (again, _) = settle(&mut renderer, &scene.world, 60);
    save(&first, "texture_streaming_before.png");
    save(&again, "texture_streaming_restored.png");
    assert_eq!(different_pixels(&first, &again), 0);
}

/// A camera path through the 64-texture scene, deterministic streaming on: the residency of
/// every texture on every frame, and the last frame.
fn deterministic_run(pipelined: bool, size: u32) -> Option<(Vec<Vec<Option<u32>>>, ImageData)> {
    let mut renderer = headless(size, Tier::Full)?;
    budget(&mut renderer, 12);
    renderer.set_deterministic_streaming(true);
    let textures: Vec<StreamedTexture> = (0..16).map(|seed| texture(1024, seed)).collect();
    let quads: Vec<Quad> = (0..16)
        .map(|i| {
            let (x, z) = ((i % 4) as f32 - 1.5, (i / 4) as f32 - 1.5);
            Quad {
                centre: Vec3::new(x * 1.2, 0.0, z * 1.2),
                side: 1.1,
                repeat: 0.3,
            }
        })
        .collect();
    let mut scene = scene(&mut renderer, &textures, &quads, 4.0);
    renderer.set_pipelined(pipelined).unwrap();
    let mut trace = Vec::new();
    for frame in 0..48 {
        let t = frame as f32 / 47.0;
        move_camera(
            &mut scene,
            Vec3::new(-2.0 + 4.0 * t, 1.5 + 3.0 * (1.0 - t), 0.6 - 1.2 * t),
        );
        renderer.render_world(&scene.world).unwrap();
        trace.push(
            scene
                .textures
                .iter()
                .map(|t| renderer.texture_resident_level(*t))
                .collect(),
        );
    }
    renderer.set_pipelined(false).unwrap();
    Some((trace, renderer.read_pixels().unwrap()))
}

/// Deterministic streaming waits for each frame's feedback and for the reads it starts, so a
/// fixed-step run is the same synchronous or pipelined, and the same twice.
#[test]
fn deterministic_streaming_is_the_same_pipelined_and_twice() {
    let _guard = gpu_lock();
    let Some((sync_trace, sync_image)) = deterministic_run(false, 160) else {
        return;
    };
    let (again_trace, again_image) = deterministic_run(false, 160).unwrap();
    assert_eq!(sync_trace, again_trace, "synchronous, run to run");
    assert_eq!(sync_image, again_image);
    assert!(
        sync_trace.windows(2).any(|w| w[0] != w[1]),
        "the path moves residency at all"
    );
    let (piped_trace, piped_image) = deterministic_run(true, 160).unwrap();
    assert_eq!(sync_trace, piped_trace, "pipelined equals synchronous");
    assert_eq!(different_pixels(&sync_image, &piped_image), 0);
}

/// The same run with the engine's worker pool at one thread and at its default, in processes
/// of their own (a pool is sized once per process): the same trace and the same frame.
#[test]
fn deterministic_streaming_is_the_same_across_worker_counts() {
    const CHILD: &str = "ACKEE_TEXTURE_STREAMING_CHILD";
    if let Some(threads) = std::env::var_os(CHILD) {
        let threads: usize = threads.to_string_lossy().parse().unwrap();
        let _ = ackee_core::tasks::configure(threads);
        if let Some((trace, image)) = deterministic_run(false, 128) {
            let digest = ackee_vfs::content_hash(
                &trace
                    .iter()
                    .flatten()
                    .flat_map(|level| level.unwrap_or(99).to_le_bytes())
                    .chain(image.rgba8.iter().copied())
                    .collect::<Vec<u8>>(),
            );
            println!("digest {digest:016x}");
        }
        return;
    }
    let _guard = gpu_lock();
    let run = |threads: &str| {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "deterministic_streaming_is_the_same_across_worker_counts",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, threads)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| line.strip_prefix("digest ").map(str::to_owned))
    };
    let one = run("1");
    let many = run("8");
    assert_eq!(one, many);
    if one.is_none() {
        eprintln!("skipping: no GPU in the child processes");
    }
}

/// Traced reflections sample streamed textures through the ray scene's table, which takes each
/// swapped texture's new view: a mirror floor under the textured quads draws, stays within the
/// budget and settles, and its frame is close to the fully resident one (the rays sample at the
/// level their cone asks for, which is never finer than what the main view keeps resident or
/// is clamped to it).
#[test]
fn traced_reflections_draw_with_streamed_textures() {
    let _guard = gpu_lock();
    let textures: Vec<StreamedTexture> = (0..6).map(|seed| texture(1024, seed)).collect();
    let quads: Vec<Quad> = (0..6)
        .map(|i| Quad {
            centre: Vec3::new(-2.5 + i as f32, 1.0, -1.0),
            side: 0.9,
            repeat: 0.5,
        })
        .collect();
    let build = |renderer: &mut Renderer| {
        let mut scene = scene(renderer, &textures, &quads, 4.0);
        // Looking along the floor at the quads stood above it, so the mirror shows them.
        *scene
            .world
            .get_mut::<Transform>(scene.camera)
            .expect("the camera") =
            Transform::from_xyz(0.0, 2.5, 4.0).looking_at(Vec3::new(0.0, 0.5, -1.0), Vec3::Y);
        let floor = renderer.upload_mesh(&MeshData::plane(30.0, 1.0));
        let mirror = renderer.create_material(MaterialDesc {
            base_color: [0.9, 0.9, 0.9, 1.0],
            metallic: 1.0,
            roughness: 0.05,
            ..Default::default()
        });
        scene.world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: floor,
                material: mirror,
            },
        ));
        scene
    };
    let traced = |renderer: &mut Renderer| {
        renderer.set_post_settings(PostSettings {
            bloom_intensity: 0.0,
            tonemapping: false,
            exposure: Exposure::Manual(1.0),
            reflections: Some(Reflections {
                mode: ReflectionMode::RayTraced,
                ..Default::default()
            }),
            ..Default::default()
        });
    };
    let Some(mut whole) = headless(160, Tier::Full) else {
        return;
    };
    if !whole.caps().ray_query {
        eprintln!("skipping: {} has no ray queries", whole.info().backend);
        return;
    }
    traced(&mut whole);
    let resident = build(&mut whole);
    let mut expected = render(&mut whole, &resident.world);
    for _ in 0..12 {
        expected = render(&mut whole, &resident.world);
    }
    let mut renderer = headless(160, Tier::Full).unwrap();
    traced(&mut renderer);
    budget(&mut renderer, 16);
    let scene = build(&mut renderer);
    let (image, _) = settle(&mut renderer, &scene.world, 80);
    save(&expected, "texture_streaming_rt_resident.png");
    save(&image, "texture_streaming_rt.png");
    let stats = renderer.texture_streaming_stats();
    assert!(stats.resident_bytes <= stats.budget_bytes);
    let mean = image
        .rgba8
        .iter()
        .zip(&expected.rgba8)
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum::<u64>() as f64
        / image.rgba8.len() as f64;
    assert!(
        mean < 2.0,
        "mean difference {mean} from the fully resident frame"
    );
}

/// Hot reload replaces a streamed texture under its handle: the old texture stops streaming, the
/// new picture streams in its place, and the material shows it.
#[test]
fn a_streamed_texture_replaced_by_hot_reload_keeps_its_handle() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(128, Tier::Full) else {
        return;
    };
    budget(&mut renderer, 64);
    let quads = [Quad {
        centre: Vec3::ZERO,
        side: 4.0,
        repeat: 0.5,
    }];
    let scene = scene(&mut renderer, &[texture(512, 5)], &quads, 3.0);
    settle(&mut renderer, &scene.world, 60);
    let handle = scene.textures[0];
    assert!(renderer.texture_resident_level(handle).is_some());
    let red = ImageData {
        width: 512,
        height: 512,
        rgba8: [255, 0, 0, 255].repeat(512 * 512),
    };
    assert!(renderer.replace_texture(handle, &red));
    let (image, _) = settle(&mut renderer, &scene.world, 60);
    let centre = image.pixel(64, 64);
    assert!(
        centre[0] > 200 && centre[1] < 40 && centre[2] < 40,
        "the new picture: {centre:?}"
    );
    let stats = renderer.texture_streaming_stats();
    assert_eq!(
        stats.streamed_textures, 1,
        "the old texture stopped streaming"
    );
    assert!(renderer.texture_resident_level(handle).is_some());
}

/// The Downlevel tier does not stream: with a budget set, a streamed texture loads every level,
/// as it did before there was streaming.
#[test]
fn the_downlevel_tier_loads_every_level() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(96, Tier::Downlevel) else {
        return;
    };
    budget(&mut renderer, 8);
    assert!(!renderer.texture_streaming_active());
    let texture = texture(512, 3);
    let handle =
        renderer.upload_texture_data(&TextureData::Streamed(texture), TextureOptions::COLOR);
    assert_eq!(renderer.texture_resident_level(handle), None);
    assert_eq!(renderer.texture_size(handle), Some((512, 512)));
    assert_eq!(renderer.texture_streaming_stats().streamed_textures, 0);
    // Whole, decoded to RGBA8 where the tier has no BC, or as BC: never only the tail.
    assert!(renderer.texture_bytes() >= 512 * 512);
    let _ = ColorSpace::Srgb;
}

/// A loose image that can be read again (ADR 0161): streamed, it keeps only its tail on the
/// CPU, reads its levels by loading itself again, and settles to the frame the same image
/// draws when it keeps its levels in memory.
#[test]
fn an_image_read_again_streams_what_one_kept_in_memory_streams() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(192, Tier::Full) else {
        return;
    };
    budget(&mut renderer, 64);
    let image = |seed: u32| ImageData {
        width: 1024,
        height: 1024,
        rgba8: (0..1024 * 1024 * 4u32)
            .map(|i| ((i / 4 % 1024) * 7 + (i / 4096) * 3 + seed * 50 + i % 4 * 60) as u8)
            .collect(),
    };
    let draw = |renderer: &mut Renderer, reloadable: bool| {
        let loads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_xyz(0.0, 3.0, 0.0).looking_at(Vec3::ZERO, -Vec3::Z),
            Camera {
                near: 0.1,
                far: 100.0,
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        let mut handles = Vec::new();
        for seed in 0..2 {
            let data = TextureData::Image(image(seed));
            let handle = match reloadable {
                true => {
                    let loads = loads.clone();
                    let reload: ackee_render::TextureReload = std::sync::Arc::new(move || {
                        loads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        Ok(TextureData::Image(image(seed)))
                    });
                    renderer.upload_texture_data_reloadable(
                        &data,
                        TextureOptions::COLOR,
                        None,
                        reload,
                    )
                }
                false => renderer.upload_texture_data(&data, TextureOptions::COLOR),
            };
            handles.push(handle);
            let mesh = renderer.upload_mesh(&MeshData::plane(1.5, 0.2));
            let material = renderer.create_material(MaterialDesc {
                template: MaterialTemplate::Unlit,
                base_color_texture: Some(handle.into()),
                ..Default::default()
            });
            world.spawn_bundle((
                Transform::from_xyz(seed as f32 * 1.6 - 0.8, 0.0, 0.0),
                MeshRenderer { mesh, material },
            ));
        }
        let (frame, _) = settle(renderer, &world, 60);
        let levels: Vec<_> = handles
            .iter()
            .map(|t| renderer.texture_resident_level(*t))
            .collect();
        (
            frame,
            levels,
            loads.load(std::sync::atomic::Ordering::Relaxed),
        )
    };
    let (kept, kept_levels, _) = draw(&mut renderer, false);
    let kept_cpu = renderer.texture_streaming_stats().cpu_bytes;
    let Some(mut fresh) = headless(192, Tier::Full) else {
        return;
    };
    budget(&mut fresh, 64);
    let (read_again, levels, loads) = draw(&mut fresh, true);
    let cpu = fresh.texture_streaming_stats().cpu_bytes;
    assert_eq!(levels, kept_levels);
    // Above the tail, which starts at level 3 (128 texels) of a 1024: levels were read.
    assert!(
        levels.iter().all(|l| l.is_some_and(|l| l < 3)),
        "{levels:?}"
    );
    assert!(
        loads >= 2,
        "each texture loaded itself again for its levels: {loads}"
    );
    assert!(
        kept_cpu >= 2 * 1024 * 1024 * 4,
        "one that keeps them holds its top levels: {kept_cpu}"
    );
    assert!(
        cpu < 256 * 1024,
        "one read again holds its tails alone: {cpu}"
    );
    save(&read_again, "texture_streaming_read_again.png");
    assert_eq!(different_pixels(&kept, &read_again), 0);
}
