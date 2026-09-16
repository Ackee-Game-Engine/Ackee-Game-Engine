//! The web player: the same engine, started from a page instead of a command line.
//!
//! A packaged web build is `index.html`, the JS glue, the wasm binary and the `.ackpak`, with
//! the game's `game.toml` beside them (`ackee package --target web`). The generated crate's
//! entry point calls [`start`] with its gameplay modules linked in -- the web has no dynamic
//! loading, so modules are part of the binary (ADR 0016).
//!
//! What [`start`] does, in order:
//!
//! 1. Sends panics and logs to the browser console.
//! 2. Reads `?tier=`: `webgl2` (or `downlevel`) forces the Downlevel tier, `webgpu` asks for
//!    Full and fails rather than falling back, and without it a WebGPU adapter means Full and
//!    WebGL2 means Downlevel.
//! 3. Fetches `game.toml`, then the pack it names, reporting progress to the loading element.
//! 4. Opens the game's IndexedDB save store, falling back to saves that last as long as the
//!    tab if the browser refuses.
//! 5. Hands the canvas to winit and starts the engine's usual loop.
//!
//! The page keeps the event loop, so `start` returns as soon as the game is running.

use std::sync::Arc;

use ackee_engine::prelude::*;
use ackee_engine::vfs;
use ackee_project::launcher::LauncherConfig;
use wasm_bindgen::JsCast;

use crate::StaticModule;

/// How the game is started from the page.
#[derive(Debug, Clone)]
pub struct WebOptions {
    /// The `game.toml` to read, relative to the page.
    pub game: String,
    /// The id of the `<canvas>` to draw on. It is created if the page has no such element.
    pub canvas_id: String,
    /// The id of an element whose text follows the download, if the page has one.
    pub loading_id: String,
}

impl Default for WebOptions {
    fn default() -> Self {
        Self {
            game: "game.toml".into(),
            canvas_id: "ackee".into(),
            loading_id: "ackee-loading".into(),
        }
    }
}

/// Starts the game in the page. Returns once it is running, or with the reason it is not.
pub fn start(static_modules: &'static [StaticModule], options: WebOptions) {
    console_error_panic_hook::set_once();
    ackee_engine::core::log::init();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(error) = run(static_modules, options).await {
            ackee_engine::core::log::error!(%error, "the game did not start");
            show_message(&error);
        }
    });
}

async fn run(static_modules: &'static [StaticModule], options: WebOptions) -> Result<(), String> {
    let tier = requested_tier();
    apply_tier(tier);

    let progress = Arc::new(vfs::http::Progress::default());
    let config = vfs::http::fetch(&options.game, &progress).await?;
    let config =
        String::from_utf8(config).map_err(|_| format!("`{}` is not UTF-8 text", options.game))?;
    let config = LauncherConfig::parse(&config)?;

    // The pack is the game: show how much of it has arrived while it downloads.
    let scene;
    let root;
    match &config.game.pack {
        Some(pack) => {
            let progress = Arc::new(vfs::http::Progress::default());
            watch_progress(&options.loading_id, Arc::clone(&progress));
            let fetched = vfs::http::fetch_pack(pack, &progress).await?;
            root = std::path::PathBuf::from("content");
            vfs::mount(&root, fetched);
            scene = root.join(&config.game.scene);
        }
        // A game without a pack reads loose files from the page's origin, which is only
        // useful while developing; every packaged web build has one.
        None => {
            return Err(
                "this game has no content pack; package it with `ackee package --target web`"
                    .into(),
            );
        }
    }
    hide_loading(&options.loading_id);

    let saves = open_saves(&config.game.name).await;
    let mut app = App::new();
    for module in static_modules {
        // SAFETY: the generated player links these modules in and names their entry points.
        unsafe { app.register_static_module(module.name, module.init) }
            .map_err(|e| e.to_string())?;
    }
    if !config.game.graphs.is_empty() {
        // A graph module is a directory the host enumerates with `read_dir`, and a page has
        // none. `ackee package --target web` refuses such a project, so this only catches a
        // hand-written `game.toml`.
        return Err(
            "this game has graph modules, which the web player cannot load yet: they are read \
             from a directory"
                .into(),
        );
    }

    let layers = &config.physics.layers;
    let physics_layers = ackee_engine::physics::CollisionLayers::new(&layers.names, &layers.ignore)
        .map_err(|e| format!("invalid [physics.layers]: {e}"))?;
    let canvas = canvas(&options.canvas_id)?;
    let size = canvas_size(&canvas);
    app.set_window(ackee_engine::platform::WindowConfig {
        title: config.title().to_owned(),
        width: size.0,
        height: size.1,
        vsync: config.window.vsync,
        resizable: true,
        canvas: Some(canvas.clone()),
    })
    .add_plugin(ackee_engine::game::GamePlugin {
        assets: ackee_engine::game::GameAssets {
            root: root.clone(),
            scene,
            // Nothing on the web reads this; the store below is what saves go through.
            save_dir: std::path::PathBuf::from("saves"),
        },
        input_map: config.game.input.as_ref().map(|input| root.join(input)),
        audio_output: true,
        hot_reload: false,
        physics_layers,
        net: crate::net_config(&config.net),
    });
    app.world_mut()
        .insert_resource(ackee_engine::game::Saves(saves));
    // A browser only gives a game the mouse after the player asks for it.
    lock_pointer_on_click(&canvas);
    app.run().map_err(|e| e.to_string())
}

