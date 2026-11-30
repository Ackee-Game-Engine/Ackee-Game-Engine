//! Pictures for the cards: a project's thumbnail, a template's preview, a sample's picture.
//!
//! A PNG is read and decoded on a thread of its own and becomes a texture when it arrives, so
//! a page with many pictures draws at once and fills in. A picture is asked for only when its
//! card is drawn, which is how a list of hundreds of projects decodes a screenful.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::time::SystemTime;

use ackee_ui_kit::Image;

enum Thumb {
    Loading,
    Ready(egui::TextureHandle),
    /// It could not be read or is not a PNG: the card draws its placeholder.
    Failed,
}

/// A picture file as it was when it was read: a thumbnail the editor saves again is another.
type Key = (PathBuf, Option<SystemTime>);

/// The pictures decoded so far, and those on their way.
pub struct Thumbs {
    known: HashMap<Key, Thumb>,
    arrived: Receiver<(Key, Option<Image>)>,
    sender: Sender<(Key, Option<Image>)>,
}

impl std::fmt::Debug for Thumbs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Thumbs")
            .field("known", &self.known.len())
            .finish_non_exhaustive()
    }
}

impl Default for Thumbs {
    fn default() -> Self {
        let (sender, arrived) = std::sync::mpsc::channel();
        Self {
            known: HashMap::new(),
            arrived,
            sender,
        }
    }
}

/// Pictures wider or taller than this are scaled down before they become textures: a card
/// never shows more, and a 4K screenshot would otherwise cost 33 MB of video memory a card.
const LONGEST_SIDE: u32 = 640;

impl Thumbs {
    /// Turns the pictures that have arrived into textures. Called once a frame.
    pub fn poll(&mut self, context: &egui::Context) {
        while let Ok((key, image)) = self.arrived.try_recv() {
            let thumb = match image {
                Some(image) => {
                    let name = key.0.to_string_lossy().into_owned();
                    Thumb::Ready(image.texture(context, &name))
                }
                None => Thumb::Failed,
            };
            self.known.insert(key, thumb);
        }
    }

    /// The texture for the picture at `path`, once it is ready. The first call starts reading
    /// it; the window is woken when it is there.
    pub fn get(&mut self, context: &egui::Context, path: &Path) -> Option<egui::TextureHandle> {
        let modified = std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok();
        let key = (path.to_path_buf(), modified);
        match self.known.get(&key) {
            Some(Thumb::Ready(texture)) => return Some(texture.clone()),
            Some(Thumb::Loading | Thumb::Failed) => return None,
            None => {}
        }
        self.known.insert(key.clone(), Thumb::Loading);
        let (sender, context) = (self.sender.clone(), context.clone());
        std::thread::spawn(move || {
            let image = Image::load_png(&key.0).ok().map(shrink);
            if sender.send((key, image)).is_ok() {
                context.request_repaint();
            }
        });
        None
    }

    /// Forgets every picture of files that are gone or have changed, so their textures are
    /// freed. Called when the lists are read again.
    pub fn forget_stale(&mut self) {
        self.known.retain(|(path, modified), _| {
            std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .ok()
                == *modified
                && modified.is_some()
        });
    }
}

/// `image` no larger than [`LONGEST_SIDE`] on its longest side, by taking every nth pixel: a
/// card is small, and this runs on the worker thread for every picture.
fn shrink(image: Image) -> Image {
    let longest = image.size[0].max(image.size[1]);
    if longest <= LONGEST_SIDE {
        return image;
    }
    let step = longest.div_ceil(LONGEST_SIDE) as usize;
    let (width, height) = (image.size[0] as usize, image.size[1] as usize);
    let (new_width, new_height) = (width.div_ceil(step), height.div_ceil(step));
    let mut rgba = Vec::with_capacity(new_width * new_height * 4);
    for y in (0..height).step_by(step) {
        for x in (0..width).step_by(step) {
            let at = (y * width + x) * 4;
            rgba.extend_from_slice(&image.rgba[at..at + 4]);
        }
    }
    Image {
        size: [new_width as u32, new_height as u32],
        rgba,
    }
}

/// The part of a texture of `texture_size` to show in a box of `box_size` so that the box is
/// covered and nothing is stretched: the middle of the picture, cropped to the box's shape.
pub fn cover_uv(texture_size: egui::Vec2, box_size: egui::Vec2) -> egui::Rect {
    let whole = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    if texture_size.x <= 0.0 || texture_size.y <= 0.0 || box_size.x <= 0.0 || box_size.y <= 0.0 {
        return whole;
    }
    let (picture, wanted) = (texture_size.x / texture_size.y, box_size.x / box_size.y);
    if picture > wanted {
        // Wider than the box: lose the sides.
        let shown = wanted / picture;
        egui::Rect::from_min_max(
            egui::pos2(0.5 - shown / 2.0, 0.0),
            egui::pos2(0.5 + shown / 2.0, 1.0),
        )
    } else {
        let shown = picture / wanted;
        egui::Rect::from_min_max(
            egui::pos2(0.0, 0.5 - shown / 2.0),
            egui::pos2(1.0, 0.5 + shown / 2.0),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_picture_is_shrunk_and_a_small_one_is_not() {
        let small = Image {
            size: [320, 180],
            rgba: vec![7; 320 * 180 * 4],
        };
        assert_eq!(shrink(small.clone()), small);

        let mut rgba = vec![0u8; 2560 * 1440 * 4];
        // Mark the first pixel of the second sampled column, to see that pixels are taken whole.
        let step = 4;
        rgba[step * 4..step * 4 + 4].copy_from_slice(&[1, 2, 3, 4]);
        let large = shrink(Image {
            size: [2560, 1440],
            rgba,
        });
        assert_eq!(large.size, [640, 360]);
        assert_eq!(large.rgba.len(), 640 * 360 * 4);
        assert_eq!(large.rgba[4..8], [1, 2, 3, 4]);
    }

    #[test]
    fn a_picture_covers_its_box_without_stretching() {
        let whole = cover_uv(egui::vec2(160.0, 90.0), egui::vec2(320.0, 180.0));
        assert_eq!(whole.min, egui::pos2(0.0, 0.0));
        assert_eq!(whole.max, egui::pos2(1.0, 1.0));
        // A square picture in a 2:1 box shows its middle half, top to bottom.
        let square = cover_uv(egui::vec2(100.0, 100.0), egui::vec2(200.0, 100.0));
        assert_eq!((square.min.x, square.max.x), (0.0, 1.0));
        assert!((square.min.y - 0.25).abs() < 1e-6 && (square.max.y - 0.75).abs() < 1e-6);
        // A wide picture in a square box loses its sides.
        let wide = cover_uv(egui::vec2(400.0, 100.0), egui::vec2(100.0, 100.0));
        assert!((wide.min.x - 0.375).abs() < 1e-6 && (wide.max.x - 0.625).abs() < 1e-6);
        assert_eq!((wide.min.y, wide.max.y), (0.0, 1.0));
    }
}
