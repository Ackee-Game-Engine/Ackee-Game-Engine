//! A window that draws only UI (Phase 93c): winit, egui and a small wgpu device of its own, with
//! no renderer and no engine behind it. The Ackee Launcher is built on it.
//!
//! ```no_run
//! use ackee_ui_kit::shell::{self, ShellApp, ShellFrame, ShellOptions};
//!
//! struct Hello;
//!
//! impl ShellApp for Hello {
//!     fn ui(&mut self, ui: &mut egui::Ui, frame: &mut ShellFrame) {
//!         egui::CentralPanel::default().show(ui, |ui| {
//!             if ui.button("Close").clicked() {
//!                 frame.close();
//!             }
//!         });
//!     }
//! }
//!
//! fn main() -> Result<(), String> {
//!     let started = std::time::Instant::now();
//!     let options = ShellOptions {
//!         title: "Hello".to_owned(),
//!         started: Some(started),
//!         ..Default::default()
//!     };
//!     shell::run(options, |_context| Hello)
//! }
//! ```
//!
//! **It draws when something happens, and sleeps otherwise.** A frame runs for an input event,
//! for as long as egui is animating, when the app asked for one ([`ShellFrame::repaint_after`],
//! or egui's own `request_repaint_after`), and when another thread calls
//! `egui::Context::request_repaint` on a clone of the context `make` was given, which is how a
//! worker says its result is ready. Between those the event loop waits on the system and uses
//! no processor and no GPU.
//!
//! **The look is the kit's.** [`run`] and [`render_offscreen`] apply [`crate::theme`] to the
//! context before `make` sees it, always the dark Workbench look whatever the system's theme.
//!
//! **Pictures.** The app has the egui context (`ui.ctx()`, and `make`'s argument), so
//! `Context::load_texture` works as it does anywhere; [`crate::Image`] decodes a PNG and
//! makes the texture.
//!
//! **Starting fast.** The device is opened on one backend at a time ([`DEFAULT_BACKENDS`]),
//! on the adapter the system lists first, which is the one the desktop is drawn on
//! (`WGPU_POWER_PREF=low` or `high` asks for another), and the first frame is drawn before the
//! window is shown. One line is logged then: `shell start-up: first frame presented`, with
//! how long it took, the backend and the adapter. Nearly all of that time is the GPU driver's
//! (`docs/perf.md`, "The UI shell's start").

mod gpu;
mod offscreen;
mod repaint;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui_winit::accesskit_winit;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowId};

pub use gpu::DEFAULT_BACKENDS;
pub use offscreen::{OffscreenAdapter, render_offscreen, render_offscreen_on};

use gpu::Painter;
use repaint::Repaint;

/// How often a window that cannot be presented to (minimised, or hidden behind others on a
/// system that says so) runs a frame at most, when something keeps asking for one. Nothing
/// else paces those frames: there is no vertical sync to wait for.
const UNPRESENTED_FRAME_INTERVAL: Duration = Duration::from_millis(100);

/// The window [`run`] opens.
#[derive(Debug, Clone)]
pub struct ShellOptions {
    /// The title bar's text. [`ShellFrame::set_title`] changes it later.
    pub title: String,
    /// The size of the window's contents, in logical pixels (the system's scale multiplies it).
    pub size: [u32; 2],
    /// The smallest the window can be dragged to, in logical pixels.
    pub min_size: Option<[u32; 2]>,
    /// The GPU backends to open the device on, as one instance. `None` takes what
    /// `WGPU_BACKEND` names, and otherwise tries [`DEFAULT_BACKENDS`] one at a time.
    pub backends: Option<wgpu::Backends>,
    /// When the program started: `Instant::now()` as the first line of `main`. The start-up
    /// line's `process_ms` counts from it (`since=main`); without it, from [`run`]
    /// (`since=run`). Neither includes loading the executable, which only a clock outside the
    /// process sees.
    pub started: Option<Instant>,
}

impl Default for ShellOptions {
    fn default() -> Self {
        Self {
            title: "Ackee".to_owned(),
            size: [1120, 720],
            min_size: None,
            backends: None,
            started: None,
        }
    }
}

/// What an app can ask of its window during a frame.
///
/// Everything else egui offers a window goes through the context as usual
/// (`ui.ctx().send_viewport_cmd(..)`): the shell carries out the commands of the root viewport.
#[derive(Debug)]
pub struct ShellFrame {
    context: egui::Context,
    index: u64,
    close: bool,
}

