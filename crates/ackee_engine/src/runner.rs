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

use ackee_platform::Input;
use ackee_render::{RenderError, Renderer};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use crate::app::{App, AppExit};
use crate::error::EngineError;

type RendererFuture = Pin<Box<dyn Future<Output = Result<Renderer, RenderError>>>>;

struct Runner {
    app: App,
    /// Set once the renderer exists and startup has run.
    window: Option<Arc<Window>>,
    /// The window and renderer being created.
    pending: Option<(Arc<Window>, RendererFuture)>,
    error: Option<EngineError>,
    shown_status: String,
}

pub(crate) fn run_windowed(app: App) -> Result<(), EngineError> {
    let event_loop = EventLoop::new().map_err(EngineError::EventLoop)?;
    let mut runner = Runner {
        app,
        window: None,
        pending: None,
        error: None,
        shown_status: String::new(),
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
            WindowEvent::Resized(size) => {
                if let Some(renderer) = self.app.world.resource_mut::<Renderer>() {
                    renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.app.frame() {
                    return self.fail(event_loop, e);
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
