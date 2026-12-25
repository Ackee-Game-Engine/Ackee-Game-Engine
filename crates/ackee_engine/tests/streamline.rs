//! NVIDIA Streamline behind a real window (Phase 117,
//! [ADR 0149](../../../docs/adr/0149-nvidia-streamline.md)): DLSS draws, Reflex runs through
//! Streamline's plugin rather than the driver's own interface, and Streamline's Frame Generation
//! shows more frames than are drawn, except where it must not:
//!
//! - while the game is paused, while a scene is loading, and while the game says a menu covers
//!   the screen;
//! - and it goes on after each, after the window is resized, and after it was switched off and
//!   on, which makes the swapchain again;
//! - a mode the GPU cannot do shows the most it can;
//! - no frame on the screen, generated or drawn, shows a UI that is gone: the screen's own
//!   pixels are read.
//!
//! **It puts a window on the screen, in front,** because NVIDIA's Frame Generation generates
//! only for the window that has the keyboard. So it is its own program and runs only when
//! asked, on a desk nobody is working at:
//!
//! ```text
//! ACKEE_DLSS_DIR=<Streamline's bin/x64> WGPU_BACKEND=vulkan \
//!     cargo test -p ackee_engine --test streamline -- --ignored
//! ```
//!
//! and again with `WGPU_BACKEND=dx12`. Without Streamline, or a GPU with Frame Generation, or
//! where the window did not get the keyboard, it says so and passes, unless
//! `ACKEE_REQUIRE_STREAMLINE=1`.

#![cfg_attr(
    windows,
    expect(
        unsafe_code,
        reason = "asks Windows which window has the keyboard and what colour the screen is"
    )
)]

#[cfg(not(windows))]
fn main() {
    println!("streamline: skipping, Streamline is for Windows only");
}

#[cfg(windows)]
fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let asked = arguments
        .iter()
        .any(|arg| arg == "--ignored" || arg == "--include-ignored");
    if arguments.iter().any(|arg| arg == "--list") {
        if asked {
            println!("streamline: test");
        }
        return;
    }
    if !asked {
        println!(
            "streamline: ignored (puts a window in front); run it with \
             `cargo test -p ackee_engine --test streamline -- --ignored`"
        );
        return;
    }
    windowed::run();
}

#[cfg(windows)]
mod windowed {
    use std::sync::{Arc, Mutex};

    use ackee_engine::App;
    use ackee_engine::core::Time;
    use ackee_engine::core::math::Vec3;
    use ackee_engine::ecs::World;
    use ackee_engine::platform::{FrameGeneration, WindowConfig};
    use ackee_engine::render::{
        AntiAliasing, Camera, DirectionalLight, FrameGenerationMode, MaterialDesc, MeshRenderer,
        Renderer, VsyncMode,
    };
    use ackee_engine::scene::ui::UiCanvas;
    use ackee_engine::scene::{PendingResolution, SceneChange, Transform};
    use ackee_engine::schedule::{Stage, system};

    const RED: [u8; 3] = [255, 0, 0];
    const GREEN: [u8; 3] = [0, 255, 0];