/// The tier the page asked for: `?tier=webgl2`, `?tier=downlevel`, `?tier=webgpu`.
fn requested_tier() -> Option<String> {
    let search = web_sys::window()?.location().search().ok()?;
    let params = web_sys::UrlSearchParams::new_with_str(&search).ok()?;
    params.get("tier")
}

/// Points the renderer at a tier, and at the backend that can serve it: WebGL2 is a different
/// wgpu backend, not a setting, so asking for the Downlevel tier in a browser means asking for
/// the GL backend.
fn apply_tier(tier: Option<String>) {
    match tier.as_deref().map(str::to_ascii_lowercase).as_deref() {
        Some("webgl2") | Some("webgl") | Some("downlevel") => {
            ackee_engine::render::request_tier(Some("downlevel"));
            ackee_engine::render::request_backends(Some(wgpu::Backends::GL));
        }
        Some("webgpu") | Some("full") => {
            ackee_engine::render::request_tier(Some("full"));
            ackee_engine::render::request_backends(Some(wgpu::Backends::BROWSER_WEBGPU));
        }
        Some(other) => {
            ackee_engine::core::log::warn!(
                tier = other,
                "unknown ?tier= (expected webgpu or webgl2)"
            );
        }
        None => {}
    }
}

/// The game's saves, in IndexedDB. A browser that refuses it (a private window, blocked site
/// data) still plays the game; saves then last as long as the tab, and say so in the console.
async fn open_saves(game: &str) -> vfs::SharedSaveStore {
    match vfs::IndexedDbSaveStore::open(game).await {
        Ok(store) => Arc::new(store),
        Err(error) => {
            ackee_engine::core::log::warn!(
                %error,
                "saves stay in this tab: the browser would not open IndexedDB"
            );
            Arc::new(vfs::MemorySaveStore::new())
        }
    }
}

/// The canvas to draw on, created if the page has none.
fn canvas(id: &str) -> Result<web_sys::HtmlCanvasElement, String> {
    let document = web_sys::window()
        .and_then(|window| window.document())
        .ok_or("no document")?;
    if let Some(element) = document.get_element_by_id(id) {
        return element
            .dyn_into::<web_sys::HtmlCanvasElement>()
            .map_err(|_| format!("`#{id}` is not a <canvas>"));
    }
    let canvas: web_sys::HtmlCanvasElement = document
        .create_element("canvas")
        .map_err(|_| "cannot create a canvas".to_string())?
        .dyn_into()
        .map_err(|_| "cannot create a canvas".to_string())?;
    canvas.set_id(id);
    document
        .body()
        .ok_or("the page has no body")?
        .append_child(&canvas)
        .map_err(|_| "cannot add the canvas to the page".to_string())?;
    Ok(canvas)
}

/// The canvas's size in physical pixels: its CSS size times the display's scale, so a Retina
/// or scaled display draws at its own resolution instead of being blown up from a smaller one.
fn canvas_size(canvas: &web_sys::HtmlCanvasElement) -> (u32, u32) {
    let scale = web_sys::window().map_or(1.0, |window| window.device_pixel_ratio());
    let rect = canvas.get_bounding_client_rect();
    let width = if rect.width() > 0.0 {
        rect.width()
    } else {
        1280.0
    };
    let height = if rect.height() > 0.0 {
        rect.height()
    } else {
        720.0
    };
    (
        ((width * scale).round() as u32).max(1),
        ((height * scale).round() as u32).max(1),
    )
}

/// Captures the mouse when the canvas is clicked, which is the only moment a browser lets a
/// page ask. Escape gives it back, and the browser says so; the game sees the difference as
/// cursor movement that no longer stops at the edge of the canvas.
fn lock_pointer_on_click(canvas: &web_sys::HtmlCanvasElement) {
    let target = canvas.clone();
    let on_click = wasm_bindgen::prelude::Closure::<dyn FnMut()>::new(move || {
        target.request_pointer_lock();
    });
    if canvas
        .add_event_listener_with_callback("click", on_click.as_ref().unchecked_ref())
        .is_ok()
    {
        // The listener lives as long as the page does.
        on_click.forget();
    }
}

/// Follows a download in the page's loading element, until it finishes.
fn watch_progress(id: &str, progress: Arc<vfs::http::Progress>) {
    let id = id.to_owned();
    wasm_bindgen_futures::spawn_local(async move {
        while !progress.is_done() {
            let text = match progress.fraction() {
                Some(fraction) => format!("Loading… {}%", (fraction * 100.0).round() as u32),
                None => format!("Loading… {} KB", progress.received() / 1024),
            };
            set_text(&id, &text);
            next_frame().await;
        }
    });
}

/// Waits for the next animation frame, so progress updates are drawn.
async fn next_frame() {
    let (sender, receiver) = futures_channel::oneshot::channel();
    let sender = std::cell::RefCell::new(Some(sender));
    let callback = wasm_bindgen::prelude::Closure::<dyn FnMut()>::new(move || {
        if let Some(sender) = sender.borrow_mut().take() {
            let _ = sender.send(());
        }
    });
    if let Some(window) = web_sys::window() {
        let _ = window.request_animation_frame(callback.as_ref().unchecked_ref());
    }
    let _ = receiver.await;
    drop(callback);
}

fn set_text(id: &str, text: &str) {
    if let Some(element) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.get_element_by_id(id))
    {
        element.set_text_content(Some(text));
    }
}

fn hide_loading(id: &str) {
    if let Some(element) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.get_element_by_id(id))
        .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = element.style().set_property("display", "none");
    }
}

/// Shows why the game did not start, where the loading text was.
fn show_message(message: &str) {
    set_text("ackee-loading", message);
}
