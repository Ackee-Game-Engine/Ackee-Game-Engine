//! The editor window: winit events, the wgpu surface, and one editor frame per redraw.

use std::sync::Arc;
use std::time::Instant;

use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::core::log::LogBuffer;
use ackee_engine::ecs::World;
use ackee_engine::render::{Renderer, wgpu};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Icon, Window, WindowId};

use crate::app::{EditorApp, PendingAction};
use crate::gpu::UiPainter;

struct Running {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    egui: egui_winit::State,
    painter: UiPainter,
    app: EditorApp,
    last_frame: Instant,
    frame_index: u64,
    title: String,
    /// The machine's gamepads, which reach the game while it is playing and has focus.
    pads: ackee_engine::platform::GamepadBackend,
    /// Whether the pads were reaching the game last frame, so that they let go of it when
    /// they stop.
    pads_live: bool,
    /// How long the start took, logged when the first frame is presented (68e).
    startup: Option<Startup>,
    /// The editor's hold on its project, for the Ackee Launcher (Phase 93h): the lock that
    /// says the project is open here, and the watch for the launcher asking this window to
    /// come forward. `None` with no project open. Let go of when the window closes.
    session: Option<crate::launcher::ProjectSession>,
    /// The mouse in window pixels, its left button, and Option (Alt): the device preview's
    /// finger (Phase 100A18).
    pointer: [f32; 2],
    pointer_down: bool,
    alt: bool,
}

/// The start's milestones, from `run_with_launch` being called.
struct Startup {
    launched: Instant,
    renderer_ms: f64,
    project_ms: f64,
}

struct Shell {
    /// When `run_with_launch` was called, for the start-up line.
    launched: Instant,
    options: Option<EditorOptions>,
    frame_limit: Option<u64>,
    frames: u64,
    log: LogBuffer,
    running: Option<Running>,
    error: Option<String>,
    /// What the command line asked for beside the window.
    launch: Launch,
    /// Where a screen reader's requests come back into the loop (Phase 59e).
    proxy: winit::event_loop::EventLoopProxy<egui_winit::accesskit_winit::Event>,
}

/// What the command line can ask of the editor beyond the scene: the sockets it serves.
#[derive(Debug, Clone, Default)]
pub struct Launch {
    /// Set when `ackee edit --mcp` asked for a socket; the inner list replaces the project's
    /// `[mcp] allow`.
    pub mcp: Option<Option<Vec<ackee_mcp::Permission>>>,
    /// `ackee edit --live-link`: listen for the Blender add-on this session, whatever the
    /// preference says.
    pub live_link: bool,
}

/// Opens the editor window and runs until it is closed (or for `frame_limit` frames).
pub fn run(options: EditorOptions, log: LogBuffer, frame_limit: Option<u64>) -> Result<(), String> {
    run_with_launch(options, log, frame_limit, Launch::default())
}

/// The same, with a socket an assistant can attach to (`ackee edit --mcp`).
pub fn run_with_mcp(
    options: EditorOptions,
    log: LogBuffer,
    frame_limit: Option<u64>,
    mcp: Option<Option<Vec<ackee_mcp::Permission>>>,
) -> Result<(), String> {
    run_with_launch(
        options,
        log,
        frame_limit,
        Launch {
            mcp,
            ..Default::default()
        },
    )
}

/// The same, with whatever sockets `launch` asks for.
pub fn run_with_launch(
    options: EditorOptions,
    log: LogBuffer,
    frame_limit: Option<u64>,
    launch: Launch,
) -> Result<(), String> {
    let event_loop = EventLoop::<egui_winit::accesskit_winit::Event>::with_user_event()
        .build()
        .map_err(|e| e.to_string())?;
    let mut shell = Shell {
        launched: Instant::now(),
        proxy: event_loop.create_proxy(),
        options: Some(options),
        frame_limit,
        frames: 0,
        log,
        running: None,
        error: None,
        launch,
    };
    event_loop.run_app(&mut shell).map_err(|e| e.to_string())?;
    shell.error.map_or(Ok(()), Err)
}

