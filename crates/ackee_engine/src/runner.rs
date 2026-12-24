//! Windowed main loop on top of winit.
//!
//! The renderer is created asynchronously: the runner keeps the creation future and polls it
//! from the event loop until it's ready, then runs the startup systems. Native adapters are
//! usually ready on the first poll; in a browser, adapter and device requests finish on later
//! turns of the event loop, which the loop keeps spinning for.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use ackee_platform::{GamepadBackend, Input};
use ackee_render::{RenderError, Renderer};
use winit::application::ApplicationHandler;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use crate::app::{App, AppExit};
use crate::display::Displays;
use crate::error::EngineError;
use crate::frame_pacing::FramePacer;

type RendererFuture = Pin<Box<dyn Future<Output = Result<Renderer, RenderError>>>>;

/// Hands the project's `[render] pipeline` (carried by the window's config) to a renderer
/// (ADR 0069). `ACKEE_RENDER_PIPELINE` goes over it, which `set_project_pipeline` sees to.
pub(crate) fn apply_render_pipeline(
    renderer: &mut Renderer,
    window: &ackee_platform::WindowConfig,
) {
    let pipeline = window
        .render_pipeline
        .as_deref()
        .and_then(ackee_render::RenderPipeline::named);
    renderer.set_project_pipeline(pipeline);
}

/// Hands a window's `[window] dynamic_resolution` to its renderer: on with the budget and
/// bounds where it is set, off otherwise. The renderer acts on it only where it presents
/// and is not held ([`Renderer::hold_dynamic_resolution`]).
pub(crate) fn apply_dynamic_resolution(
    renderer: &mut Renderer,
    window: &ackee_platform::WindowConfig,
) {
    if let Some(config) = window.dynamic_resolution {
        renderer.set_dynamic_resolution_settings(ackee_render::DynamicResolution {
            budget_ms: config.budget_ms,
            min: config.min,
            max: config.max,
        });
    }
    renderer.set_dynamic_resolution(window.dynamic_resolution.is_some());
}

/// Whether a recording plays the game's input ([`crate::game::InputReplay`], or netplay's
/// [`crate::netplay::TickInputReplay`]).
fn replaying(world: &ackee_ecs::World) -> bool {
    world.resource::<crate::game::InputReplay>().is_some()
        || world
            .resource::<crate::netplay::TickInputReplay>()
            .is_some()
}

/// Whether one of the window's events goes into the game's input. A live game takes all of
/// them. A replay takes only the window's size and scale, which the recorded cursor is put into
/// pixels with: its keys, buttons and cursor are the recording's, which presses and releases
/// them as events, so a key the window let go of -- every key, when the window loses focus to
/// another -- would stay up until the recording next presses it, and the game would play
/// differently from the recording.
fn feeds_input(event: &WindowEvent, replaying: bool) -> bool {
    !replaying
        || matches!(
            event,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
        )
}

/// The refresh rate of the display `window` is on, in hertz; 0 where the platform does not say.
fn refresh_rate(window: &Window) -> f32 {
    window
        .current_monitor()
        .and_then(|monitor| monitor.refresh_rate_millihertz())
        .map_or(0.0, |millihertz| millihertz as f32 / 1000.0)
}

/// How a windowed run's window is put on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Showing {
    /// Shown and given the keyboard, as a game's window is.
    Shown,
    /// Shown without taking the keyboard from whatever has it (`ACKEE_WINDOW=background`): for
    /// a measurement on a desk someone is working at.
    Background,
    /// Never shown ([`App::hide_window`], or `ACKEE_WINDOW=hidden`): for a test that needs a
    /// window's swapchain and nobody looking at it.
    Hidden,
}

impl Showing {
    /// What `ACKEE_WINDOW` asks for, a test's own wish to hide going over it.
    fn of(app_hides: bool, variable: Option<&str>) -> Self {
        match (app_hides, variable) {
            (true, _) | (_, Some("hidden")) => Self::Hidden,
            (_, Some("background")) => Self::Background,
            _ => Self::Shown,
        }
    }
}

/// The renderer's mode for a window's `[window] frame_generation`.
pub(crate) fn frame_generation_mode(
    setting: ackee_platform::FrameGeneration,
) -> ackee_render::FrameGenerationMode {
    ackee_render::FrameGenerationMode::named(setting.name()).unwrap_or_default()
}

/// The renderer's mode for a window's `[window] low_latency`.
fn low_latency_mode(setting: ackee_platform::LowLatency) -> ackee_render::LowLatencyMode {
    match setting {
        ackee_platform::LowLatency::Off => ackee_render::LowLatencyMode::Off,
        ackee_platform::LowLatency::On => ackee_render::LowLatencyMode::On,
        ackee_platform::LowLatency::Boost => ackee_render::LowLatencyMode::Boost,
    }
}

