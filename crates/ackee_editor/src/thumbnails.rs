//! Thumbnails for the content browser's texture tiles: decoded and scaled down on worker
//! threads, so a folder of large textures never stalls a frame, and uploaded as egui
//! textures when they arrive.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Instant, SystemTime};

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
    Ready(egui::TextureHandle),
    /// Not an image this build can read.
    Failed,
}

struct Entry {
    state: State,
    modified: Option<SystemTime>,
    checked: Instant,
}

type Decoded = (PathBuf, Option<SystemTime>, Option<egui::ColorImage>);

/// The thumbnails made so far, by file.
pub struct Thumbnails {
    entries: HashMap<PathBuf, Entry>,
    sender: Sender<Decoded>,
    receiver: Receiver<Decoded>,
    running: usize,
}

impl std::fmt::Debug for Thumbnails {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Thumbnails")
            .field("entries", &self.entries.len())
            .field("running", &self.running)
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
        }
    }
}

impl Thumbnails {
    /// The thumbnail for the image at `path`, if it is ready; asks for it otherwise. Call it
    /// every frame the tile is on screen.
    pub fn get(&mut self, ctx: &egui::Context, path: &Path) -> Option<egui::TextureHandle> {
        self.collect(ctx);
        let now = Instant::now();
        let entry = self.entries.entry(path.to_path_buf()).or_insert(Entry {
            state: State::Pending { started: false },
            modified: None,
            checked: now,
        });
        // A texture saved over is a thumbnail out of date.
        if now.duration_since(entry.checked).as_secs() >= RECHECK_SECONDS {
            entry.checked = now;
            let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
            if modified != entry.modified && !matches!(entry.state, State::Pending { .. }) {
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
            std::thread::spawn(move || {
                let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                let image = decode(&path);
                // The window may have closed while this was decoding.
                let _ = sender.send((path, modified, image));
                ctx.request_repaint();
            });
        }
        match &entry.state {
            State::Ready(texture) => Some(texture.clone()),
            _ => None,
        }
    }

    /// Uploads what the workers have finished.
    fn collect(&mut self, ctx: &egui::Context) {
        while let Ok((path, modified, image)) = self.receiver.try_recv() {
            self.running = self.running.saturating_sub(1);
            let state = match image {
                Some(image) => State::Ready(ctx.load_texture(
                    format!("thumbnail {}", path.display()),
                    image,
                    egui::TextureOptions::LINEAR,
                )),
                None => State::Failed,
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