impl ShellFrame {
    fn new(context: &egui::Context, index: u64) -> Self {
        Self {
            context: context.clone(),
            index,
            close: false,
        }
    }

    /// How many frames ran before this one: 0 for the first.
    pub fn index(&self) -> u64 {
        self.index
    }

    /// Closes the window when this frame ends, without asking the app again.
    pub fn close(&mut self) {
        self.close = true;
    }

    /// Minimises the window.
    pub fn minimize(&mut self) {
        self.context
            .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }

    /// Brings the window forward, restoring it first if it is minimised. (Windows may flash
    /// the taskbar button instead, where the program is not the one in front.)
    pub fn focus(&mut self) {
        if self.context.input(|input| input.viewport().minimized) == Some(true) {
            self.context
                .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
        self.context.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// Changes the title bar's text.
    pub fn set_title(&mut self, title: &str) {
        self.context
            .send_viewport_cmd(egui::ViewportCommand::Title(title.to_owned()));
    }

    /// Asks for another frame `after` this one, or sooner if something else happens first. The
    /// window otherwise sleeps: an app showing a clock, or polling a file, says so here.
    pub fn repaint_after(&mut self, after: Duration) {
        self.context.request_repaint_after(after);
    }
}

/// A program drawn by the shell.
pub trait ShellApp {
    /// Draws one frame into `ui`, which covers the whole window with no margin and no
    /// background of its own (`egui::CentralPanel` and the other panels give it both). The
    /// context is `ui.ctx()`.
    ///
    /// Called only when a frame is due (see the module's notes), so anything that must change
    /// on its own asks for the next one.
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut ShellFrame);

    /// The window's close button was pressed (or the system asked the window to close).
    /// Returning `false` keeps it open, for an app with something to finish or to ask first; it
    /// closes itself later with [`ShellFrame::close`].
    fn close_requested(&mut self) -> bool {
        true
    }

    /// The window has closed and [`run`] is about to return.
    fn on_exit(&mut self) {}
}

/// Opens the window, applies the kit's theme and fonts to its egui context, sets the Ackee
/// window icon, and runs until the window closes.
///
/// `make` builds the app once the context exists, so it can load textures and keep a clone of
/// the context for its worker threads. It runs on the calling thread, which must be the
/// program's main thread on the systems that insist on that.
pub fn run<A: ShellApp + 'static>(
    options: ShellOptions,
    make: impl FnOnce(&egui::Context) -> A + 'static,
) -> Result<(), String> {
    let launched = Instant::now();
    let event_loop = EventLoop::<Event>::with_user_event()
        .build()
        .map_err(|e| e.to_string())?;
    let mut shell = Shell {
        launched,
        proxy: event_loop.create_proxy(),
        options,
        make: Some(make),
        running: None,
        error: None,
    };
    event_loop.run_app(&mut shell).map_err(|e| e.to_string())?;
    if let Some(mut running) = shell.running.take() {
        running.app.on_exit();
    }
    shell.error.map_or(Ok(()), Err)
}

/// The Ackee mark as a window icon. `None` if the embedded picture does not decode: a window
/// without an icon still works, so that is not worth failing a program over.
pub fn window_icon() -> Option<winit::window::Icon> {
    let icon = crate::image::window_icon()?;
    winit::window::Icon::from_rgba(icon.rgba, icon.size[0], icon.size[1]).ok()
}

/// What reaches the loop from outside the window's own events.
#[derive(Debug)]
enum Event {
    /// A screen reader started listening, asked for something, or stopped.
    Reader(accesskit_winit::Event),
    /// egui wants a frame `when`; it had completed `passes` passes when it asked.
    Repaint { when: Option<Instant>, passes: u64 },
}

impl From<accesskit_winit::Event> for Event {
    fn from(event: accesskit_winit::Event) -> Self {
        Self::Reader(event)
    }
}

struct Shell<A, F> {
    /// When [`run`] was called.
    launched: Instant,
    proxy: EventLoopProxy<Event>,
    options: ShellOptions,
    make: Option<F>,
    running: Option<Running<A>>,
    error: Option<String>,
}

struct Running<A> {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    painter: Painter,
    egui: egui_winit::State,
    /// The window as egui is told about it, and where the commands it is sent are noted.
    viewport: egui::ViewportInfo,
    app: A,
    repaint: Repaint,
    frames: u64,
    /// The close button was pressed and the app has not been asked yet.
    close_asked: bool,
    /// Whether the shell paces an animation's frames itself, to the display's refresh rate:
    /// on OpenGL, where presenting did not wait for the display when it was measured. The
    /// other backends wait in the present, and a second clock beside the display's only
    /// slowed them (Vulkan fell from the display's 144 frames a second to about 60).
    paced: bool,
    /// Set until the first frame has been presented, for the start-up line.
    startup: Option<Startup>,
}