/// Runs `job` on a thread of its own and resolves to what it returns; a panic in it carries on
/// here. Polled without a waker, as the runner polls the renderer being made.
#[cfg(not(target_arch = "wasm32"))]
async fn on_own_thread<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> T {
    let mut handle = Some(
        std::thread::Builder::new()
            .name("ackee-renderer-build".into())
            // The build is deep; a spawned thread's default stack is smaller than the main one's.
            .stack_size(16 << 20)
            .spawn(job)
            .expect("the renderer's build thread starts"),
    );
    std::future::poll_fn(move |_| {
        if !handle
            .as_ref()
            .is_some_and(std::thread::JoinHandle::is_finished)
        {
            return Poll::Pending;
        }
        match handle.take().map(std::thread::JoinHandle::join) {
            Some(Ok(value)) => Poll::Ready(value),
            Some(Err(panic)) => std::panic::resume_unwind(panic),
            None => Poll::Pending,
        }
    })
    .await
}

/// Captures the mouse for the window, or releases it (ABI 1.12). Locked is the better mode where
/// the platform has it; Windows only confines, which raw motion makes just as good.
fn grab_mouse(window: &Window, captured: bool) {
    use winit::window::CursorGrabMode;
    let grabbed = match captured {
        true => window
            .set_cursor_grab(CursorGrabMode::Locked)
            .or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined)),
        false => window.set_cursor_grab(CursorGrabMode::None),
    };
    if let Err(error) = grabbed {
        ackee_core::log::warn!(%error, "could not change the mouse capture");
    }
    window.set_cursor_visible(!captured);
}

struct Runner {
    app: App,
    /// Set once the renderer exists and startup has run.
    window: Option<Arc<Window>>,
    /// The window and renderer being created.
    pending: Option<(Arc<Window>, RendererFuture)>,
    error: Option<EngineError>,
    shown_status: String,
    /// The machine's gamepads, read at the start of every frame.
    pads: GamepadBackend,
    /// The window's mode and the monitors (ABI 1.20).
    displays: Displays,
    /// Whether the window is kept off the screen ([`Showing::Hidden`]).
    hidden: bool,
    /// The size the window last said it was while its renderer was being made, for the
    /// renderer once it is: the pipelines build on a thread of their own, and a phone that
    /// turns meanwhile (or a window that is resized) says so before there is a renderer.
    resized_meanwhile: Option<winit::dpi::PhysicalSize<u32>>,
    /// Whether the app is off the screen on a phone or tablet, where it draws nothing.
    in_background: bool,
    /// The device's heat and Low Power Mode, stepping the game down (Phase 100A12).
    #[cfg(not(target_arch = "wasm32"))]
    heat: crate::heat::HeatControl,
    /// The device's heat, battery and memory, for a trace and the log (Phase 100A22).
    #[cfg(not(target_arch = "wasm32"))]
    device_counters: crate::device_counters::DeviceCounters,
    /// The UI's text and captions for a screen reader (Phase 59e).
    #[cfg(not(target_arch = "wasm32"))]
    screen_reader: Option<crate::screen_reader::ScreenReader>,
    /// The phone's or tablet's motion, haptics, orientation and lifecycle (Phases 100A16 and
    /// 100A17), once the window is up.
    #[cfg(target_os = "ios")]
    ios_device: Option<ackee_platform::ios_device::IosDevice>,
    /// The on-screen keyboard's text, an IME's composition included, from the Xcode project's
    /// text view (Phase 100A17).
    #[cfg(target_os = "ios")]
    ios_text: ackee_platform::ios_text::IosText,
}

/// Runs `work` (a run without a window: a screenshot, a simulation, a capture) on a thread of
/// its own while UIKit runs on this one with a plain window, and ends the process when `work`
/// does: 0 if it ended well, 1 if not (Phase 100A2).
///
/// iOS lets only the app in front use the GPU, and an app is in front only once
/// `UIApplicationMain` has run and put a window on its scene; without one, Metal refuses the
/// first frame's command buffer. `work` starts once the app is launched, and the window shows
/// nothing but black.
#[cfg(target_os = "ios")]
pub fn run_beside_a_window(work: Box<dyn FnOnce() -> bool + Send>) -> ! {
    struct Shell {
        window: Option<Window>,
        work: Option<Box<dyn FnOnce() -> bool + Send>>,
    }
    impl ApplicationHandler for Shell {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            if self.window.is_none() {
                match event_loop.create_window(Window::default_attributes()) {
                    Ok(window) => self.window = Some(window),
                    Err(error) => {
                        ackee_core::log::error!(%error, "no window to keep the app in front")
                    }
                }
            }
            if let Some(work) = self.work.take() {
                // The engine runs on a desktop's main thread, whose stack is 8 MB.
                let spawned = std::thread::Builder::new()
                    .name("main".into())
                    .stack_size(16 << 20)
                    .spawn(move || std::process::exit(if work() { 0 } else { 1 }));
                if let Err(error) = spawned {
                    ackee_core::log::error!(%error, "cannot start the run");
                    std::process::exit(1);
                }
            }
        }

        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
    }
    let event_loop = match EventLoop::new() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            eprintln!("error: no event loop for the app: {error}");
            std::process::exit(1);
        }
    };
    let _ = event_loop.run_app(&mut Shell {
        window: None,
        work: Some(work),
    });
    std::process::exit(0)
}

