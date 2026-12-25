//! The [`App`] builder and per-frame update.

use std::time::Duration;

use ackee_asset::ImageData;
use ackee_core::Time;
use ackee_ecs::World;
use ackee_platform::{Input, WindowConfig};
use ackee_render::Renderer;

use crate::error::EngineError;
use crate::schedule::{IntoSystemSpec, Schedule, Stage};

/// Extends an [`App`] with systems, resources and startup logic.
pub trait Plugin {
    fn build(&self, app: &mut App);
}

/// Insert this resource from any system to close the app after the current frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct AppExit;

type StartupSystem = Box<dyn FnOnce(&mut World)>;
type ShutdownSystem = Box<dyn FnOnce(&mut World)>;

/// An Ackee application: a world, the systems that update it, and how to run it.
pub struct App {
    pub(crate) world: World,
    pub(crate) startup: Vec<StartupSystem>,
    pub(crate) schedule: Schedule,
    pub(crate) shutdown: Vec<ShutdownSystem>,
    pub(crate) window: WindowConfig,
    pub(crate) frame_limit: Option<u64>,
    pub(crate) fixed_delta: Option<Duration>,
    /// Whether a windowed run keeps its window off the screen ([`App::hide_window`]).
    pub(crate) hidden_window: bool,
    /// The windowed runner's pacing: the frame rate limit, and frame generation's real frames.
    /// `None` everywhere else, where nothing is limited or left waiting to be presented.
    pub(crate) pacer: Option<crate::frame_pacing::FramePacer>,
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App")
            .field("world", &self.world)
            .field("startup_systems", &self.startup.len())
            .field("schedule", &self.schedule)
            .field("window", &self.window)
            .finish()
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    /// Creates an app with the `Time`, `FixedTime` (60 Hz) and `Input` resources.
    pub fn new() -> Self {
        ackee_core::log::init();
        let mut world = World::new();
        world.insert_resource(Time::default());
        world.insert_resource(ackee_core::FixedTime::default());
        world.insert_resource(Input::default());
        Self {
            world,
            startup: Vec::new(),
            schedule: {
                // Whatever an app's systems are, the renderer is guarded: a system that
                // reaches it says so (see `Schedule::guard_resource`).
                let mut schedule = Schedule::new();
                schedule.guard_resource::<Renderer>();
                schedule
            },
            shutdown: Vec::new(),
            window: WindowConfig::default(),
            frame_limit: None,
            fixed_delta: None,
            hidden_window: false,
            pacer: None,
        }
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    pub fn set_window(&mut self, window: WindowConfig) -> &mut Self {
        self.window = window;
        self
    }

    pub fn add_plugin(&mut self, plugin: impl Plugin) -> &mut Self {
        plugin.build(self);
        self
    }

    /// Runs once, after the renderer exists (so it can upload meshes and textures).
    pub fn add_startup_system(&mut self, system: impl FnOnce(&mut World) + 'static) -> &mut Self {
        self.startup.push(Box::new(system));
        self
    }

    /// Runs every frame in [`Stage::Update`], in the order added.
    pub fn add_system(&mut self, system: impl FnMut(&mut World) + 'static) -> &mut Self {
        self.schedule.add_system(Stage::Update, system);
        self
    }

    /// Adds a system to a stage: a closure, or a [`system`](crate::schedule::system) with
    /// a label and ordering constraints.
    pub fn add_system_to(&mut self, stage: Stage, system: impl IntoSystemSpec) -> &mut Self {
        self.schedule.add_system(stage, system);
        self
    }

    pub fn schedule(&self) -> &Schedule {
        &self.schedule
    }

    pub fn schedule_mut(&mut self) -> &mut Schedule {
        &mut self.schedule
    }

    /// The whole schedule as text, module systems (Phase 26) among the engine's: every stage,
    /// its layers, and what each system declared.
    pub fn describe_schedule(&mut self) -> String {
        self.schedule.describe(&mut self.world)
    }

    /// One stage's layers, by system label.
    pub fn run_order(&mut self, stage: Stage) -> Vec<Vec<String>> {
        self.schedule.run_order(stage, &mut self.world)
    }

    /// Runs once when the app stops (window closed, `AppExit`, frame limit, or end of a
    /// headless run), e.g. to write reports or recordings.
    pub fn add_shutdown_system(&mut self, system: impl FnOnce(&mut World) + 'static) -> &mut Self {
        self.shutdown.push(Box::new(system));
        self
    }

    /// Exits after this many frames (useful for smoke tests).
    pub fn set_frame_limit(&mut self, frames: Option<u64>) -> &mut Self {
        self.frame_limit = frames;
        self
    }

    /// Keeps a windowed run's window off the screen: made, drawn to and presented to, and
    /// never shown or given the keyboard. For tests that need a window's swapchain on a desk
    /// someone is working at; `ACKEE_WINDOW=hidden` does the same for any windowed run.
    #[doc(hidden)]
    pub fn hide_window(&mut self) -> &mut Self {
        self.hidden_window = true;
        self
    }

    /// Advances time by a fixed amount each frame instead of the wall clock.
    pub fn set_fixed_delta(&mut self, delta: Option<Duration>) -> &mut Self {
        self.fixed_delta = delta;
        self
    }

    /// Opens a window and runs until it is closed, `AppExit` is inserted, or the frame limit is hit.
    pub fn run(self) -> Result<(), EngineError> {
        crate::runner::run_windowed(self)
    }

    /// Runs `frames` frames into an offscreen target and returns the final image.
    ///
    /// Uses a fixed 1/60 s time step unless [`App::set_fixed_delta`] set another.
    pub fn run_headless(
        self,
        width: u32,
        height: u32,
        frames: u64,
    ) -> Result<ImageData, EngineError> {
        self.headless(width, height, frames, None)
    }

    /// [`run_headless`](App::run_headless) that also records how long each frame took.
    ///
    /// Every frame waits for the GPU to finish before it is timed, so the times cover the
    /// GPU's work as well as the CPU's — which a plain headless run does not do, leaving the
    /// GPU a frame or two behind. Frames the app exits before are not timed.
    pub fn run_headless_timed(
        self,
        width: u32,
        height: u32,
        frames: u64,
        times: &mut Vec<Duration>,
    ) -> Result<ImageData, EngineError> {
        self.headless(width, height, frames, Some(times))
    }

    fn headless(
        mut self,
        width: u32,
        height: u32,
        frames: u64,
        mut times: Option<&mut Vec<Duration>>,
    ) -> Result<ImageData, EngineError> {
        let mut renderer = pollster::block_on(Renderer::headless(width, height))?;
        crate::runner::apply_render_pipeline(&mut renderer, &self.window);
        // Stored and read back by name, and ignored: an offscreen renderer never generates,
        // never lets a timer choose its render scale, and never waits for a display or a limit.
        renderer.set_frame_generation(crate::runner::frame_generation_mode(
            self.window.frame_generation,
        ));
        crate::runner::apply_dynamic_resolution(&mut renderer, &self.window);
        apply_presentation(&mut renderer, &self.window);
        self.fixed_delta
            .get_or_insert(Duration::from_secs_f64(1.0 / 60.0));
        ackee_render::insert_renderer(&mut self.world, renderer);
        self.run_startup();
        for _ in 0..frames {
            let started = std::time::Instant::now();
            self.frame()?;
            if let Some(times) = times.as_deref_mut() {
                self.world
                    .resource::<Renderer>()
                    .expect("renderer resource exists")
                    .wait_for_gpu()?;
                times.push(started.elapsed());
            }
            if self.world.resource::<AppExit>().is_some()
                || self
                    .world
                    .resource::<ackee_scene::QuitRequested>()
                    .is_some()
            {
                break;
            }
        }
        let image = self
            .world
            .resource::<Renderer>()
            .expect("renderer resource exists")
            .read_pixels()?;
        self.run_shutdown();
        Ok(image)
    }

    /// Renders `frames` frames offline, each accumulated from `samples` sub-frames, handing
    /// every finished frame to `on_frame`.
    ///
    /// This is what `ackee render` runs: a replay, at whatever resolution and however many
    /// samples someone is willing to wait for, rather than whatever the window happened to be
    /// and whatever the temporal filter managed in one frame.
    ///
    /// Each sub-frame is a real step of the simulation, of `1 / samples` of the frame's own
    /// step, jittered inside its pixel by a Halton pair. Averaging them is both the
    /// anti-aliasing and the motion blur: a shutter open for the whole frame is exactly what
    /// several steps averaged together are. At one sample the step is the frame's own and the
    /// jitter is nothing, so a capture of one sample is the frame the player would have shown.
    ///
    /// The accumulation is in linear light. Averaging the eight-bit values a frame is stored
    /// as would brighten every edge, because halfway between black and white in that encoding
    /// is not half the light.
    ///
    /// Nothing here reads a clock: the step is fixed, the jitter is a function of the sample's
    /// index, and two runs of the same replay write the same files.
    pub fn run_capture(
        mut self,
        width: u32,
        height: u32,
        frames: u64,
        samples: u32,
        mut on_frame: impl FnMut(u64, &ImageData) -> Result<(), EngineError>,
    ) -> Result<(), EngineError> {
        let samples = samples.max(1);
        let mut renderer = pollster::block_on(Renderer::headless(width, height))?;
        crate::runner::apply_render_pipeline(&mut renderer, &self.window);
        // Stored and read back by name, and ignored: a capture never sees a generated frame,
        // and is drawn at the fixed scale whatever dynamic resolution says.
        renderer.set_frame_generation(crate::runner::frame_generation_mode(
            self.window.frame_generation,
        ));
        crate::runner::apply_dynamic_resolution(&mut renderer, &self.window);
        apply_presentation(&mut renderer, &self.window);
        let frame_delta = self
            .fixed_delta
            .unwrap_or(Duration::from_secs_f64(1.0 / 60.0));
        // The simulation steps once per sub-frame, so its step is the frame's divided.
        self.fixed_delta = Some(frame_delta / samples);
        ackee_render::insert_renderer(&mut self.world, renderer);
        self.run_startup();

        let texels = (width as usize) * (height as usize) * 4;
        let mut accumulator = vec![0.0f32; texels];
        let mut finished = ImageData {
            width,
            height,
            rgba8: vec![0; texels],
        };
        for frame in 0..frames {
            accumulator.fill(0.0);
            let mut taken = 0.0f32;
            for sample in 0..samples {
                let jitter = match samples {
                    // One sample sits where the pixel is, which is what makes a capture of one
                    // sample the frame the player would have shown.
                    1 => None,
                    _ => Some(ackee_core::math::Vec2::new(
                        (halton(sample + 1, 2) - 0.5) * 2.0 / width as f32,
                        (halton(sample + 1, 3) - 0.5) * 2.0 / height as f32,
                    )),
                };
                if let Some(renderer) = self.world.resource_mut::<Renderer>() {
                    renderer.set_capture_jitter(jitter);
                }
                self.frame()?;
                let image = self
                    .world
                    .resource::<Renderer>()
                    .expect("renderer resource exists")
                    .read_pixels()?;
                for (into, &byte) in accumulator.iter_mut().zip(image.rgba8.iter()) {
                    *into += srgb_to_linear(byte);
                }
                taken += 1.0;
                if self.should_stop() {
                    break;
                }
            }
            for (byte, &total) in finished.rgba8.iter_mut().zip(accumulator.iter()) {
                *byte = linear_to_srgb(total / taken.max(1.0));
            }
            on_frame(frame, &finished)?;
            // A game that quits stops the capture too, as it stops the other loops.
            if self.should_stop() {
                break;
            }
        }
        if let Some(renderer) = self.world.resource_mut::<Renderer>() {
            renderer.set_capture_jitter(None);
        }
        self.run_shutdown();
        Ok(())
    }

    /// The movie render (Phase 81c): [`run_capture`](App::run_capture)'s accumulation, with
    /// what `ackee render --sequence` writes beside the PNGs.
    ///
    /// Each frame is `options.samples` sub-frames, each a real step of `1 / samples` of the
    /// frame's (`1 / options.fps` seconds), jittered by a Halton pair; the finished frame is
    /// their average in linear light. Where an EXR is asked for, the scene's own linear light
    /// before the post chain is averaged too; the passes asked for (depth, normals, motion,
    /// object ids) are read on the middle sub-frame, the shutter's centre. Asking for object
    /// ids draws static meshes on the vertex path, which draws the same frame as the meshlet
    /// path, because the meshlet path draws no ids.
    ///
    /// `on_frame` gets each frame with its [`FrameInfo`](crate::movie::FrameInfo) and its
    /// object ids, if asked for, already hashed from the entities' paths into `ids`.
    pub fn run_movie(
        mut self,
        width: u32,
        height: u32,
        frames: u64,
        options: &crate::movie::MovieOptions,
        ids: &mut crate::movie::ObjectIds,
        mut on_frame: impl FnMut(crate::movie::MovieFrame<'_>) -> Result<(), EngineError>,
    ) -> Result<(), EngineError> {
        let samples = options.samples.max(1);
        let fps = match options.fps.is_finite() && options.fps > 0.0 {
            true => options.fps,
            false => 60.0,
        };
        let mut renderer = pollster::block_on(Renderer::headless(width, height))?;
        crate::runner::apply_render_pipeline(&mut renderer, &self.window);
        renderer.set_frame_generation(crate::runner::frame_generation_mode(
            self.window.frame_generation,
        ));
        crate::runner::apply_dynamic_resolution(&mut renderer, &self.window);
        apply_presentation(&mut renderer, &self.window);
        renderer.set_capture_passes(options.passes);
        if options.passes.object_ids {
            // The meshlet path draws no ids; the vertex path draws the same frame.
            let _ = renderer.set_gpu_driven(false);
        }
        let frame_delta = Duration::from_secs_f64(1.0 / f64::from(fps));
        self.fixed_delta = Some(frame_delta / samples);
        ackee_render::insert_renderer(&mut self.world, renderer);
        self.run_startup();

        let texels = (width as usize) * (height as usize) * 4;
        let mut accumulator = vec![0.0f32; texels];
        let mut hdr_sum = vec![[0.0f32; 4]; (width as usize) * (height as usize)];
        let mut finished = ImageData {
            width,
            height,
            rgba8: vec![0; texels],
        };
        let middle = samples / 2;
        for frame in 0..frames {
            accumulator.fill(0.0);
            hdr_sum.fill([0.0; 4]);
            let mut taken = 0.0f32;
            let mut passes = ackee_render::CapturePasses::default();
            let mut info = crate::movie::FrameInfo::default();
            for sample in 0..samples {
                let jitter = match samples {
                    1 => None,
                    _ => Some(ackee_core::math::Vec2::new(
                        (halton(sample + 1, 2) - 0.5) * 2.0 / width as f32,
                        (halton(sample + 1, 3) - 0.5) * 2.0 / height as f32,
                    )),
                };
                if let Some(renderer) = self.world.resource_mut::<Renderer>() {
                    renderer.set_capture_jitter(jitter);
                }
                self.frame()?;
                let renderer = self
                    .world
                    .resource::<Renderer>()
                    .expect("renderer resource exists");
                let image = renderer.read_pixels()?;
                for (into, &byte) in accumulator.iter_mut().zip(image.rgba8.iter()) {
                    *into += srgb_to_linear(byte);
                }
                if options.exr.is_some() {
                    let (w, h, pixels) = renderer.read_hdr_pixels()?;
                    if (w, h) == (width, height) {
                        for (sum, pixel) in hdr_sum.iter_mut().zip(&pixels) {
                            for c in 0..4 {
                                sum[c] += pixel[c];
                            }
                        }
                    }
                }
                if sample == middle || (sample + 1 == samples && sample < middle) {
                    passes = renderer.read_capture_passes()?;
                    info = crate::movie::FrameInfo::of(&self.world, frame, fps);
                }
                taken += 1.0;
                if self.should_stop() {
                    break;
                }
            }
            let mut linear = vec![0.0f32; texels];
            for ((byte, out), &total) in finished
                .rgba8
                .iter_mut()
                .zip(linear.iter_mut())
                .zip(accumulator.iter())
            {
                *out = total / taken.max(1.0);
                *byte = linear_to_srgb(*out);
            }
            let hdr: Option<Vec<[f32; 4]>> = options.exr.map(|_| {
                hdr_sum
                    .iter()
                    .map(|p| p.map(|c| c / taken.max(1.0)))
                    .collect()
            });
            // The motion was the middle sub-frame's, a `1 / samples` step: a frame's is that
            // many times as long.
            if let Some(motion) = passes.motion.as_mut() {
                for m in motion.iter_mut() {
                    *m = [m[0] * samples as f32, m[1] * samples as f32];
                }
            }
            let object_ids = passes
                .object_ids
                .as_ref()
                .map(|pixels| ids.assign(&self.world, pixels));
            on_frame(crate::movie::MovieFrame {
                info,
                display: &finished,
                display_linear: &linear,
                hdr: hdr.as_deref(),
                passes,
                ids: object_ids,
            })?;
            if self.should_stop() {
                break;
            }
        }
        if let Some(renderer) = self.world.resource_mut::<Renderer>() {
            renderer.set_capture_jitter(None);
            renderer.set_capture_passes(Default::default());
        }
        self.run_shutdown();
        Ok(())
    }

    /// Runs `frames` frames without a window or GPU (gameplay, physics and scripts only),
    /// with a fixed 1/60 s time step unless another was set. Returns the final world.
    pub fn run_simulation(mut self, frames: u64) -> Result<World, EngineError> {
        self.fixed_delta
            .get_or_insert(Duration::from_secs_f64(1.0 / 60.0));
        self.run_startup();
        for _ in 0..frames {
            self.frame()?;
            if self.world.resource::<AppExit>().is_some()
                || self
                    .world
                    .resource::<ackee_scene::QuitRequested>()
                    .is_some()
            {
                break;
            }
        }
        self.run_shutdown();
        Ok(self.world)
    }

    /// Starts the game (its startup systems) and hands it back to be stepped by hand, with
    /// a fixed 1/60 s time step unless another was set: for tests and tools that run several
    /// worlds in one process, such as a server and its clients.
    pub fn into_simulation(mut self) -> Result<Simulation, EngineError> {
        self.fixed_delta
            .get_or_insert(Duration::from_secs_f64(1.0 / 60.0));
        self.run_startup();
        Ok(Simulation { app: self })
    }

    pub(crate) fn run_shutdown(&mut self) {
        for system in std::mem::take(&mut self.shutdown) {
            system(&mut self.world);
        }
    }

    pub(crate) fn run_startup(&mut self) {
        for system in std::mem::take(&mut self.startup) {
            system(&mut self.world);
        }
    }

    /// Whether gameplay asked to stop: `AppExit`, or a quit (ABI 1.12).
    fn should_stop(&self) -> bool {
        self.world.resource::<AppExit>().is_some()
            || self
                .world
                .resource::<ackee_scene::QuitRequested>()
                .is_some()
    }

    /// One frame: advance time, run the schedule, render, clear per-frame input.
    pub(crate) fn frame(&mut self) -> Result<(), EngineError> {
        let fixed_delta = self.fixed_delta;
        let time = self
            .world
            .resource_mut::<Time>()
            .expect("Time resource exists");
        match fixed_delta {
            Some(delta) => time.update_with_delta(delta),
            None => time.update(),
        }
        let frame = time.frame();
        let delta = time.delta();
        // The on-screen controls follow the screen's size and safe area before the fingers are
        // read; long presses come due on the frame's clock, before gameplay reads them.
        // A replay's fingers come with the rest of its input, which reads them itself.
        if self.world.resource::<crate::game::InputReplay>().is_none() {
            crate::touch_controls::lay_out(&mut self.world);
            if let Some(input) = self.world.resource_mut::<Input>() {
                input.advance_touch(delta.as_secs_f64());
            }
        }
        // The date and time gameplay reads this frame (ADR 0153): the machine's in a run that
        // takes real time, one that repeats in a run that does not.
        crate::wall_clock::advance(&mut self.world, fixed_delta.is_some());
        ackee_core::profile::begin_frame(frame);
        ackee_report::set_frame(frame);
        ackee_report::telemetry_frame();
        let frame_scope = ackee_core::profile::scope("frame");

        self.schedule.run(&mut self.world);

        if self.world.resource::<Renderer>().is_some() {
            ackee_core::profile_scope!("render");
            // The game's time for material graphs (Phase 74), at the frame it is drawn.
            crate::material_graphs::feed_material_time(&mut self.world);
            // And each entity's own material parameters (Phase 74c), as they stand now.
            crate::entity_materials::update_entity_materials(&mut self.world);
            let _memory = crate::memory_report::RENDER.enter();
            #[cfg(not(target_arch = "wasm32"))]
            crate::gpu_capture::before_render(&self.world, frame);
            self.world
                .resource_scope::<Renderer, _>(|world, renderer| renderer.render_world(world))?;
            // A window generating frames has presented the generated frame; the real one
            // follows it, paced (`runner.rs`). A render thread presents it itself, paced there
            // ([`Renderer::set_pipelined`]).
            if let Some(pacer) = self.pacer.as_mut() {
                let renderer = self
                    .world
                    .resource_mut::<Renderer>()
                    .expect("checked above");
                if !renderer.pipelined() {
                    pacer.present_real_frame(renderer)?;
                }
            }
            // A fixed time step is what a run that must reproduce itself uses — a replay, a
            // headless capture, a parity screenshot — and virtual geometry's cluster pages are
            // read on the VFS workers, so which of them is resident on a given frame otherwise
            // depends on how fast the disk was. That is one page of detail on one statue, and
            // it is the difference between two runs of the same replay. So a fixed-step run
            // waits for the reads it started; a wall-clock one never does, because waiting for
            // the disk is the one thing a frame must not do.
            if fixed_delta.is_some() {
                let renderer = self
                    .world
                    .resource_mut::<Renderer>()
                    .expect("checked above");
                renderer.set_deterministic_streaming(true);
                renderer.finish_virtual_streaming();
            }
        }
        // The same for preloads (Phase 32b): a fixed-step run finishes what it started at the
        // end of the frame, so what gameplay reads of their progress is the same on every run.
        if fixed_delta.is_some()
            && self
                .world
                .resource::<crate::preload::BackgroundPreloads>()
                .is_none()
        {
            crate::preload::finish_preloads(&mut self.world);
        }
        drop(frame_scope);
        ackee_core::profile::end_frame();
        crate::game::end_ui_frame(&mut self.world);

        if let Some(input) = self.world.resource_mut::<Input>() {
            input.end_frame();
        }
        Ok(())
    }

    /// Waits for the frame rate limit, where the windowed runner paces frames: after the frame
    /// is presented, before the next reads its input (`frame_pacing.rs`).
    pub(crate) fn limit_frame_rate(&mut self) {
        if let (Some(pacer), Some(renderer)) =
            (self.pacer.as_mut(), self.world.resource_mut::<Renderer>())
        {
            pacer.limit_frame_rate(renderer);
        }
    }

    pub(crate) fn frame_count(&self) -> u64 {
        self.world.resource::<Time>().map_or(0, Time::frame)
    }
}

/// A started game without a window or GPU, stepped one frame at a time. See
/// [`App::into_simulation`].
pub struct Simulation {
    app: App,
}

impl std::fmt::Debug for Simulation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Simulation")
            .field("frame", &self.app.world.resource::<Time>().map(Time::frame))
            .finish()
    }
}