/// The start's milestones, in milliseconds from `since`.
struct Startup {
    since: Instant,
    /// Whether `since` is the program's own start rather than [`run`]'s.
    from_process: bool,
    window_ms: f64,
    device_ms: f64,
    backend: String,
    adapter: String,
}

impl<A: ShellApp, F: FnOnce(&egui::Context) -> A> Shell<A, F> {
    fn start(&mut self, event_loop: &ActiveEventLoop) -> Result<Running<A>, String> {
        let since = self.options.started.unwrap_or(self.launched);
        let elapsed_ms = || since.elapsed().as_secs_f64() * 1000.0;
        let [width, height] = self.options.size;
        let mut attributes = Window::default_attributes()
            .with_title(&self.options.title)
            .with_window_icon(window_icon())
            .with_inner_size(LogicalSize::new(width.max(1), height.max(1)))
            // Shown once a screen reader's adapter is on it, as AccessKit asks, and once it
            // has a frame to show rather than a white rectangle.
            .with_visible(false);
        if let Some([width, height]) = self.options.min_size {
            attributes = attributes.with_min_inner_size(LogicalSize::new(width, height));
        }
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .map_err(|e| e.to_string())?,
        );
        let window_ms = elapsed_ms();

        let opened = gpu::open(
            &gpu::backend_order(self.options.backends),
            gpu::Kind::Any,
            gpu::window_flags(),
            || Some(Box::new(event_loop.owned_display_handle())),
            |instance| {
                instance
                    .create_surface(window.clone())
                    .map(Some)
                    .map_err(|e| e.to_string())
            },
        )?;
        let gpu::Opened {
            surface,
            adapter,
            device,
            queue,
        } = opened;
        let surface = surface.ok_or("the GPU cannot present to this window")?;
        let size = window.inner_size();
        let format = gpu::pick_format(&surface.get_capabilities(&adapter).formats)
            .ok_or("the GPU cannot present to this window")?;
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("the GPU cannot present to this window")?;
        config.format = format;
        config.present_mode = wgpu::PresentMode::AutoVsync;
        surface.configure(&device, &config);
        let max_texture_side = device.limits().max_texture_dimension_2d as usize;
        let info = adapter.get_info();
        let painter = Painter::new(device, queue, format, egui_wgpu::RendererOptions::default());
        let device_ms = elapsed_ms();

        let context = egui::Context::default();
        style(&context);
        // Wakes the loop for a repaint asked of the context from anywhere, another thread
        // included. Called with egui's lock held, so it only posts the request.
        let proxy = Mutex::new(self.proxy.clone());
        context.set_request_repaint_callback(move |info| {
            if info.viewport_id != egui::ViewportId::ROOT {
                return;
            }
            let event = Event::Repaint {
                when: Instant::now().checked_add(info.delay),
                passes: info.current_cumulative_pass_nr,
            };
            if let Ok(proxy) = proxy.lock() {
                // An error means the loop has ended, and with it the need to draw.
                let _ = proxy.send_event(event);
            }
        });
        let mut egui = egui_winit::State::new(
            context.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(max_texture_side),
        );
        // The UI for a screen reader: egui builds the tree while one listens.
        egui.init_accesskit(event_loop, &window, self.proxy.clone());
        let mut viewport = egui::ViewportInfo::default();
        egui_winit::update_viewport_info(&mut viewport, &context, &window, true);

        let make = self.make.take().ok_or("the window was started twice")?;
        let app = make(&context);
        Ok(Running {
            window,
            surface,
            config,
            painter,
            egui,
            viewport,
            app,
            repaint: Repaint::default(),
            frames: 0,
            close_asked: false,
            paced: info.backend == wgpu::Backend::Gl,
            startup: Some(Startup {
                since,
                from_process: self.options.started.is_some(),
                window_ms,
                device_ms,
                backend: info.backend.to_string(),
                adapter: info.name,
            }),
        })
    }
}

/// The kit's look on a context of the shell's: the theme, held to its dark style whatever the
/// system's theme is. (egui keeps a style for each, and the theme fills in the dark one.)
fn style(context: &egui::Context) {
    context.set_theme(egui::Theme::Dark);
    crate::theme::apply(context);
}