pub(crate) fn run_windowed(app: App) -> Result<(), EngineError> {
    let event_loop = EventLoop::new().map_err(EngineError::EventLoop)?;
    let mut runner = Runner {
        app,
        window: None,
        pending: None,
        error: None,
        shown_status: String::new(),
        pads: GamepadBackend::new(),
        displays: Displays::default(),
        hidden: false,
        resized_meanwhile: None,
        in_background: false,
        #[cfg(not(target_arch = "wasm32"))]
        heat: crate::heat::HeatControl::default(),
        #[cfg(not(target_arch = "wasm32"))]
        device_counters: crate::device_counters::DeviceCounters::default(),
        #[cfg(not(target_arch = "wasm32"))]
        screen_reader: None,
        #[cfg(target_os = "ios")]
        ios_device: None,
        #[cfg(target_os = "ios")]
        ios_text: ackee_platform::ios_text::IosText::default(),
    };
    event_loop
        .run_app(&mut runner)
        .map_err(EngineError::EventLoop)?;
    runner.shut_down();
    runner.error.map_or(Ok(()), Err)
}

impl Runner {
    /// Runs the shutdown systems once the event loop is done.
    fn shut_down(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.device_counters.report();
        // The render thread stops before the shutdown systems run: they read what only the
        // frame half knows (the presents, dynamic resolution's timings), which stopping it
        // gives back, with the last frame drawn and presented.
        if let Some(renderer) = self.app.world.resource_mut::<Renderer>()
            && let Err(error) = renderer.set_pipelined(false)
        {
            ackee_core::log::error!(%error, "the last frame failed");
            self.error.get_or_insert(error.into());
        }
        self.app.run_shutdown();
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, error: EngineError) {
        ackee_core::log::error!(%error, "stopping");
        self.error = Some(error);
        event_loop.exit();
        #[cfg(target_os = "ios")]
        self.end_ios_process(false);
    }