impl Shell {
    fn start(&mut self, event_loop: &ActiveEventLoop) -> Result<Running, String> {
        let attributes = Window::default_attributes()
            .with_title("Ackee Editor")
            .with_window_icon(window_icon())
            .with_inner_size(LogicalSize::new(1600, 960))
            // Shown once a screen reader's adapter is on it, as AccessKit asks.
            .with_visible(false);
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .map_err(|e| e.to_string())?,
        );
        ackee_engine::render::set_pipeline_cache_directory(
            ackee_project::user_dirs::user_cache_dir("ackee")
                .map(|dir| dir.join("pipelines").join("editor")),
        );
        let instance = Renderer::create_instance();
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| e.to_string())?;
        let renderer =
            pollster::block_on(Renderer::offscreen(&instance, Some(&surface), 1280, 720))
                .map_err(|e| e.to_string())?;

        let size = window.inner_size();
        let capabilities = surface.get_capabilities(renderer.adapter());
        let format = capabilities
            .formats
            .iter()
            .copied()
            // egui blends in gamma space and prefers a non-sRGB target.
            .find(|format| !format.is_srgb())
            .or(capabilities.formats.first().copied())
            .ok_or("the GPU cannot present to this window")?;
        let mut config = surface
            .get_default_config(renderer.adapter(), size.width.max(1), size.height.max(1))
            .ok_or("the GPU cannot present to this window")?;
        config.format = format;
        config.present_mode = wgpu::PresentMode::AutoVsync;
        surface.configure(renderer.device(), &config);

        let painter = UiPainter::new(&renderer, format);
        let max_texture_side = renderer.device().limits().max_texture_dimension_2d as usize;
        let mut world = World::new();
        let mut renderer = renderer;
        // The editor shows every texture whole, whatever a game's budget says (Phase 28i).
        renderer.set_texture_streaming_allowed(false);
        ackee_engine::render::insert_renderer(&mut world, renderer);
        let renderer_ms = self.launched.elapsed().as_secs_f64() * 1000.0;
        let options = self.options.take().expect("started once");
        let editor = Editor::new(world, options)?;
        let project_ms = self.launched.elapsed().as_secs_f64() * 1000.0;
        let session = editor.project().map(|project| {
            // A run that closes itself after some frames is a tool measuring the editor, not
            // the developer opening the project: it does not move the project up the list.
            if self.frame_limit.is_none() {
                crate::launcher::record_project(&project.dir);
            }
            crate::launcher::ProjectSession::open(&project.dir)
        });

        let context = egui::Context::default();
        crate::style(&context);
        let mut egui = egui_winit::State::new(
            context,
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(max_texture_side),
        );
        // The panels for a screen reader: egui builds the tree while one listens.
        egui.init_accesskit(event_loop, &window, self.proxy.clone());
        window.set_visible(true);
        Ok(Running {
            window,
            surface,
            config,
            egui,
            painter,
            app: {
                let mut app = EditorApp::new(editor, self.log.clone());
                if let Some(allow) = self.launch.mcp.clone() {
                    match app.serve_mcp(allow) {
                        Ok(port) => println!("mcp: attach with `ackee mcp --attach` (port {port})"),
                        Err(error) => eprintln!("error: cannot serve MCP: {error}"),
                    }
                }
                if self.launch.live_link {
                    match app.force_live_link() {
                        Ok(port) => println!("live link: listening on port {port}"),
                        Err(error) => eprintln!("error: cannot start the live link: {error}"),
                    }
                }
                app
            },
            last_frame: Instant::now(),
            frame_index: 0,
            title: String::new(),
            pads: ackee_engine::platform::GamepadBackend::new(),
            pads_live: false,
            startup: Some(Startup {
                launched: self.launched,
                renderer_ms,
                project_ms,
            }),
            session,
            pointer: [0.0; 2],
            pointer_down: false,
            alt: false,
        })
    }
}