impl<A: ShellApp, F: FnOnce(&egui::Context) -> A> ApplicationHandler<Event> for Shell<A, F> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() || self.make.is_none() {
            return;
        }
        match self.start(event_loop) {
            Ok(mut running) => {
                // The first frame is drawn before the window is shown, and a second follows
                // it: egui lays some things out a frame late.
                let frame = running.frame();
                running.window.set_visible(true);
                if frame.presented {
                    running.report_start();
                }
                if frame.close {
                    event_loop.exit();
                }
                running.repaint.request(Instant::now());
                self.running = Some(running);
            }
            Err(error) => {
                self.error = Some(error);
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: Event) {
        let Some(running) = &mut self.running else {
            return;
        };
        match event {
            Event::Reader(event) => {
                use accesskit_winit::WindowEvent as Reader;
                match event.window_event {
                    Reader::InitialTreeRequested => running.egui.egui_ctx().enable_accesskit(),
                    Reader::ActionRequested(request) => {
                        running.egui.on_accesskit_action_request(request);
                    }
                    Reader::AccessibilityDeactivated => {
                        running.egui.egui_ctx().disable_accesskit();
                    }
                }
                running.repaint.request(Instant::now());
            }
            Event::Repaint { when, passes } => {
                let completed = running.egui.egui_ctx().cumulative_pass_nr();
                if let Some(when) = when
                    && repaint::still_wanted(passes, completed)
                {
                    running.repaint.request(when);
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(running) = &mut self.running else {
            return;
        };
        let response = running.egui.on_window_event(&running.window, &event);
        if response.repaint {
            running.repaint.request(Instant::now());
        }
        match event {
            WindowEvent::CloseRequested => {
                running.close_asked = true;
                running.repaint.request(Instant::now());
            }
            WindowEvent::Resized(size) => {
                // Zero by zero is a minimised window: the surface keeps its last size, and
                // frames are not presented until it has one again.
                if size.width > 0 && size.height > 0 {
                    running.config.width = size.width;
                    running.config.height = size.height;
                    running
                        .surface
                        .configure(&running.painter.device, &running.config);
                }
                running.repaint.request(Instant::now());
            }
            WindowEvent::RedrawRequested => {
                let close = running.run_frame();
                if close {
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }

    /// Everything that happened has been handled: draw if a frame is due, and otherwise sleep
    /// until the next one is, or until something else happens.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(running) = &mut self.running else {
            return;
        };
        if running.repaint.is_due(Instant::now()) {
            if running.minimized() {
                // The system sends a minimised window nothing to draw for, and the app may be
                // waiting for this very frame to come forward again: a worker's result is in.
                // Such a frame is not presented, so the next is held back and this cannot spin.
                if running.run_frame() {
                    event_loop.exit();
                }
            } else {
                // The frame itself clears the request, so one the system asks for serves it
                // too.
                running.window.request_redraw();
                event_loop.set_control_flow(ControlFlow::Wait);
                return;
            }
        }
        if let Some(when) = running.repaint.next() {
            event_loop.set_control_flow(ControlFlow::WaitUntil(when));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}

/// How a frame ended.
struct FrameEnd {
    /// The window is to close.
    close: bool,
    /// The frame reached the window.
    presented: bool,
}

impl<A: ShellApp> Running<A> {
    fn minimized(&self) -> bool {
        let size = self.window.inner_size();
        size.width == 0 || size.height == 0 || self.window.is_minimized() == Some(true)
    }

    /// How long the display the window is on shows a frame.
    fn refresh(&self) -> Duration {
        let monitor = self.window.current_monitor();
        repaint::refresh_interval(monitor.and_then(|monitor| monitor.refresh_rate_millihertz()))
    }

    /// A frame after the first. Returns whether the window is to close.
    fn run_frame(&mut self) -> bool {
        let frame = self.frame();
        if frame.presented {
            self.report_start();
        }
        frame.close
    }

    /// Logs how long the start took, once: called when a frame has been presented and the
    /// window is shown.
    fn report_start(&mut self) {
        let Some(startup) = self.startup.take() else {
            return;
        };
        // The start, as docs/perf.md's "The UI shell's start" reads it: the window, then the
        // GPU device, then the first presented frame.
        tracing::info!(
            process_ms = (startup.since.elapsed().as_secs_f64() * 1000.0).round() as u64,
            since = if startup.from_process { "main" } else { "run" },
            window_ms = startup.window_ms.round() as u64,
            device_ms = startup.device_ms.round() as u64,
            backend = %startup.backend,
            adapter = %startup.adapter,
            "shell start-up: first frame presented"
        );
    }

    /// Runs one frame of the app and presents it.
    fn frame(&mut self) -> FrameEnd {
        self.repaint.clear();
        let started = Instant::now();
        let context = self.egui.egui_ctx().clone();

        // A close the app refuses is forgotten; one it accepts ends the loop after this frame.
        let closing = std::mem::take(&mut self.close_asked) && self.app.close_requested();

        egui_winit::update_viewport_info(&mut self.viewport, &context, &self.window, false);
        let mut input = self.egui.take_egui_input(&self.window);
        input
            .viewports
            .insert(egui::ViewportId::ROOT, self.viewport.clone());
        self.viewport.events.clear();

        let mut frame = ShellFrame::new(&context, self.frames);
        let output = context.run_ui(input, |ui| self.app.ui(ui, &mut frame));
        self.frames += 1;
        let egui::FullOutput {
            platform_output,
            textures_delta,
            shapes,
            pixels_per_point,
            mut viewport_output,
        } = output;
        self.egui
            .handle_platform_output(&self.window, platform_output);

        // What the app asked of the window through egui, and when egui wants the next frame.
        if let Some(root) = viewport_output.remove(&egui::ViewportId::ROOT) {
            self.repaint
                .request_after(Instant::now(), root.repaint_delay);
            let mut actions = Vec::new();
            egui_winit::process_viewport_commands(
                &context,
                &mut self.viewport,
                root.commands,
                &self.window,
                &mut actions,
            );
            self.clipboard(actions);
        }
        // egui's own way to close a window: the command arrives as an event for the next frame.
        let closing = closing
            || frame.close
            || std::mem::take(&mut self.viewport.events).contains(&egui::ViewportEvent::Close);

        let presented = self.present(&context, shapes, textures_delta, pixels_per_point);
        if !presented {
            self.repaint
                .hold_until(Instant::now() + UNPRESENTED_FRAME_INTERVAL);
        } else if self.paced
            && let Some(earliest) = repaint::pace(started, started.elapsed(), self.refresh())
        {
            self.repaint.hold_until(earliest);
        }
        FrameEnd {
            close: closing,
            presented,
        }
    }

    /// Draws the frame's shapes to the window. `false` if there was nothing to draw to: a
    /// minimised window, or a surface the system would not hand out this time.
    fn present(
        &mut self,
        context: &egui::Context,
        shapes: Vec<egui::epaint::ClippedShape>,
        textures: egui::TexturesDelta,
        pixels_per_point: f32,
    ) -> bool {
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            self.painter.keep_textures(textures);
            return false;
        }
        let Some(frame) = self.acquire() else {
            self.painter.keep_textures(textures);
            return false;
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.config.format),
            ..Default::default()
        });
        self.painter.paint(
            context,
            shapes,
            textures,
            pixels_per_point,
            &view,
            [self.config.width, self.config.height],
        );
        self.painter.queue.present(frame);
        true
    }

    /// The window's next image. A surface that is out of date or lost (a resize the event has
    /// not caught up with, a display mode change, the driver restarting) is configured again
    /// and asked once more.
    fn acquire(&mut self) -> Option<wgpu::SurfaceTexture> {
        for _ in 0..2 {
            match self.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(frame) => return Some(frame),
                wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                    // Still drawable; the next frame gets a surface that fits.
                    drop(frame);
                    self.surface.configure(&self.painter.device, &self.config);
                }
                wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                    self.surface.configure(&self.painter.device, &self.config);
                }
                // Hidden, or the system is busy: there is nothing to draw to for now.
                wgpu::CurrentSurfaceTexture::Timeout
                | wgpu::CurrentSurfaceTexture::Occluded
                | wgpu::CurrentSurfaceTexture::Validation => return None,
            }
        }
        None
    }

    /// Cut, copy and paste asked for through the context rather than the keyboard.
    fn clipboard(&mut self, actions: Vec<egui_winit::ActionRequested>) {
        for action in actions {
            let event = match action {
                egui_winit::ActionRequested::Cut => egui::Event::Cut,
                egui_winit::ActionRequested::Copy => egui::Event::Copy,
                egui_winit::ActionRequested::Paste => match self.egui.clipboard_text() {
                    Some(text) => egui::Event::Paste(text),
                    None => continue,
                },
                // A picture of the window is `render_offscreen`'s to take.
                egui_winit::ActionRequested::Screenshot(_) => continue,
            };
            self.egui.egui_input_mut().events.push(event);
            self.repaint.request(Instant::now());
        }
    }
}