    /// A phone's or tablet's app leaving the screen or coming back to it (Phase 100A7). iOS
    /// may end an app in the background without another word, so leaving writes what would be
    /// lost: the game, in the save slot [`BACKGROUND_SLOT`](crate::game::BACKGROUND_SLOT),
    /// the player's settings and any save still being written. The last frame is finished, and
    /// none runs until the app is back.
    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn set_background(&mut self, hidden: bool) {
        if self.in_background == hidden {
            return;
        }
        self.in_background = hidden;
        ackee_core::log::info!(hidden, "the app is in the background");
        if let Some(device) = self
            .app
            .world
            .resource_mut::<ackee_platform::device::Device>()
        {
            device.lifecycle = if hidden {
                ackee_platform::device::AppLifecycle::Background
            } else {
                ackee_platform::device::AppLifecycle::Inactive
            };
        }
        if hidden {
            if let Some(renderer) = self.app.world.resource_mut::<Renderer>() {
                if let Err(error) = renderer.finish_drawing() {
                    ackee_core::log::error!(%error, "the last frame before the background");
                }
            }
            crate::game::save_for_background(&mut self.app.world);
        } else if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    /// Reads the device's sensors, orientation and lifecycle into [`Device`], and asks the
    /// screen for the orientation lock the game last set (Phases 100A16 and 100A17).
    ///
    /// [`Device`]: ackee_platform::device::Device
    #[cfg(target_os = "ios")]
    fn poll_ios_device(&mut self, window: &Window) {
        let (Some(ios), Some(device)) = (
            self.ios_device.as_mut(),
            self.app
                .world
                .resource_mut::<ackee_platform::device::Device>(),
        ) else {
            return;
        };
        ios.poll(device, window);
        ios.request_orientation(device.orientation_lock, window);
        // What the player answered to a permission prompt (Phase 100A19).
        if let Some(permissions) = self
            .app
            .world
            .resource_mut::<ackee_platform::permissions::Permissions>()
        {
            for (permission, state) in ackee_platform::ios_permissions::answers() {
                ackee_core::log::info!(permission = permission.name(), ?state, "permission");
                permissions.answer(permission, state);
            }
        }
    }

    /// Ends the process where the event loop cannot stop. iOS ignores a loop's exit (an app
    /// there never quits itself), so a run that failed, or one given a frame limit (which only
    /// development tools ask for: `ackee run --device --frames N`), shuts the app down and ends
    /// the process itself, or it would keep running with nothing to do.
    #[cfg(target_os = "ios")]
    fn end_ios_process(&mut self, success: bool) -> ! {
        self.shut_down();
        let success = success && self.error.is_none();
        ackee_core::log::info!(success, "the run is over; the process ends");
        std::process::exit(if success { 0 } else { 1 });
    }

    /// Tells the renderer the refresh rate of the display the window is on now.
    fn note_refresh_rate(&mut self) {
        if let Some(window) = &self.window {
            let hz = refresh_rate(window);
            if let Some(renderer) = self.app.world.resource_mut::<Renderer>() {
                renderer.set_display_refresh_rate(hz);
            }
        }
    }

    /// Captures the mouse again where gameplay has it captured: a window that changed size,
    /// place or mode keeps the old rectangle confined otherwise.
    fn recapture(&self, window: &Window) {
        if self.displays.captured {
            grab_mouse(window, true);
        }
    }

    /// Polls the renderer being created; once it's ready, starts the app.
    fn poll_renderer(&mut self, event_loop: &ActiveEventLoop) {
        let Some((window, future)) = &mut self.pending else {
            return;
        };
        let mut context = Context::from_waker(Waker::noop());
        let result = match future.as_mut().poll(&mut context) {
            Poll::Pending => {
                // Nothing wakes the loop when the GPU answers, so keep it spinning. Natively
                // the wait is the pipeline build on its own thread, so the loop looks again
                // every few milliseconds rather than spinning a core the build could use.
                #[cfg(target_arch = "wasm32")]
                event_loop.set_control_flow(ControlFlow::Poll);
                #[cfg(not(target_arch = "wasm32"))]
                event_loop.set_control_flow(ControlFlow::WaitUntil(
                    std::time::Instant::now() + std::time::Duration::from_millis(4),
                ));
                return;
            }
            Poll::Ready(result) => result,
        };
        let window = Arc::clone(window);
        self.pending = None;
        event_loop.set_control_flow(ControlFlow::Wait);
        let mut renderer = match result {
            Ok(renderer) => renderer,
            Err(e) => return self.fail(event_loop, e.into()),
        };
        // The window may have been resized while the renderer was being created. The size a
        // resize gave is the surface's; `inner_size` is not, on iOS, where it is the safe area.
        let size = self
            .resized_meanwhile
            .take()
            .unwrap_or_else(|| window.inner_size());
        renderer.resize(size.width, size.height);
        // Frame generation takes effect here, in the window, and nowhere else (Phase 22).
        renderer.set_frame_generation(frame_generation_mode(self.app.window.frame_generation));
        // So does dynamic resolution, except in a run that must reproduce itself: a fixed time
        // step (a replay) keeps the fixed scale, so its screenshots and reports never depend
        // on how fast this GPU was.
        apply_dynamic_resolution(&mut renderer, &self.app.window);
        renderer.hold_dynamic_resolution(self.app.fixed_delta.is_some());
        // The frame rate limit is the window's to keep, from the first frame (ADR 0058); V-Sync
        // was given to the surface when it was made.
        renderer.set_frame_rate_limit(self.app.window.frame_rate_limit);
        renderer.set_display_refresh_rate(refresh_rate(&window));
        // The driver's low latency mode starts where `[window] low_latency` says (ADR 0126),
        // and is left alone altogether in a run that must reproduce itself, as dynamic
        // resolution is: a replay's frames are paced by nothing but the replay.
        let low_latency = renderer.low_latency();
        low_latency.set_mode(low_latency_mode(self.app.window.low_latency));
        low_latency.hold(self.app.fixed_delta.is_some());
        apply_render_pipeline(&mut renderer, &self.app.window);
        // The render thread (Phase 23): each frame is drawn while the next is simulated.
        if let Err(e) = renderer.set_pipelined(self.app.window.pipelined_rendering) {
            return self.fail(event_loop, e.into());
        }
        let mut pacer = FramePacer::default();
        // A window on a screen keeps its frame rate limit on the display's refreshes (Phase
        // 100A12); one that is not on any is paced by nothing, as before.
        if !self.hidden
            && let Some(link) = ackee_platform::display_link::DisplayLink::start(&window)
        {
            pacer.set_display_link(link);
        }
        self.app.pacer = Some(pacer);
        ackee_render::insert_renderer(&mut self.app.world, renderer);
        publish_safe_area(&window, &mut self.app.world);
        #[cfg(target_os = "ios")]
        {
            self.ios_device = Some(ackee_platform::ios_device::IosDevice::start());
            self.poll_ios_device(&window);
            // The system's permission prompts, with Info.plist's reasons (Phase 100A19).
            self.app
                .world
                .insert_resource(ackee_platform::ios_permissions::IosPermissions::resource());
        }
        // The preset a phone or tablet starts on (Phase 100A9), before a scene loads.
        #[cfg(not(target_arch = "wasm32"))]
        if self.app.fixed_delta.is_none() && !replaying(&self.app.world) {
            crate::mobile_profile::start(&mut self.app.world);
            if let Some(profile) = self
                .app
                .world
                .resource::<crate::mobile_profile::MobileProfile>()
            {
                self.heat = crate::heat::HeatControl::for_preset(profile.0);
            }
        }
        self.app.run_startup();
        window.request_redraw();
        self.window = Some(window);
    }

    /// One frame of the game in its window: what a redraw of the window runs, and what a
    /// window that is not on the screen, which is sent no redraws, has run for it
    /// ([`Showing::Hidden`]).
    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        // No frame runs until the renderer is made and startup has run. The pipelines build
        // on a thread of their own meanwhile, and the system may ask the window to redraw
        // before they are done (iOS does); the splash is on the window until then.
        if self.window.is_none() {
            return;
        }
        // iOS ends an app that draws while it is in the background (Phase 100A7).
        if self.in_background {
            return;
        }
        // iOS settles a window's safe area only once it is on its scene and laid out, and
        // again after a turn, with no event of its own, so it is read each frame there.
        #[cfg(target_os = "ios")]
        if let Some(window) = self.window.clone() {
            publish_safe_area(&window, &mut self.app.world);
            self.poll_ios_device(&window);
            if let Some(input) = self.app.world.resource_mut::<Input>() {
                self.ios_text.drain(input);
            }
        }
        let replaying = replaying(&self.app.world);
        #[cfg(not(target_arch = "wasm32"))]
        self.device_counters.tick();
        // A warm device or Low Power Mode steps the drawing down, except in a run that must
        // reproduce itself, which draws as it would anywhere.
        #[cfg(not(target_arch = "wasm32"))]
        if !replaying
            && self.app.fixed_delta.is_none()
            && let Some(renderer) = self.app.world.resource_mut::<Renderer>()
        {
            self.heat.tick(renderer);
        }
        // Pads are read at the start of the frame, as the window's own events arrive
        // before it. A replay plays its own recorded pads; the ones on the desk are
        // not read into it.
        // While Steam Input has the controllers, gilrs would see them again (Phase 60b).
        let platform_pads = self
            .app
            .world
            .resource::<crate::local_players::PlatformControllers>()
            .is_some_and(crate::local_players::PlatformControllers::active);
        // The frame begins here for the low latency mode (ADR 0126): straight after
        // the wait that ended the last redraw, and before the pads are read. The
        // window's own events arrived just before this.
        let low_latency = self
            .app
            .world
            .resource::<Renderer>()
            .map(|renderer| Arc::clone(renderer.low_latency()));
        let latency_frame = low_latency
            .as_ref()
            .map_or(0, |low_latency| low_latency.begin_frame());
        if let Some(input) = self.app.world.resource_mut::<Input>() {
            self.pads.poll(input, !replaying && !platform_pads);
        }
        if let Some(low_latency) = &low_latency {
            use ackee_render::LatencyMarker;
            low_latency.mark(LatencyMarker::InputSample, latency_frame);
            // A click is what a latency analyzer watches for: the driver's overlay
            // flashes its indicator in the frame the click is read.
            let clicked = self
                .app
                .world
                .resource::<Input>()
                .is_some_and(|input| input.mouse_pressed(ackee_platform::MouseButton::Left));
            if clicked {
                low_latency.mark(LatencyMarker::TriggerFlash, latency_frame);
            }
        }
        // Nothing is generated while the game is paused or loading: there is no motion to
        // generate it from, and NVIDIA asks for none (ADR 0149). A game says the same of its own
        // full-screen menus (`frame_generation_paused` by name).
        let idle = crate::scene_change::loading(&self.app.world).is_some()
            || self
                .app
                .world
                .resource::<ackee_core::Time>()
                .is_some_and(|time| time.paused());
        if let Some(renderer) = self.app.world.resource_mut::<Renderer>() {
            renderer.set_frame_generation_idle(idle);
        }
        if let Err(e) = self.app.frame() {
            return self.fail(event_loop, e);
        }
        // What `ackee run --device` waits for (Phase 100A8): the game is up and drawing.
        if self.app.frame_count() == 1 {
            ackee_core::log::info!("the first frame is drawn");
        }
        // What the frame shows as text, for a screen reader if one is listening.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(reader) = &mut self.screen_reader {
            reader.frame(&mut self.app.world, &self.app.window.title);
        }
        // The haptics gameplay asked of the device this frame.
        #[cfg(target_os = "ios")]
        if let (Some(ios), Some(device)) = (
            self.ios_device.as_mut(),
            self.app
                .world
                .resource_mut::<ackee_platform::device::Device>(),
        ) {
            ios.play(device.take_haptics());
        }
        // The rumble gameplay asked for this frame.
        if let Some(input) = self.app.world.resource_mut::<Input>() {
            self.pads.play_rumble(input);
        }
        if let (Some(window), Some(status)) = (
            &self.window,
            self.app.world.resource::<crate::game::StatusText>(),
        ) && status.0 != self.shown_status
        {
            self.shown_status.clone_from(&status.0);
            let title = if status.0.is_empty() {
                self.app.window.title.clone()
            } else {
                format!("{} - {}", self.app.window.title, status.0)
            };
            window.set_title(&title);
        }
        // A size gameplay asked for this frame (ABI 1.11). The window answers with its
        // own resize event, which is what actually reconfigures the surface, so a
        // request that the platform trims or refuses still leaves everything agreeing.
        if let Some((width, height)) = self
            .app
            .world
            .resource_mut::<ackee_scene::PendingResolution>()
            .and_then(|pending| pending.0.take())
            && let Some(window) = &self.window
        {
            let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(width, height));
        }
        // A window mode gameplay asked for this frame (ABI 1.20). Like a size, the
        // surface follows the window's own resize event.
        if let Some(request) = Displays::take_request(&mut self.app.world)
            && let Some(window) = self.window.clone()
        {
            self.displays
                .apply(event_loop, &window, &self.app.window, request);
            self.recapture(&window);
            self.displays.publish(&window, &mut self.app.world);
        }
        // Capture or release the mouse (ABI 1.12). Locked is the better mode where the
        // platform has it; Windows only confines, which raw motion makes just as good.
        if let Some(captured) = self
            .app
            .world
            .resource_mut::<ackee_scene::PendingMouseCapture>()
            .and_then(|pending| pending.0.take())
            && let Some(window) = &self.window
        {
            self.displays.captured = captured;
            grab_mouse(window, captured);
        }
        // The IME on while a text field has it, off otherwise (ABI 1.22).
        if let Some(on) = self
            .app
            .world
            .resource_mut::<ackee_platform::TextCapture>()
            .and_then(ackee_platform::TextCapture::take_change)
            && let Some(window) = &self.window
        {
            // On iOS the Xcode project's text view takes the keyboard where there is one,
            // since it hands over an IME's composition as well (Phase 100A17).
            if !ackee_platform::ios_text::set_capture(on) {
                window.set_ime_allowed(on);
            }
        }
        // The IME's candidate window beside the focused field's caret (Phase 70d), in
        // the window's pixels at the player's UI scale.
        if let Some(area) = self
            .app
            .world
            .resource_mut::<ackee_platform::TextCapture>()
            .and_then(ackee_platform::TextCapture::take_area_change)
            && let Some(window) = &self.window
        {
            let scale = self
                .app
                .world
                .resource::<ackee_scene::ui::UiCanvas>()
                .map_or(1.0, ackee_scene::ui::UiCanvas::scale);
            let height = window.inner_size().height as f32;
            let [x, y, w, h] = ackee_platform::text_input::ui_to_window(area, height, scale);
            window.set_ime_cursor_area(
                winit::dpi::PhysicalPosition::new(x, y),
                winit::dpi::PhysicalSize::new(w, h),
            );
        }
        let limit_reached = self
            .app
            .frame_limit
            .is_some_and(|limit| self.app.frame_count() >= limit);
        if limit_reached
            || self.app.world.resource::<AppExit>().is_some()
            || self
                .app
                .world
                .resource::<ackee_scene::QuitRequested>()
                .is_some()
        {
            event_loop.exit();
            #[cfg(target_os = "ios")]
            if limit_reached {
                self.end_ios_process(true);
            }
            return;
        }
        // The frame rate limit, last of all: after the present and before the next
        // frame reads its input (`frame_pacing.rs`).
        self.app.limit_frame_rate();
    }
}

