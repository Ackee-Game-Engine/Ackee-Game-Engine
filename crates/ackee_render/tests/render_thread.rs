//! Phase 23, step 5: the render thread. A pipelined renderer ([`Renderer::set_pipelined`])
//! draws each frame on a thread of its own while the caller simulates the next one; it must
//! present exactly what a synchronous renderer presents, and the two must actually overlap.
//!
//! CI's parity step cannot cover this path -- it is headless, and headless stays synchronous --
//! so these tests present through [`Renderer::recording`], the stand-in for a window, where the
//! thread runs as it does in the windowed player. The scene changes between frames the way a
//! game does while the thread is drawing: meshes uploaded and replaced, a texture replaced, a
//! material changed, an entity despawned, a setting changed, debug lines drawn. A write that
//! slipped past the rule that keeps the assets half's GPU writes out of a frame in flight
//! (Phase 23, step 4) would show up here as a frame that differs.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;
use std::time::Duration;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_core::profile;
use ackee_ecs::{Entity, World};
use ackee_render::{
    AntiAliasing, Camera, DebugLine, DirectionalLight, MaterialDesc, MaterialTexture, MeshRenderer,
    PointLight, PostSettings, PresentedImage, RenderError, Renderer, TextureOptions, Tier,
};
use ackee_scene::Transform;
use ackee_scene::ui::UiCanvas;

const OUTPUT: (u32, u32) = (256, 144);
/// How many frames a run draws.
const FRAMES: usize = 24;

/// These tests take turns on the GPU, and the profiler is the process's.
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn recording() -> Option<Renderer> {
    match pollster::block_on(Renderer::recording(
        &Renderer::create_instance(),
        OUTPUT.0,
        OUTPUT.1,
    )) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create a renderer: {e}"),
    }
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