impl Simulation {
    /// Runs one frame.
    pub fn step(&mut self) -> Result<(), EngineError> {
        self.app.frame()
    }

    pub fn world(&self) -> &World {
        &self.app.world
    }

    pub fn world_mut(&mut self) -> &mut World {
        &mut self.app.world
    }

    /// See [`App::describe_schedule`].
    pub fn describe_schedule(&mut self) -> String {
        self.app.describe_schedule()
    }

    /// See [`App::run_order`].
    pub fn run_order(&mut self, stage: Stage) -> Vec<Vec<String>> {
        self.app.run_order(stage)
    }

    /// Runs the shutdown systems and returns the world.
    pub fn finish(mut self) -> World {
        self.app.run_shutdown();
        self.app.world
    }
}

/// Hands a window's V-Sync and frame rate limit to a renderer without a window, which stores
/// them so a game reads back what the project set, and acts on neither.
fn apply_presentation(renderer: &mut Renderer, window: &WindowConfig) {
    renderer.set_vsync_mode(match window.vsync {
        true => ackee_render::VsyncMode::On,
        false => ackee_render::VsyncMode::Off,
    });
    renderer.set_frame_rate_limit(window.frame_rate_limit);
}

/// The Halton sequence's `index`-th value in `base`: an even spread with no clumping, which is
/// what a capture's sub-frames want inside their pixel.
fn halton(mut index: u32, base: u32) -> f32 {
    let mut result = 0.0;
    let mut fraction = 1.0 / base as f32;
    while index > 0 {
        result += fraction * (index % base) as f32;
        index /= base;
        fraction /= base as f32;
    }
    result
}