impl ApplicationHandler for Runner {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() || self.pending.is_some() {
            return;
        }
        let config = &self.app.window;
        // Cmd+Q closes the window, so the game hears it as the close button.
        ackee_platform::app_menu::install(&config.title);
        let showing = Showing::of(
            self.app.hidden_window,
            std::env::var("ACKEE_WINDOW").ok().as_deref(),
        );
        let attributes = Window::default_attributes()
            .with_title(config.title.clone())
            .with_resizable(config.resizable)
            // A window shown in the background leaves the keyboard where it is.
            .with_active(showing == Showing::Shown)
            // Shown once the screen reader's adapter is on it, as AccessKit asks.
            .with_visible(false);
        // On a phone or tablet the window is the screen (Phase 100A7): `[window]`'s size is
        // a desktop window's, and winit would make the view that size.
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        let attributes = attributes.with_inner_size(LogicalSize::new(config.width, config.height));
        // The status bar and the home indicator stay out of a game's way; the indicator comes
        // back when the player touches the bottom edge.
        #[cfg(target_os = "ios")]
        let attributes = {
            use winit::platform::ios::WindowAttributesExtIOS;
            attributes
                .with_prefers_status_bar_hidden(true)
                .with_prefers_home_indicator_hidden(true)
        };
        // The mode and monitor `[window]` asks for (ABI 1.20).
        let attributes = self.displays.attributes(event_loop, config, attributes);
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(e) => return self.fail(event_loop, EngineError::Window(e)),
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.screen_reader = Some(crate::screen_reader::ScreenReader::new(event_loop, &window));
        }
        // The taskbar's and the title bar's icon, before the window is first shown.
        ackee_platform::window_icon::apply(&window, config.icon.as_ref());
        self.hidden = showing == Showing::Hidden;
        if !self.hidden {
            window.set_visible(true);
        }
        self.displays.opened(&window);
        self.displays.publish(&window, &mut self.app.world);

        // A touchpad scrolls in pixels, which the input turns into lines at this scale.
        if let Some(input) = self.app.world.resource_mut::<Input>() {
            input.set_scale_factor(window.scale_factor() as f32);
        }
        // What the player's keyboard prints on its keys, for prompts (ABI 1.22); the IME stays
        // off until a text field asks for it.
        #[cfg(windows)]
        if let Some(layout) = self
            .app
            .world
            .resource_mut::<ackee_platform::KeyboardLayout>()
        {
            for (key, label) in crate::key_labels_windows::layout_labels() {
                layout.set(key, label);
            }
        }
        window.set_ime_allowed(false);
        // Gameplay's copies and pastes reach the system's clipboard (ABI 1.51); without a
        // window they stay in the engine's own.
        self.app
            .world
            .insert_resource(ackee_platform::Clipboard::system());
        let size = window.inner_size();
        let vsync = self.app.window.vsync;
        let hdr = self.app.window.hdr;
        // The web has one thread, which the whole build runs on.
        #[cfg(target_arch = "wasm32")]
        let future: RendererFuture = Box::pin(Renderer::with_surface_hdr(
            window.clone(),
            size.width,
            size.height,
            vsync,
            hdr,
        ));
        // Elsewhere the pipelines build on a thread of their own, with the splash on the
        // window, while this one goes back to the window's events: iOS ends an app whose main
        // thread stops answering (ten seconds where the game opened behind the lock screen),
        // and a desktop calls a window that stops answering hung (Phase 100A8).
        #[cfg(not(target_arch = "wasm32"))]
        let future: RendererFuture = {
            let target = window.clone();
            Box::pin(async move {
                let start =
                    Renderer::start_with_surface_hdr(target, size.width, size.height, vsync, hdr)
                        .await?;
                Ok(on_own_thread(move || start.finish()).await)
            })
        };
        self.pending = Some((window, future));
        self.poll_renderer(event_loop);
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _id: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) {
        // Raw motion keeps arriving while a captured cursor is pinned to the window's edge,
        // which is what a first-person camera turns with (ABI 1.12). A replay has its own.
        if let winit::event::DeviceEvent::MouseMotion { delta } = event
            && !replaying(&self.app.world)
            && let Some(input) = self.app.world.resource_mut::<Input>()
        {
            input.add_mouse_motion(ackee_core::math::Vec2::new(delta.0 as f32, delta.1 as f32));
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        #[cfg(not(target_arch = "wasm32"))]
        if let (Some(reader), Some(window)) = (
            &mut self.screen_reader,
            self.window
                .as_ref()
                .or(self.pending.as_ref().map(|(w, _)| w)),
        ) {
            reader.window_event(window, &event);
        }
        let replaying = replaying(&self.app.world);
        // Alt+Enter between a window and fullscreen (ABI 1.20): the Enter is the window's, and
        // the game does not see it.
        if let WindowEvent::KeyboardInput { event: key, .. } = &event
            && let Some(window) = self.window.clone()
            && self
                .displays
                .key(event_loop, &window, &self.app.window, key)
        {
            self.displays.publish(&window, &mut self.app.world);
            return;
        }
        if feeds_input(&event, replaying)
            && let Some(input) = self.app.world.resource_mut::<Input>()
        {
            input.handle_window_event(&event);
        }
        // A key pressed says what the layout prints on it, whether or not a replay is playing.
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        if let WindowEvent::KeyboardInput { event: key, .. } = &event
            && key.state == winit::event::ElementState::Pressed
            && let winit::keyboard::PhysicalKey::Code(code) = key.physical_key
            && let Some(layout) = self
                .app
                .world
                .resource_mut::<ackee_platform::KeyboardLayout>()
        {
            use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
            layout.learn(code, &key.key_without_modifiers());
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Focused(focused) => {
                self.pads.set_focused(focused);
                // Exclusive fullscreen is let go in the background and taken back with the
                // focus; the monitors are read again, in case one was plugged in meanwhile.
                if let Some(window) = self.window.clone() {
                    self.displays
                        .focused(event_loop, &window, &self.app.window, focused);
                    if focused {
                        self.recapture(&window);
                    }
                    self.displays.publish(&window, &mut self.app.world);
                }
            }
            WindowEvent::Resized(size) => {
                match self.app.world.resource_mut::<Renderer>() {
                    Some(renderer) => renderer.resize(size.width, size.height),
                    None => self.resized_meanwhile = Some(size),
                }
                if let Some(window) = &self.window {
                    publish_safe_area(window, &mut self.app.world);
                }
                self.note_refresh_rate();
                // A captured mouse is confined to the window's old rectangle until it is
                // captured again.
                if let Some(window) = self.window.clone() {
                    self.recapture(&window);
                    self.displays.publish(&window, &mut self.app.world);
                }
            }
            // A window dragged or snapped to another display takes that display's refresh.
            WindowEvent::Moved(_) => {
                self.note_refresh_rate();
                if let Some(window) = self.window.clone() {
                    self.recapture(&window);
                    self.displays.publish(&window, &mut self.app.world);
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                self.note_refresh_rate();
                if let Some(window) = self.window.clone() {
                    self.displays.read_monitors(event_loop);
                    self.displays.publish(&window, &mut self.app.world);
                }
            }
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            #[cfg(any(target_os = "ios", target_os = "android"))]
            WindowEvent::Occluded(hidden) => self.set_background(hidden),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.poll_renderer(event_loop);
        match (&self.window, self.hidden) {
            (Some(window), false) => window.request_redraw(),
            // A window that is not on the screen is sent no redraws, so its frames are run
            // from here, one a turn of the loop, until the loop is told to stop: a loop that
            // is stopping still takes this turn, and a redraw would not have come in it.
            (Some(_), true) if !event_loop.exiting() => {
                event_loop.set_control_flow(ControlFlow::Poll);
                self.redraw(event_loop);
            }
            (Some(_), true) => {}
            (None, _) => {}
        }
    }
}

/// The device's safe area, as insets in pixels, for the UI anchored to it and the on-screen
/// controls (Phase 100A15/16), published when the window is made, when it is resized and on
/// iOS each frame. On iOS winit gives the window's safe area as its inner rectangle and the
/// screen as its outer one; a desktop window's is all of it.
fn publish_safe_area(window: &Window, world: &mut ackee_ecs::World) {
    #[cfg(target_os = "ios")]
    let insets = match (window.inner_position(), window.outer_position()) {
        (Ok(inner), Ok(outer)) => {
            let (inner_size, outer_size) = (window.inner_size(), window.outer_size());
            let left = (inner.x - outer.x).max(0) as f32;
            let top = (inner.y - outer.y).max(0) as f32;
            [
                left,
                top,
                (outer_size.width as f32 - inner_size.width as f32 - left).max(0.0),
                (outer_size.height as f32 - inner_size.height as f32 - top).max(0.0),
            ]
        }
        _ => [0.0; 4],
    };
    #[cfg(not(target_os = "ios"))]
    let insets = {
        let _ = window;
        [0.0; 4]
    };
    if world.resource::<ackee_platform::device::Device>().is_none() {
        world.insert_resource(ackee_platform::device::Device::default());
    }
    if let Some(device) = world.resource_mut::<ackee_platform::device::Device>()
        && device.safe_area != insets
    {
        ackee_core::log::info!(
            left = insets[0],
            top = insets[1],
            right = insets[2],
            bottom = insets[3],
            "the screen's safe area, in pixels"
        );
        device.safe_area = insets;
    }
}

#[cfg(test)]
mod tests {
    /// Polls `future` as the runner does, with no waker, until it is ready.
    #[cfg(not(target_arch = "wasm32"))]
    fn poll_until_ready<T>(future: impl std::future::Future<Output = T>) -> T {
        let mut future = std::pin::pin!(future);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if let std::task::Poll::Ready(value) = future.as_mut().poll(&mut context) {
                return value;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the job never finished"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_job_on_its_own_thread_leaves_this_one_free_and_returns_its_value() {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let mut job = std::pin::pin!(super::on_own_thread(move || {
            wait.recv().unwrap();
            std::thread::current().name().map(str::to_owned)
        }));
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        // The job is waiting, and the poll comes straight back rather than waiting with it.
        assert!(job.as_mut().poll(&mut context).is_pending());
        release.send(()).unwrap();
        assert_eq!(
            poll_until_ready(job).as_deref(),
            Some("ackee-renderer-build")
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_panic_on_the_job_s_thread_carries_on_here() {
        let caught = std::panic::catch_unwind(|| {
            poll_until_ready(super::on_own_thread(|| -> u32 {
                panic!("the build failed")
            }))
        });
        let panic = caught.unwrap_err();
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"the build failed"));
    }
    use super::*;

    /// A window is shown and focused unless a test hides it or `ACKEE_WINDOW` says otherwise.
    #[test]
    fn a_window_is_shown_unless_asked_otherwise() {
        assert_eq!(Showing::of(false, None), Showing::Shown);
        assert_eq!(Showing::of(false, Some("")), Showing::Shown);
        assert_eq!(Showing::of(false, Some("shown")), Showing::Shown);
        assert_eq!(Showing::of(false, Some("background")), Showing::Background);
        assert_eq!(Showing::of(false, Some("hidden")), Showing::Hidden);
        assert_eq!(Showing::of(true, None), Showing::Hidden);
        assert_eq!(Showing::of(true, Some("background")), Showing::Hidden);
    }

    /// A replay's keys are the recording's: the window losing focus to another window (a test
    /// running beside it) must not let go of the keys the recording holds down, and nothing the
    /// window hears of its keyboard, mouse or cursor goes into it. Its size and scale do, for
    /// the recorded cursor.
    #[test]
    fn a_replay_takes_only_the_windows_size_from_it() {
        let resized = WindowEvent::Resized(winit::dpi::PhysicalSize::new(640, 360));
        for event in [WindowEvent::Focused(false), WindowEvent::Focused(true)] {
            assert!(!feeds_input(&event, true), "{event:?} went into a replay");
            assert!(
                feeds_input(&event, false),
                "{event:?} left out of a live game"
            );
        }
        assert!(feeds_input(&resized, true) && feeds_input(&resized, false));

        let mut world = ackee_ecs::World::new();
        assert!(!replaying(&world));
        world.insert_resource(crate::game::InputReplay(Default::default()));
        assert!(replaying(&world));

        // What the filter keeps from happening: a focus loss lets go of a key held down.
        let mut input = Input::default();
        input.set_key(winit::keyboard::KeyCode::KeyW, true);
        if feeds_input(&WindowEvent::Focused(false), replaying(&world)) {
            input.handle_window_event(&WindowEvent::Focused(false));
        }
        assert!(input.key_down(winit::keyboard::KeyCode::KeyW));
    }
}