fn checker(size: u32, dark: u8) -> ImageData {
    let mut rgba8 = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let value = if ((x / 8) + (y / 8)) % 2 == 0 {
                210
            } else {
                dark
            };
            rgba8.extend_from_slice(&[value, value, value, 255]);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

/// A lit scene that a game might be: a textured floor, three cubes that move, a sun with
/// shadows, a point light, a UI rectangle; and, as frames go by, what a game does between
/// them.
struct Scene {
    world: World,
    camera: Entity,
    cubes: [Entity; 3],
    cube_mesh: ackee_core::Handle<ackee_render::GpuMesh>,
    cube_materials: [ackee_core::Handle<ackee_render::Material>; 3],
    floor_texture: ackee_core::Handle<ackee_render::GpuTexture>,
    spawned: Option<Entity>,
}

impl Scene {
    fn new(renderer: &mut Renderer) -> Self {
        let mut world = World::new();
        let camera = world.spawn_bundle((
            Transform::from_xyz(0.0, 2.5, 7.0).looking_at(Vec3::ZERO, Vec3::Y),
            Camera {
                clear_color: [0.05, 0.06, 0.08, 1.0],
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default().looking_at(Vec3::new(-0.4, -1.0, -0.6), Vec3::Y),
            DirectionalLight::default(),
        ));
        world.spawn_bundle((
            Transform::from_xyz(1.5, 1.5, 1.0),
            PointLight {
                intensity: 400.0,
                ..Default::default()
            },
        ));
        let floor_texture = renderer.upload_texture_with(&checker(64, 60), TextureOptions::COLOR);
        let floor = renderer.create_material(MaterialDesc {
            base_color_texture: Some(MaterialTexture {
                texture: floor_texture,
                uv_set: 0,
            }),
            ..Default::default()
        });
        let plane = renderer.upload_mesh(&MeshData::plane(12.0, 4.0));
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: plane,
                material: floor,
            },
        ));
        let cube_mesh = renderer.upload_mesh(&MeshData::cube(1.0));
        let cube_materials = [
            [0.9, 0.2, 0.2, 1.0],
            [0.2, 0.8, 0.3, 1.0],
            [0.3, 0.4, 0.95, 1.0],
        ]
        .map(|base_color| {
            renderer.create_material(MaterialDesc {
                base_color,
                ..Default::default()
            })
        });
        let cubes = cube_materials.map(|material| {
            world.spawn_bundle((
                Transform::default(),
                MeshRenderer {
                    mesh: cube_mesh,
                    material,
                },
            ))
        });
        let mut canvas = UiCanvas::default();
        canvas.rect([100.0, 100.0, 300.0, 150.0], [0.95, 0.85, 0.1, 1.0]);
        world.insert_resource(canvas);
        let mut scene = Self {
            world,
            camera,
            cubes,
            cube_mesh,
            cube_materials,
            floor_texture,
            spawned: None,
        };
        scene.simulate(renderer, 0);
        scene
    }

    /// What the game does before frame `frame` is read: everything moves, and now and then an
    /// asset or a setting changes -- while a pipelined renderer is drawing the frame before.
    fn simulate(&mut self, renderer: &mut Renderer, frame: usize) {
        let t = frame as f32;
        for (i, &cube) in self.cubes.iter().enumerate() {
            let transform = self.world.get_mut::<Transform>(cube).unwrap();
            transform.translation = Vec3::new(-2.0 + 2.0 * i as f32 + 0.05 * t, 0.5, 0.2 * t.sin());
            transform.rotation = Quat::from_rotation_y(0.3 + 0.1 * t * (i + 1) as f32);
        }
        let camera = self.world.get_mut::<Transform>(self.camera).unwrap();
        *camera = Transform::from_xyz(0.05 * t, 2.5, 7.0).looking_at(Vec3::ZERO, Vec3::Y);
        renderer.draw_debug_lines([DebugLine {
            from: Vec3::new(-3.0, 0.1, 0.0),
            to: Vec3::new(-3.0 + 0.2 * t, 1.5, 0.0),
            color: [1.0, 0.2, 0.9, 1.0],
            on_top: true,
        }]);
        match frame {
            // A new mesh, placed in the arena the thread is drawing from.
            4 => {
                let sphere = renderer.upload_mesh(&MeshData::sphere(0.6, 24, 12));
                self.spawned = Some(self.world.spawn_bundle((
                    Transform::from_xyz(0.0, 1.8, -1.0),
                    MeshRenderer {
                        mesh: sphere,
                        material: self.cube_materials[1],
                    },
                )));
            }
            // A texture replaced in place.
            7 => {
                assert!(renderer.replace_texture(self.floor_texture, &checker(64, 20)));
            }
            // A material changed.
            9 => {
                assert!(renderer.update_material(
                    self.cube_materials[0],
                    MaterialDesc {
                        base_color: [0.95, 0.6, 0.1, 1.0],
                        roughness: 0.3,
                        ..Default::default()
                    }
                ));
            }
            // A mesh replaced in place, as lightning replaces its bolt.
            12 => {
                assert!(renderer.replace_mesh(self.cube_mesh, &MeshData::cube(0.8)));
            }
            // A setting the packet carries.
            14 => renderer.set_fog(ackee_render::fog::FogSettings {
                density: 0.08,
                height: 0.0,
                ..Default::default()
            }),
            // An entity gone.
            17 => {
                if let Some(entity) = self.spawned.take() {
                    self.world.despawn(entity);
                }
            }
            // Another upload after the despawn: the arena reuses what was freed.
            19 => {
                let small = renderer.upload_mesh(&MeshData::cube(0.4));
                self.world.spawn_bundle((
                    Transform::from_xyz(1.0, 2.0, 0.0),
                    MeshRenderer {
                        mesh: small,
                        material: self.cube_materials[2],
                    },
                ));
            }
            _ => {}
        }
    }
}

/// Spins for `work` on this thread: the part of a frame's simulation the test stands in for.
fn busy(work: Duration) {
    let until = std::time::Instant::now() + work;
    while std::time::Instant::now() < until {
        std::hint::spin_loop();
    }
}

