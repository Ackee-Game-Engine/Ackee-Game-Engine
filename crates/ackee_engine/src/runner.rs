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
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use crate::app::{App, AppExit};
use crate::error::EngineError;

type RendererFuture = Pin<Box<dyn Future<Output = Result<Renderer, RenderError>>>>;

/// Presents the real frame a generating frame leaves waiting (Phase 22, frame generation),
/// paced after the generated frame the renderer presented before it.
///
/// Each rendered frame presents twice: the generated frame, halfway between the last real
/// frame and this one, and then this one. The real frame is therefore shown one generated frame
/// late, which is the latency frame generation costs by design.
///
/// **With vsync** (FIFO) the swapchain paces the two: each present takes a refresh of its own,
/// so the real frame is handed over at once and the display spaces them.
///
/// **Without vsync** a present is shown as soon as it is made, so the real frame is held until
/// half of the smoothed production time has passed since the generated frame went out. The
/// production time is the time from one real present to the next generated one -- what a
/// frame costs to simulate and draw -- smoothed exponentially (1/8 of each new frame). It
/// leaves out the wait itself: smoothing the whole real-to-real interval, wait included, would
/// feed the wait back into itself and settle at a wait as long as the frame, halving the frame
/// rate. The wait is capped at 25 ms, and a gap over 250 ms (a load, a window being dragged) is
/// not taken as a frame's cost. The main thread sleeps to within a millisecond of the deadline
/// and spins the rest.
///
/// This is simple and bounded, not ideal: the wait is spent on the main thread, so a frame
/// that takes `p` to produce is shown for `p / 2` generated and `p` real, and the real frame
/// rate drops to `1 / (1.5 p)` while `2 / (1.5 p)` frames reach the screen. Pacing evenly at the
/// full rate needs the wait to overlap the next frame's work, which is the render thread's to
/// give (Phase 23); with vsync the display does it already.
#[derive(Debug)]
pub(crate) struct FramePacer {
    vsync: bool,
    /// The smoothed production time, in seconds, once one has been measured.
    production: Option<f64>,
}

impl FramePacer {
    /// How much of each new production time the smoothed one takes.
    const SMOOTHING: f64 = 0.125;
    /// The longest the real frame is held.
    const MAX_WAIT: std::time::Duration = std::time::Duration::from_millis(25);
    /// A gap longer than this is not a frame's cost.
    const MAX_PRODUCTION: std::time::Duration = std::time::Duration::from_millis(250);

    pub(crate) fn new(vsync: bool) -> Self {
        Self {
            vsync,
            production: None,
        }
    }

    /// Presents the renderer's waiting real frame, if it has one, after the pacing above.
    pub(crate) fn present_real_frame(
        &mut self,
        renderer: &mut Renderer,
    ) -> Result<(), RenderError> {
        if !renderer.has_pending_present() {
            return Ok(());
        }
        ackee_core::profile_scope!("frame generation present");
        if !self.vsync {
            let mut recent = renderer.present_history().rev();
            if let Some(generated) = recent.next().filter(|present| present.generated) {
                if let Some(production) = recent
                    .find(|present| !present.generated)
                    .and_then(|real| generated.at.checked_sub(real.at))
                    .filter(|production| *production <= Self::MAX_PRODUCTION)
                {
                    let seconds = production.as_secs_f64();
                    self.production = Some(match self.production {
                        Some(smoothed) => smoothed + (seconds - smoothed) * Self::SMOOTHING,
                        None => seconds,
                    });
                }
                if let Some(smoothed) = self.production {
                    let wait =
                        std::time::Duration::from_secs_f64(smoothed * 0.5).min(Self::MAX_WAIT);
                    wait_until(generated.at + wait);
                }
            }
        }
        renderer.present_pending()?;
        Ok(())
    }
}

/// Waits until `deadline` on the profiler's clock: a sleep to within a millisecond of it, which
/// the system's timer may overshoot by about that, and a spin for the rest.
fn wait_until(deadline: std::time::Duration) {
    const SPIN: std::time::Duration = std::time::Duration::from_millis(1);
    loop {
        let Some(left) = deadline.checked_sub(ackee_core::profile::now()) else {
            return;
        };
        if left > SPIN {
            std::thread::sleep(left - SPIN);
        } else {
            std::hint::spin_loop();
        }
    }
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
    };
    event_loop
        .run_app(&mut runner)
        .map_err(EngineError::EventLoop)?;
    runner.app.run_shutdown();
    runner.error.map_or(Ok(()), Err)
}