/// The Ackee mark, for the title bar and the taskbar: the kit's, which the launcher's window
/// wears too. A window without an icon still works, so a broken decode is not worth failing
/// the editor over.
fn window_icon() -> Option<Icon> {
    ackee_ui_kit::shell::window_icon()
}

impl ApplicationHandler<egui_winit::accesskit_winit::Event> for Shell {
    /// A screen reader started listening, asked for something, or stopped (Phase 59e).
    fn user_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        event: egui_winit::accesskit_winit::Event,
    ) {
        use egui_winit::accesskit_winit::WindowEvent as Reader;
        let Some(running) = &mut self.running else {
            return;
        };
        match event.window_event {
            Reader::InitialTreeRequested => running.egui.egui_ctx().enable_accesskit(),
            Reader::ActionRequested(request) => running.egui.on_accesskit_action_request(request),
            Reader::AccessibilityDeactivated => running.egui.egui_ctx().disable_accesskit(),
        }
        running.window.request_redraw();
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() || self.options.is_none() {
            return;
        }
        match self.start(event_loop) {
            Ok(running) => {
                // Cmd+Q closes the window, so it asks about unsaved changes as closing does.
                ackee_platform::app_menu::install("Ackee Editor");
                self.running = Some(running);
            }
            Err(error) => {
                self.error = Some(error);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(running) = &mut self.running else {
            return;
        };
        let response = running.egui.on_window_event(&running.window, &event);
        let viewport = running.app.game_view_rect();
        if let WindowEvent::ModifiersChanged(modifiers) = &event {
            running.alt = modifiers.state().alt_key();
        }
        // In the device preview the mouse is a finger, and the game sees no mouse at all.
        let previewing = running.app.device_preview().is_some() && running.app.game_wants_input();
        let fingered = previewing && running.device_pointer(&event, viewport);
        if !fingered
            && running.app.game_wants_input()
            && let Some(input) = running.app.editor.game_input_mut()
        {
            match (&event, viewport) {
                // The game sees the cursor relative to the viewport it is drawn in.
                (WindowEvent::CursorMoved { position, .. }, Some([left, top, width, height])) => {
                    let local = ackee_engine::core::math::Vec2::new(
                        position.x as f32 - left,
                        position.y as f32 - top,
                    );
                    input.set_window_size(ackee_engine::core::math::Vec2::new(width, height));
                    input.set_cursor_position(Some(local));
                }
                (WindowEvent::Resized(_), Some(_)) => {}
                _ => input.handle_window_event(&event),
            }
        }
        match event {
            WindowEvent::CloseRequested => running.app.guarded(PendingAction::Exit),
            WindowEvent::Resized(size) => {
                running.config.width = size.width.max(1);
                running.config.height = size.height.max(1);
                running
                    .surface
                    .configure(running.painter.device(), &running.config);
            }
            WindowEvent::RedrawRequested => {
                running.frame();
                self.frames += 1;
                if self.frame_limit.is_some_and(|limit| self.frames >= limit) {
                    event_loop.exit();
                }
            }
            _ => {}
        }
        if response.repaint {
            running.window.request_redraw();
        }
        if running.app.ui.exit {
            event_loop.exit();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(running) = &mut self.running else {
            return;
        };
        if let Some(session) = &mut running.session {
            let now = Instant::now();
            // The launcher asked for this window: the developer clicked the card of a
            // project that is open here.
            if session.focus_requested(now) {
                if running.window.is_minimized() == Some(true) {
                    running.window.set_minimized(false);
                }
                running.window.focus_window();
                ackee_engine::core::log::info!("brought forward: the launcher asked for it");
            }
            // A minimised window is sent nothing to draw, and the loop would sleep until it
            // is: wake at least this often, so the launcher is still answered.
            event_loop.set_control_flow(ControlFlow::WaitUntil(now + crate::launcher::FOCUS_POLL));
        }
        running.window.request_redraw();
    }
}

impl Running {
    /// The device preview's finger from a mouse event: true when the event was the mouse's,
    /// and so is not the game's.
    fn device_pointer(&mut self, event: &WindowEvent, viewport: Option<[f32; 4]>) -> bool {
        use ackee_engine::core::math::Vec2;
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer = [position.x as f32, position.y as f32];
            }
            WindowEvent::MouseInput {
                state,
                button: winit::event::MouseButton::Left,
                ..
            } => self.pointer_down = state.is_pressed(),
            WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } => return true,
            _ => return false,
        }
        let Some([left, top, width, height]) = viewport else {
            return true;
        };
        let at = Vec2::new(self.pointer[0] - left, self.pointer[1] - top);
        let inside = at.x >= 0.0 && at.y >= 0.0 && at.x <= width && at.y <= height;
        let centre = Vec2::new(width, height) * 0.5;
        let fingers =
            self.app
                .ui
                .touch_sim
                .pointer(at, self.pointer_down, self.alt, centre, inside);
        if let Some(input) = self.app.editor.game_input_mut() {
            for finger in fingers {
                input.touch_event(finger.id, finger.phase, finger.position, None);
            }
        }
        true
    }

    fn frame(&mut self) {
        let now = Instant::now();
        let delta = now - self.last_frame;
        self.last_frame = now;
        self.frame_index += 1;
        ackee_engine::core::profile::begin_frame(self.frame_index);
        let frame_scope = ackee_engine::core::profile::scope("editor frame");

        // Pads reach the game as the keyboard does: while it plays and has focus.
        let live = self.app.game_wants_input();
        if let Some(input) = self.app.editor.game_input_mut() {
            input.set_scale_factor(self.window.scale_factor() as f32);
            self.pads.poll(input, live);
            if self.pads_live && !live {
                input.release_pads();
            }
        }
        self.pads_live = live;
        self.app.sync_device_preview();
        {
            let _scope = ackee_engine::core::profile::scope("editor update");
            self.app.update(delta);
        }
        if let Some(input) = self.app.editor.game_input_mut() {
            self.pads.play_rumble(input);
        }
        let texture = self.app.sync_viewport_texture(&mut self.painter);
        let input = self.egui.take_egui_input(&self.window);
        let context = self.egui.egui_ctx().clone();
        let mut output = {
            let _scope = ackee_engine::core::profile::scope("editor ui");
            context.run_ui(input, |ui| self.app.ui(ui, texture))
        };
        self.egui
            .handle_platform_output(&self.window, std::mem::take(&mut output.platform_output));
        self.app.render_scene();
        self.app.sync_viewport_texture(&mut self.painter);

        let title = self.app.title();
        if title != self.title {
            self.window.set_title(&title);
            self.title = title;
        }

        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                self.surface.configure(self.painter.device(), &self.config);
                frame
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(self.painter.device(), &self.config);
                return;
            }
            _ => return,
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.config.format),
            ..Default::default()
        });
        {
            let _scope = ackee_engine::core::profile::scope("editor paint");
            self.painter.paint(
                &context,
                output,
                &view,
                [self.config.width, self.config.height],
            );
            self.painter.queue().present(frame);
        }
        // The start, as docs/perf.md's "The editor's start" reads it: the window and
        // renderer, then the project and its scene, then this first presented frame.
        if let Some(startup) = self.startup.take() {
            ackee_engine::core::log::info!(
                renderer_ms = startup.renderer_ms.round() as u64,
                project_ms = startup.project_ms.round() as u64,
                first_frame_ms = startup.launched.elapsed().as_millis() as u64,
                "editor start-up: first frame presented"
            );
        }
        self.app.editor.end_frame();
        drop(frame_scope);
        ackee_engine::core::profile::end_frame();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_window_icon_decodes() {
        assert!(
            super::window_icon().is_some(),
            "ackee_ui_kit's icons/window-icon-64.png did not decode"
        );
    }
}
