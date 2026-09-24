//! Thumbnails for the content browser's tiles.
//!
//! Textures are decoded and scaled down on worker threads, so a folder of large textures never
//! stalls a frame, and uploaded as egui textures when they arrive.
//!
//! Models and materials (Phase 24) are drawn: offscreen, by the material editor's preview
//! renderer, one at a time and read back from the GPU without waiting for it. That work has to
//! happen on the main thread, so it is budgeted: one thumbnail in flight, started after the
//! scene has rendered. What it makes is kept on disk under the project's
//! `.ackee/thumbnails`, named for a hash of the file's bytes, so a model is drawn once, not
//! once per session, and a changed file is a new name and a new drawing. Hashing and reading
//! that cache are the worker's part.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Instant, SystemTime};

use ackee_editor_core::Editor;
use ackee_editor_core::material_editor::{ThumbnailRenderer, thumbnail_key};

/// The longer side of a thumbnail, in pixels: twice the tile's, for sharp high-DPI tiles.
const SIZE: u32 = 176;
/// Decodes in flight at once. More would only queue behind the disk.
const WORKERS: usize = 3;
/// How often a shown file is checked for having changed on disk.
const RECHECK_SECONDS: u64 = 2;

enum State {
    /// Waiting for a worker, or being decoded by one.
    Pending {
        started: bool,
    },
    /// A model or a material that has to be drawn: waiting its turn on the GPU, cached
    /// afterwards under `key`.
    Render {
        key: String,
    },
    Ready(egui::TextureHandle),
    /// Not an image this build can read.
    Failed,
}

struct Entry {
    state: State,
    modified: Option<SystemTime>,
    checked: Instant,
}

/// What a worker found: a picture, a model or material to draw (and the key to keep it
/// under), or nothing.
enum Found {
    Image(egui::ColorImage),
    Render(String),
    Nothing,
}

type Decoded = (PathBuf, Option<SystemTime>, Found);

/// The thumbnails made so far, by file.
pub struct Thumbnails {
    entries: HashMap<PathBuf, Entry>,
    sender: Sender<Decoded>,
    receiver: Receiver<Decoded>,
    running: usize,
    /// Models and materials waiting for the GPU, oldest first.
    queue: VecDeque<PathBuf>,
    renderer: Option<ThumbnailRenderer>,
    /// Where drawn thumbnails are kept, and whether a renderer could be made at all.
    cache: Option<PathBuf>,
    no_gpu: bool,
    ctx: Option<egui::Context>,
}

impl std::fmt::Debug for Thumbnails {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Thumbnails")
            .field("entries", &self.entries.len())
            .field("running", &self.running)
            .field("queue", &self.queue.len())
            .finish()
    }
}

impl Default for Thumbnails {
    fn default() -> Self {
        let (sender, receiver) = channel();
        Self {
            entries: HashMap::new(),
            sender,
            receiver,
            running: 0,
            queue: VecDeque::new(),
            renderer: None,
            cache: None,
            no_gpu: false,
            ctx: None,
        }
    }
}

impl Thumbnails {
    /// The thumbnail for the image at `path`, if it is ready; asks for it otherwise. Call it
    /// every frame the tile is on screen.
    pub fn get(&mut self, ctx: &egui::Context, path: &Path) -> Option<egui::TextureHandle> {
        self.request(ctx, path, false)
    }

    /// The thumbnail of a model or a material, drawn offscreen, if it is ready; asks for it
    /// otherwise. `None` for good without a GPU.
    pub fn get_rendered(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
    ) -> Option<egui::TextureHandle> {
        if self.no_gpu {
            return None;
        }
        self.request(ctx, path, true)
    }

    fn request(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
        rendered: bool,
    ) -> Option<egui::TextureHandle> {
        self.ctx.get_or_insert_with(|| ctx.clone());
        self.collect(ctx);
        let now = Instant::now();
        let entry = self.entries.entry(path.to_path_buf()).or_insert(Entry {
            state: State::Pending { started: false },
            modified: None,
            checked: now,
        });
        // A file saved over is a thumbnail out of date.
        if now.duration_since(entry.checked).as_secs() >= RECHECK_SECONDS {
            entry.checked = now;
            let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
            if modified != entry.modified && matches!(entry.state, State::Ready(_) | State::Failed)
            {
                entry.state = State::Pending { started: false };
            }
        }
        if let State::Pending { started } = &mut entry.state
            && !*started
            && self.running < WORKERS
        {
            *started = true;
            self.running += 1;
            let (sender, path, ctx) = (self.sender.clone(), path.to_path_buf(), ctx.clone());
            let cache = self.cache.clone();
            std::thread::spawn(move || {
                let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                let found = match rendered {
                    true => cached(&path, cache.as_deref()),
                    false => decode(&path).map_or(Found::Nothing, Found::Image),
                };
                // The window may have closed while this was working.
                let _ = sender.send((path, modified, found));
                ctx.request_repaint();
            });
        }
        match &entry.state {
            State::Ready(texture) => Some(texture.clone()),
            _ => None,
        }
    }

