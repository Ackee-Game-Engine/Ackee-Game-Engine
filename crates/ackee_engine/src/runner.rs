//! Windowed main loop on top of winit.

use std::sync::Arc;

use ackee_platform::Input;
use ackee_render::Renderer;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

use crate::app::{App, AppExit};
use crate::error::EngineError;

struct Runner {
    app: App,
    window: Option<Arc<Window>>,
    error: Option<EngineError>,
    shown_status: String,
}

pub(crate) fn run_windowed(app: App) -> Result<(), EngineError> {
    let event_loop = EventLoop::new().map_err(EngineError::EventLoop)?;
    let mut runner = Runner {
        app,
        window: None,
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
}

impl ApplicationHandler for Runner {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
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
        let renderer = match pollster::block_on(Renderer::with_surface(
            window.clone(),
            size.width,
            size.height,
            vsync,
        )) {
            Ok(renderer) => renderer,
            Err(e) => return self.fail(event_loop, e.into()),
        };
        self.app.world.insert_resource(renderer);
        self.app.run_startup();
        self.window = Some(window);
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

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
}