/// Draws `FRAMES` frames of the scene, pipelined or not, each preceded by its simulation (in a
/// profiler scope, "simulate"), and returns what was presented.
fn run(
    pipelined: bool,
    anti_aliasing: AntiAliasing,
    generate: bool,
) -> Option<Vec<PresentedImage>> {
    let mut renderer = recording()?;
    if generate && renderer.caps().tier != Tier::Full {
        eprintln!("skipping: frame generation needs the Full tier");
        return None;
    }
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        anti_aliasing,
        ..Default::default()
    });
    renderer.set_frame_generation(generate);
    let mut scene = Scene::new(&mut renderer);
    renderer.set_pipelined(pipelined).unwrap();
    assert_eq!(renderer.pipelined(), pipelined);
    for frame in 0..FRAMES {
        profile::begin_frame(frame as u64);
        {
            let _simulate = profile::scope("simulate");
            scene.simulate(&mut renderer, frame);
            busy(Duration::from_millis(2));
        }
        {
            let _render = profile::scope("render");
            renderer.render_world(&scene.world).unwrap();
        }
        // A synchronous window presents the real frame after the draw (`App::frame`); a
        // pipelined renderer's thread does.
        if !pipelined {
            renderer.present_pending().unwrap();
        }
        profile::end_frame();
    }
    renderer.set_pipelined(false).unwrap();
    assert!(!renderer.pipelined());
    Some(renderer.take_presented_images())
}

fn same_presents(synchronous: &[PresentedImage], pipelined: &[PresentedImage], name: &str) {
    assert_eq!(
        synchronous.len(),
        pipelined.len(),
        "{name}: as many presents pipelined as not"
    );
    for (i, (a, b)) in synchronous.iter().zip(pipelined).enumerate() {
        assert_eq!(a.generated, b.generated, "{name}: present {i}'s kind");
        if a.image.rgba8 != b.image.rgba8 {
            save(
                &a.image,
                &format!("render_thread_{name}_{i}_synchronous.png"),
            );
            save(&b.image, &format!("render_thread_{name}_{i}_pipelined.png"));
            panic!("{name}: present {i} differs pipelined");
        }
    }
}

/// The overlap between the simulation of each frame and the render thread's draw of the frame
/// before it, from the profiler: (frames whose simulation overlapped the previous draw, the
/// frames compared, the time overlapped in all).
fn overlaps(frames: &[profile::FrameRecord]) -> (usize, usize, Duration) {
    // The track the draws are on: this run's render thread, named `ackee-render` (an earlier
    // test's thread had the name too, on a track of its own).
    let names = profile::thread_names();
    let render_thread = frames
        .iter()
        .flat_map(|frame| &frame.scopes)
        .find(|scope| scope.name == "render thread")
        .map(|scope| scope.thread)
        .expect("the render thread's draws are recorded");
    assert!(
        names
            .iter()
            .any(|(id, name)| *id == render_thread && name == "ackee-render"),
        "the render thread names its track: {names:?}"
    );
    let span = |frame: &profile::FrameRecord, name: &str, on_render_thread: bool| {
        frame
            .scopes
            .iter()
            .find(|scope| scope.name == name && (scope.thread == render_thread) == on_render_thread)
            .map(|scope| (scope.start, scope.start + scope.duration))
    };
    let (mut overlapped, mut compared, mut total) = (0, 0, Duration::ZERO);
    for pair in frames.windows(2) {
        let (Some(draw), Some(simulate)) = (
            span(&pair[0], "render thread", true),
            span(&pair[1], "simulate", false),
        ) else {
            continue;
        };
        compared += 1;
        let (start, end) = (draw.0.max(simulate.0), draw.1.min(simulate.1));
        if start < end {
            overlapped += 1;
            total += end - start;
        }
    }
    (overlapped, compared, total)
}