    /// Uploads what the workers have finished, and queues what has to be drawn.
    fn collect(&mut self, ctx: &egui::Context) {
        while let Ok((path, modified, found)) = self.receiver.try_recv() {
            self.running = self.running.saturating_sub(1);
            let state = match found {
                Found::Image(image) => State::Ready(upload(ctx, &path, image)),
                Found::Render(key) => {
                    if !self.queue.contains(&path) {
                        self.queue.push_back(path.clone());
                    }
                    State::Render { key }
                }
                Found::Nothing => State::Failed,
            };
            self.entries.insert(
                path,
                Entry {
                    state,
                    modified,
                    checked: Instant::now(),
                },
            );
        }
    }

    /// Takes a finished drawing off the GPU and starts the next: at most one in flight, so
    /// the frame pays for one small render at a time. The editor calls this after rendering
    /// the scene.
    pub fn render_next(&mut self, editor: &Editor) {
        if self.no_gpu {
            return;
        }
        self.cache.get_or_insert_with(|| editor.thumbnail_dir());
        if let Some(renderer) = &mut self.renderer
            && let Some((path, result)) = renderer.poll()
        {
            let texture = match result {
                Ok(image) => {
                    let key = match self.entries.get(&path).map(|e| &e.state) {
                        Some(State::Render { key }) => Some(key.clone()),
                        _ => None,
                    };
                    if let (Some(key), Some(dir)) = (key, &self.cache) {
                        save(dir, &key, &image);
                    }
                    self.ctx.as_ref().map(|ctx| {
                        upload(
                            ctx,
                            &path,
                            egui::ColorImage::from_rgba_unmultiplied(
                                [image.width as usize, image.height as usize],
                                &image.rgba8,
                            ),
                        )
                    })
                }
                Err(error) => {
                    ackee_engine::core::log::warn!(%error, path = %path.display(), "cannot draw a thumbnail");
                    None
                }
            };
            if let Some(entry) = self.entries.get_mut(&path) {
                entry.state = texture.map_or(State::Failed, State::Ready);
            }
        }
        let busy = self.renderer.as_ref().is_some_and(ThumbnailRenderer::busy);
        if busy || self.queue.is_empty() {
            return;
        }
        if self.renderer.is_none() {
            match editor.thumbnail_renderer() {
                Some(renderer) => self.renderer = Some(renderer),
                None => {
                    self.no_gpu = true;
                    return;
                }
            }
        }
        let renderer = self.renderer.as_mut().expect("made above");
        while let Some(path) = self.queue.pop_front() {
            match renderer.start(&path) {
                Ok(()) => {
                    if let Some(ctx) = &self.ctx {
                        ctx.request_repaint();
                    }
                    return;
                }
                Err(error) => {
                    ackee_engine::core::log::warn!(%error, path = %path.display(), "cannot draw a thumbnail");
                    if let Some(entry) = self.entries.get_mut(&path) {
                        entry.state = State::Failed;
                    }
                }
            }
        }
    }
}

fn upload(ctx: &egui::Context, path: &Path, image: egui::ColorImage) -> egui::TextureHandle {
    ctx.load_texture(
        format!("thumbnail {}", path.display()),
        image,
        egui::TextureOptions::LINEAR,
    )
}

/// Reads an image and scales it to fit a thumbnail, keeping its shape.
fn decode(path: &Path) -> Option<egui::ColorImage> {
    let image = image::open(path).ok()?.thumbnail(SIZE, SIZE).into_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(
        size,
        image.as_raw(),
    ))
}

/// A drawn thumbnail from the cache, or the key to draw one under.
fn cached(path: &Path, cache: Option<&Path>) -> Found {
    let Some(key) = thumbnail_key(path) else {
        return Found::Nothing;
    };
    if let Some(dir) = cache
        && let Some(image) = decode(&dir.join(format!("{key}.png")))
    {
        return Found::Image(image);
    }
    Found::Render(key)
}

/// Keeps a drawn thumbnail for the next session. A cache that cannot be written only means
/// drawing it again next time.
fn save(dir: &Path, key: &str, image: &ackee_engine::asset::ImageData) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    // Written beside and renamed into place, so another editor on the same project never
    // reads half a file.
    let partial = dir.join(format!("{key}.{}.partial.png", std::process::id()));
    let saved = image
        .save_png(&partial)
        .map_err(|e| e.to_string())
        .and_then(|()| {
            std::fs::rename(&partial, dir.join(format!("{key}.png"))).map_err(|e| e.to_string())
        });
    if let Err(error) = saved {
        let _ = std::fs::remove_file(&partial);
        ackee_engine::core::log::warn!(%error, "cannot keep a thumbnail");
    }
}