impl Runner {
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: EngineError) {
        ackee_core::log::error!(%error, "stopping");
        self.error = Some(error);
        event_loop.exit();
    }

    /// Polls the renderer being created; once it's ready, starts the app.
    fn poll_renderer(&mut self, event_loop: &ActiveEventLoop) {
        let Some((window, future)) = &mut self.pending else {
            return;
        };
        let mut context = Context::from_waker(Waker::noop());
        let result = match future.as_mut().poll(&mut context) {
            Poll::Pending => {
                // Nothing wakes the loop when the GPU answers, so keep it spinning.
                event_loop.set_control_flow(ControlFlow::Poll);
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
        // The window may have been resized while the renderer was being created.
        let size = window.inner_size();
        renderer.resize(size.width, size.height);
        // Frame generation takes effect here, in the window, and nowhere else (Phase 22).
        renderer.set_frame_generation(self.app.window.frame_generation);
        // So does dynamic resolution, except in a run that must reproduce itself: a fixed time
        // step (a replay) keeps the fixed scale, so its screenshots and reports never depend
        // on how fast this GPU was.
        apply_dynamic_resolution(&mut renderer, &self.app.window);
        renderer.hold_dynamic_resolution(self.app.fixed_delta.is_some());
        self.app.pacer = Some(FramePacer::new(self.app.window.vsync));
        self.app.world.insert_resource(renderer);
        self.app.run_startup();
        window.request_redraw();
        self.window = Some(window);
    }
}

impl ApplicationHandler for Runner {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() || self.pending.is_some() {
            return;
        }
        let config = &self.app.window;
        let attributes = Window::default_attributes()
            .with_title(config.title.clone())
            .with_inner_size(LogicalSize::new(config.width, config.height))
            .with_resizable(config.resizable);
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(e) => return self.fail(event_loop, EngineError::Window(e)),
        };

        // A touchpad scrolls in pixels, which the input turns into lines at this scale.
        if let Some(input) = self.app.world.resource_mut::<Input>() {
            input.set_scale_factor(window.scale_factor() as f32);
        }
        let size = window.inner_size();
        let vsync = self.app.window.vsync;
        let hdr = self.app.window.hdr;
        let future = Box::pin(Renderer::with_surface_hdr(
            window.clone(),
            size.width,
            size.height,
            vsync,
            hdr,
        ));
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
        // which is what a first-person camera turns with (ABI 1.12).
        if let winit::event::DeviceEvent::MouseMotion { delta } = event
            && let Some(input) = self.app.world.resource_mut::<Input>()
        {
            input.add_mouse_motion(ackee_core::math::Vec2::new(delta.0 as f32, delta.1 as f32));
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if let Some(input) = self.app.world.resource_mut::<Input>() {
            input.handle_window_event(&event);
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Focused(focused) => self.pads.set_focused(focused),
            WindowEvent::Resized(size) => {
                if let Some(renderer) = self.app.world.resource_mut::<Renderer>() {
                    renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                // Pads are read at the start of the frame, as the window's own events arrive
                // before it. A replay plays its own recorded pads; the ones on the desk are
                // not read into it.
                let live = self
                    .app
                    .world
                    .resource::<crate::game::InputReplay>()
                    .is_none()
                    && self
                        .app
                        .world
                        .resource::<crate::netplay::TickInputReplay>()
                        .is_none();
                if let Some(input) = self.app.world.resource_mut::<Input>() {
                    self.pads.poll(input, live);
                }
                if let Err(e) = self.app.frame() {
                    return self.fail(event_loop, e);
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
                // Capture or release the mouse (ABI 1.12). Locked is the better mode where the
                // platform has it; Windows only confines, which raw motion makes just as good.
                if let Some(captured) = self
                    .app
                    .world
                    .resource_mut::<ackee_scene::PendingMouseCapture>()
                    .and_then(|pending| pending.0.take())
                    && let Some(window) = &self.window
                {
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
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.poll_renderer(event_loop);
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
}