/// One channel of a stored frame, as light.
fn srgb_to_linear(byte: u8) -> f32 {
    let c = f32::from(byte) / 255.0;
    match c <= 0.04045 {
        true => c / 12.92,
        false => ((c + 0.055) / 1.055).powf(2.4),
    }
}

/// And back again.
fn linear_to_srgb(value: f32) -> u8 {
    let c = value.clamp(0.0, 1.0);
    let encoded = match c <= 0.0031308 {
        true => c * 12.92,
        false => 1.055 * c.powf(1.0 / 2.4) - 0.055,
    };
    (encoded * 255.0).round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    struct CounterPlugin(Rc<Cell<u32>>);

    impl Plugin for CounterPlugin {
        fn build(&self, app: &mut App) {
            let counter = self.0.clone();
            app.add_system(move |_| counter.set(counter.get() + 1));
        }
    }

    #[test]
    fn frames_advance_time_and_run_systems_in_order() {
        let ticks = Rc::new(Cell::new(0));
        let order = Rc::new(std::cell::RefCell::new(Vec::new()));
        let mut app = App::new();
        app.set_fixed_delta(Some(Duration::from_millis(10)));
        app.add_plugin(CounterPlugin(ticks.clone()));
        let (a, b) = (order.clone(), order.clone());
        app.add_system(move |_| a.borrow_mut().push("a"));
        app.add_system(move |_| b.borrow_mut().push("b"));
        app.add_startup_system(|world| {
            world.insert_resource(42u32);
        });

        app.run_startup();
        for _ in 0..3 {
            app.frame().unwrap();
        }
        assert_eq!(ticks.get(), 3);
        assert_eq!(*order.borrow(), ["a", "b", "a", "b", "a", "b"]);
        assert_eq!(app.world().resource::<u32>(), Some(&42));
        assert_eq!(app.frame_count(), 3);
        assert_eq!(
            app.world().resource::<Time>().unwrap().elapsed(),
            Duration::from_millis(30)
        );
    }
}