/// A pipelined renderer presents, frame for frame and byte for byte, what a synchronous one
/// presents, with the scene changing under it while it draws; and each frame's simulation ran
/// while the render thread was drawing the frame before -- measured, not assumed: the profiler's
/// timestamps of the simulation of frame N + 1 fall inside the render thread's draw of N.
#[test]
fn a_pipelined_renderer_presents_what_a_synchronous_one_does_while_the_next_frame_simulates() {
    let _gpu = one_at_a_time();
    profile::set_enabled(true);
    profile::set_capacity(FRAMES * 2);
    profile::clear();
    let Some(synchronous) = run(false, AntiAliasing::Taa, false) else {
        profile::set_enabled(false);
        return;
    };
    let unthreaded = profile::frames();
    profile::clear();
    let pipelined = run(true, AntiAliasing::Taa, false).unwrap();
    let threaded = profile::frames();
    profile::set_enabled(false);

    assert_eq!(synchronous.len(), FRAMES);
    same_presents(&synchronous, &pipelined, "taa");
    save(&pipelined[FRAMES - 1].image, "render_thread_last.png");

    // Synchronous: nothing on the render thread's track, so nothing overlaps.
    assert!(
        unthreaded.iter().all(|frame| frame
            .scopes
            .iter()
            .all(|scope| scope.name != "render thread")),
        "a synchronous renderer draws on the caller's thread"
    );
    let (overlapped, compared, total) = overlaps(&threaded);
    eprintln!(
        "pipelined: {overlapped} of {compared} frames' simulations overlapped the draw before \
         them, {:.2} ms in all",
        total.as_secs_f64() * 1000.0
    );
    assert!(compared >= FRAMES - 2, "{compared} frames compared");
    // Every frame after the first overlaps unless the machine stalled the thread; the draw of a
    // recording renderer, which reads each image back, takes longer than the 2 ms simulated.
    assert!(
        overlapped * 10 >= compared * 9,
        "only {overlapped} of {compared} simulations overlapped the draw before them"
    );
}

/// With frame generation, the render thread presents the generated frame and then the real
/// one, in the order and with the images a synchronous window presents.
#[test]
fn a_pipelined_renderer_presents_generated_and_real_frames_in_turn() {
    let _gpu = one_at_a_time();
    let Some(synchronous) = run(false, AntiAliasing::Taa, true) else {
        return;
    };
    let pipelined = run(true, AntiAliasing::Taa, true).unwrap();
    // The first frame starts the generator over and shows once; every later one twice.
    assert_eq!(synchronous.len(), 2 * FRAMES - 1);
    for (i, present) in pipelined.iter().enumerate() {
        assert_eq!(present.generated, i % 2 == 1, "present {i}");
    }
    same_presents(&synchronous, &pipelined, "frame_generation");
}

/// What only the frame half knows reads back a frame late while it is away, a resize and a
/// setting go with the next packet, and taking the frame half back makes it current.
#[test]
fn what_the_frame_half_publishes_is_a_frame_late_and_commands_follow_the_packet() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = recording() else {
        return;
    };
    let mut scene = Scene::new(&mut renderer);
    renderer.set_pipelined(true).unwrap();
    for frame in 0..3 {
        scene.simulate(&mut renderer, frame);
        renderer.render_world(&scene.world).unwrap();
    }
    assert_eq!(renderer.render_size(), OUTPUT);
    // The frame half is away: the new size is the main thread's at once and the frame's with
    // the next packet.
    renderer.resize(320, 180);
    assert_eq!(renderer.size(), (320, 180));
    assert_eq!(
        renderer.render_size(),
        OUTPUT,
        "published before the resize"
    );
    renderer.set_render_scale(0.5);
    assert_eq!(
        renderer.render_size(),
        OUTPUT,
        "a setting waits for the packet too"
    );
    scene.simulate(&mut renderer, 3);
    // The next frame is read at the size the last draw left, and the resize goes with it.
    renderer.render_world(&scene.world).unwrap();
    renderer.finish_drawing().unwrap();
    assert_eq!(renderer.render_size(), (160, 90), "current once taken back");
    scene.simulate(&mut renderer, 4);
    renderer.render_world(&scene.world).unwrap();
    renderer.set_pipelined(false).unwrap();
    let images = renderer.take_presented_images();
    assert_eq!(images.len(), 5);
    for image in &images[..3] {
        assert_eq!((image.image.width, image.image.height), OUTPUT);
    }
    for image in &images[3..] {
        assert_eq!((image.image.width, image.image.height), (320, 180));
    }
}