    /// What a stretch of frames does, and whether frames are generated in it.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Step {
        Start,
        Paused,
        Resumed,
        Loading,
        Loaded,
        Menu,
        MenuClosed,
        /// The UI panel turns from red to green.
        NewUi,
        Resized,
        Off,
        On,
        /// Six frames for each drawn, which only an RTX 50 card does.
        AskForSix,
    }

    impl Step {
        const ALL: [Self; 12] = [
            Self::Start,
            Self::Paused,
            Self::Resumed,
            Self::Loading,
            Self::Loaded,
            Self::Menu,
            Self::MenuClosed,
            Self::NewUi,
            Self::Resized,
            Self::Off,
            Self::On,
            Self::AskForSix,
        ];

        fn frames(self) -> usize {
            match self {
                Self::Start => 150,
                Self::NewUi | Self::Resized | Self::On => 120,
                _ => 60,
            }
        }

        /// Frames at its start in which what it changed settles.
        ///
        /// Behind a new swapchain NVIDIA's plugin generates for some 40 frames, stops for about
        /// 0.12 s and goes on, with the same options throughout and no fault reported
        /// (Streamline 2.14.16, Vulkan and D3D12). It was steady from the 57th frame on.
        fn settling(self) -> usize {
            match self {
                Self::Start | Self::Resized | Self::On => 90,
                _ => 30,
            }
        }

        fn generates(self) -> bool {
            !matches!(self, Self::Paused | Self::Loading | Self::Menu | Self::Off)
        }
    }

    #[derive(Debug, Default, Clone)]
    struct Seen {
        /// Frames drawn, and frames generated, after the step settled.
        drawn: u64,
        generated: u64,
        generator: Option<&'static str>,
        /// The screen's colour in the middle of the UI panel, after the step settled.
        panel: Vec<[u8; 3]>,
    }

    #[derive(Debug, Default)]
    struct Shared {
        reflex: Option<Result<&'static str, String>>,
        reflex_through: Option<&'static str>,
        backend: String,
        dlss: Option<&'static str>,
        most: u8,
        focused: bool,
        seen: Vec<(Step, Seen)>,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetDC(window: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
        fn ReleaseDC(window: *mut std::ffi::c_void, dc: *mut std::ffi::c_void) -> i32;
        fn GetForegroundWindow() -> *mut std::ffi::c_void;
        fn GetWindowThreadProcessId(window: *mut std::ffi::c_void, process: *mut u32) -> u32;
        fn ClientToScreen(window: *mut std::ffi::c_void, point: *mut [i32; 2]) -> i32;
    }
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn GetPixel(dc: *mut std::ffi::c_void, x: i32, y: i32) -> u32;
    }

    /// This process's window, if it is the one with the keyboard.
    fn foreground() -> Option<*mut std::ffi::c_void> {
        let mut process = 0;
        // SAFETY: plain queries; the handle is only compared and asked about.
        let window = unsafe { GetForegroundWindow() };
        // SAFETY: as above, with a live output.
        unsafe { GetWindowThreadProcessId(window, &raw mut process) };
        (process == std::process::id()).then_some(window)
    }

    /// What the screen shows at a point of the window's.
    fn on_screen(window: *mut std::ffi::c_void, at: [i32; 2]) -> [u8; 3] {
        let mut point = at;
        // SAFETY: the window is this process's own; the screen's device context is released.
        let colour = unsafe {
            ClientToScreen(window, &raw mut point);
            let dc = GetDC(std::ptr::null_mut());
            let colour = GetPixel(dc, point[0], point[1]);
            ReleaseDC(std::ptr::null_mut(), dc);
            colour
        };
        [colour as u8, (colour >> 8) as u8, (colour >> 16) as u8]
    }

    fn scene(world: &mut World) {
        let renderer = world.resource_mut::<Renderer>().unwrap();
        let mesh = renderer.upload_mesh(&ackee_engine::asset::MeshData::cube(1.0));
        let material = renderer.create_material(MaterialDesc {
            base_color: [0.6, 0.6, 0.7, 1.0],
            ..Default::default()
        });
        let mut post = renderer.post_settings();
        post.anti_aliasing = AntiAliasing::Dlss;
        renderer.set_post_settings(post);
        renderer.set_vsync_mode(VsyncMode::Off);
        world.spawn_bundle((
            Transform::from_xyz(0.0, 1.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y),
            Camera::default(),
        ));
        world.spawn_bundle((
            Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.4), Vec3::Y),
            DirectionalLight::default(),
        ));
        for x in -3..=3 {
            world.spawn_bundle((
                Transform::from_xyz(x as f32 * 1.4, 0.0, 0.0),
                MeshRenderer { mesh, material },
            ));
        }
    }

    pub fn run() {
        let required = std::env::var_os("ACKEE_REQUIRE_STREAMLINE").is_some_and(|v| v == "1");
        ackee_engine::render::allow_dlss(true);
        ackee_engine::render::allow_low_latency(true);
        let shared = Arc::new(Mutex::new(Shared::default()));
        let total: usize = Step::ALL.iter().map(|step| step.frames()).sum();
        let mut app = App::new();
        app.set_window(WindowConfig {
            title: "Ackee Streamline test".into(),
            width: 960,
            height: 540,
            vsync: false,
            // Room to look at the screen between presents, and motion to generate from.
            frame_rate_limit: 90.0,
            frame_generation: FrameGeneration::Times(2),
            ..Default::default()
        })
        .set_frame_limit(Some(total as u64))
        .add_startup_system(scene);
        let record = Arc::clone(&shared);
        let mut frame = 0usize;
        let mut before = (0u64, 0u64);
        app.add_system_to(
            Stage::PostUpdate,
            system(move |world: &mut World| {
                let mut first = 0;
                let step = Step::ALL
                    .into_iter()
                    .find(|step| {
                        let inside = frame < first + step.frames();
                        if !inside {
                            first += step.frames();
                        }
                        inside
                    })
                    .unwrap_or(Step::AskForSix);
                let begins = frame == first;
                let into = frame - first;
                frame += 1;
                let mut shared = record.lock().unwrap();

                // The cubes turn, so that a generated frame differs from the drawn ones.
                let angle = frame as f32 * 0.03;
                let cubes: Vec<_> = world
                    .query::<(ackee_engine::ecs::Entity, &MeshRenderer)>()
                    .map(|(entity, _)| entity)
                    .collect();
                for entity in cubes {
                    if let Some(transform) = world.get_mut::<Transform>(entity) {
                        transform.rotation = ackee_engine::core::math::Quat::from_rotation_y(angle);
                    }
                }
                let new_ui = Step::ALL.iter().position(|s| *s == Step::NewUi)
                    <= Step::ALL.iter().position(|s| *s == step);
                if world.resource::<UiCanvas>().is_none() {
                    world.insert_resource(UiCanvas::default());
                }
                let colour = match new_ui {
                    true => [0.0, 1.0, 0.0, 1.0],
                    false => [1.0, 0.0, 0.0, 1.0],
                };
                let canvas = world.resource_mut::<UiCanvas>().unwrap();
                canvas.commands.clear();
                canvas.rect([40.0, 40.0, 160.0, 120.0], colour);

                if let Some(time) = world.resource_mut::<Time>() {
                    time.set_paused(step == Step::Paused);
                }
                if step == Step::Loading {
                    // A change that never gets past its first frame.
                    world.insert_resource(SceneChange {
                        path: "nowhere.ron".into(),
                        progress: 0.0,
                        frames: 0,
                        swapping: false,
                    });
                } else if world.resource::<SceneChange>().is_some() {
                    world.remove_resource::<SceneChange>();
                }
                if begins && step == Step::Resized {
                    world.insert_resource(PendingResolution(Some((1280, 720))));
                }
                let renderer = world.resource_mut::<Renderer>().unwrap();
                renderer.set_frame_generation_paused(step == Step::Menu);
                renderer.set_frame_generation(match step {
                    Step::Off => FrameGenerationMode::Off,
                    Step::AskForSix => FrameGenerationMode::Times(6),
                    _ => FrameGenerationMode::DOUBLE,
                });
                if frame == 1 {
                    let low_latency = renderer.low_latency();
                    shared.reflex = Some(
                        low_latency
                            .availability()
                            .map(|technology| technology.name())
                            .map_err(|why| why.to_string()),
                    );
                    shared.reflex_through = low_latency.interface();
                    shared.backend = renderer.info().backend.clone();
                }

                let counts = (renderer.presented_frames(), renderer.generated_frames());
                if into == step.settling() {
                    before = counts;
                    shared.seen.push((step, Seen::default()));
                }
                if into > step.settling() {
                    let generator = renderer.frame_generator();
                    let window = foreground();
                    let seen = &mut shared.seen.last_mut().unwrap().1;
                    seen.generated = counts.1 - before.1;
                    seen.drawn = (counts.0 - before.0) - seen.generated;
                    seen.generator = generator;
                    if let Some(window) = window {
                        seen.panel.push(on_screen(window, [60, 60]));
                    }
                }
                if into + 1 == step.frames() {
                    shared.dlss = renderer.active_upscaler();
                    shared.most = shared.most.max(renderer.frame_generation_max());
                    if step == Step::Start {
                        shared.focused = foreground().is_some();
                    }
                }
            })
            .resource_mut::<Renderer>(),
        );
        if let Err(error) = app.run() {
            assert!(!required, "the window failed: {error}");
            println!("streamline: skipping, no window or renderer: {error}");
            return;
        }
        let shared = shared.lock().unwrap();
        let skip = |why: String| {
            assert!(!required, "ACKEE_REQUIRE_STREAMLINE=1: {why}");
            println!("streamline: skipping: {why}");
        };
        if shared.reflex_through != Some("Streamline") {
            return skip(format!(
                "Streamline does not serve the window (Reflex: {:?} through {:?})",
                shared.reflex, shared.reflex_through
            ));
        }
        println!(
            "streamline: {} on {}, {:?} draws, {} frames shown for each drawn at most",
            shared.reflex.as_ref().unwrap().as_ref().unwrap(),
            shared.backend,
            shared.dlss,
            shared.most
        );
        assert_eq!(shared.dlss, Some("dlss"));
        if !shared.focused {
            return skip("the window did not get the keyboard, so nothing is generated".into());
        }

        let mut failures = Vec::new();
        for (step, seen) in &shared.seen {
            println!(
                "{step:?}: {} drawn, {} generated ({:?}); the panel was {:?} on the screen",
                seen.drawn,
                seen.generated,
                seen.generator,
                distinct(&seen.panel)
            );
            if step.generates() {
                let times = match step {
                    Step::AskForSix => u64::from(shared.most),
                    _ => 2,
                };
                let expected = seen.drawn * (times - 1);
                // One or two may be dropped, and counts are read a frame late.
                if seen.generated + 4 < expected || seen.generated > expected + 4 {
                    failures.push(format!(
                        "{step:?}: {} generated for {} drawn, expected about {expected}",
                        seen.generated, seen.drawn
                    ));
                }
            } else if seen.generated > 0 {
                failures.push(format!(
                    "{step:?}: {} generated, expected none",
                    seen.generated
                ));
            }
            let wanted = match Step::ALL.iter().position(|s| s == step)
                >= Step::ALL.iter().position(|s| *s == Step::NewUi)
            {
                true => GREEN,
                false => RED,
            };
            let stale = seen.panel.iter().filter(|c| !close(**c, wanted)).count();
            if stale > 0 {
                failures.push(format!(
                    "{step:?}: {stale} of {} looks at the screen found another UI than {wanted:?}: {:?}",
                    seen.panel.len(),
                    distinct(&seen.panel)
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        println!("streamline: ok");
    }

    fn close(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 6)
    }

    fn distinct(colours: &[[u8; 3]]) -> Vec<[u8; 3]> {
        let mut seen = Vec::new();
        for colour in colours {
            if !seen.contains(colour) {
                seen.push(*colour);
            }
        }
        seen.truncate(6);
        seen
    }
}
