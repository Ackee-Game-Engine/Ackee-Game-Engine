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

fn new_runner(app: App) -> Runner {
    Runner {
        app,
        window: None,
        pending: None,
        error: None,
        shown_status: String::new(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn run_windowed(app: App) -> Result<(), EngineError> {
    let event_loop = EventLoop::new().map_err(EngineError::EventLoop)?;
    let mut runner = new_runner(app);
    event_loop
        .run_app(&mut runner)
        .map_err(EngineError::EventLoop)?;
    runner.app.run_shutdown();
    runner.error.map_or(Ok(()), Err)
}

/// A browser's event loop belongs to the page and cannot be blocked on: `spawn_app` hands the
/// runner over and returns at once, and the game runs from then on in the page's callbacks.
/// Nothing after this call runs while the game is running, so there is no result to give back
/// and no shutdown to run -- the tab closing is the shutdown.
#[cfg(target_arch = "wasm32")]
pub(crate) fn run_windowed(app: App) -> Result<(), EngineError> {
    use winit::platform::web::EventLoopExtWebSys;

    let event_loop = EventLoop::new().map_err(EngineError::EventLoop)?;
    event_loop.spawn_app(new_runner(app));
    Ok(())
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
        self.app.world.insert_platform_resource(renderer);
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
        // In a browser the window is the page's canvas, and the game has to keep the keys it
        // uses (space, the arrows) from scrolling the page.
        #[cfg(target_arch = "wasm32")]
        let attributes = {
            use winit::platform::web::WindowAttributesExtWebSys;
            attributes
                .with_canvas(config.canvas.clone())
                // winit never adds a canvas of its own to the page unless asked to.
                .with_append(config.canvas.is_none())
                .with_prevent_default(true)
        };
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(e) => return self.fail(event_loop, EngineError::Window(e)),
        };

        let size = window.inner_size();
        let vsync = self.app.window.vsync;
        let future = Box::pin(Renderer::with_surface(
            window.clone(),
            size.width,
            size.height,
            vsync,
        ));
        self.pending = Some((window, future));
        self.poll_renderer(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if let Some(input) = self.app.world.resource_mut::<Input>() {
            input.handle_window_event(&event);
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(renderer) = self.app.world.platform_resource_mut::<Renderer>() {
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
                let limit_reached = self
                    .app
                    .frame_limit
                    .is_some_and(|limit| self.app.frame_count() >= limit);
                if limit_reached || self.app.world.resource::<AppExit>().is_some() {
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
