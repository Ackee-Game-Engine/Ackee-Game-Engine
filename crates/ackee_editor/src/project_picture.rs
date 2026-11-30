//! A project's picture for the Ackee Launcher (Phase 93h): `.ackee/thumbnail.png`, written
//! from the scene view as it is whenever a scene is saved.
//!
//! The launcher shows it on the project's card (a `thumbnail.png` the developer puts beside
//! `ackee.toml` wins over it). Reading the view back from the GPU has to happen on the
//! editor's thread; scaling it, encoding it and writing it do not, so a save waits for the
//! first and not for the rest.
//!
//! The same view gives the same file, byte for byte: the scaling and the encoder are fixed,
//! and nothing of the clock or the machine goes into the PNG.

use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

use ackee_engine::asset::ImageData;

/// Where the picture is kept, relative to the project.
pub const FILE: &str = ".ackee/thumbnail.png";

/// The picture's longest side, in pixels, at most. A card never shows more, and the
/// launcher scales anything larger down to this as it reads it.
pub const LONGEST_SIDE: u32 = 640;

/// The picture's size for a view of `width` by `height`: the same shape, no side longer than
/// [`LONGEST_SIDE`], and never scaled up.
pub fn fitted(width: u32, height: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= LONGEST_SIDE {
        return (width.max(1), height.max(1));
    }
    let scaled = |side: u32| {
        let exact = u64::from(side) * u64::from(LONGEST_SIDE);
        // Rounded to the nearest pixel, and never to none.
        (((exact + u64::from(longest) / 2) / u64::from(longest)) as u32).max(1)
    };
    (scaled(width), scaled(height))
}

/// The project's picture as a PNG: `view` scaled to fit, opaque, eight bits of red, green and
/// blue a pixel.
pub fn encode(view: &ImageData) -> Result<Vec<u8>, String> {
    let expected = view.width as usize * view.height as usize * 4;
    if view.width == 0 || view.height == 0 || view.rgba8.len() != expected {
        return Err("the scene view has no picture to keep".to_owned());
    }
    // What is behind the view does not show through a card: alpha is dropped.
    let rgb: Vec<u8> = view
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[r, g, b, _]| [r, g, b])
        .collect();
    let full = image::RgbImage::from_raw(view.width, view.height, rgb)
        .ok_or("the scene view has no picture to keep")?;
    let (width, height) = fitted(view.width, view.height);
    let small = if (width, height) == (view.width, view.height) {
        full
    } else {
        // A triangle filter over the whole of what each pixel covers: no shimmer from the
        // rows skipped, and arithmetic that is the same on every machine.
        image::imageops::resize(&full, width, height, image::imageops::FilterType::Triangle)
    };
    let mut png = Vec::new();
    image::DynamicImage::ImageRgb8(small)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("cannot encode the project's picture: {e}"))?;
    Ok(png)
}

/// Writes the project's picture for the project in `project_dir`. Returns the file.
///
/// Written beside its place and renamed into it, so the launcher, which may be reading the
/// old one at this moment, never reads half a file.
pub fn write(project_dir: &Path, view: &ImageData) -> Result<PathBuf, String> {
    let png = encode(view)?;
    let path = project_dir.join(FILE);
    let folder = path.parent().unwrap_or(project_dir);
    std::fs::create_dir_all(folder)
        .map_err(|e| format!("cannot create `{}`: {e}", folder.display()))?;
    let partial = folder.join(format!("thumbnail.{}.partial.png", std::process::id()));
    let written = std::fs::write(&partial, png)
        .and_then(|()| std::fs::rename(&partial, &path))
        .map_err(|e| format!("cannot write `{}`: {e}", path.display()));
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written.map(|()| path)
}

/// The picture being written for the last save, on a thread of its own.
#[derive(Debug, Default)]
pub struct PictureJob {
    writing: Option<JoinHandle<Result<PathBuf, String>>>,
}

impl PictureJob {
    /// Starts writing `view` as the picture of the project in `project_dir`. A picture still
    /// being written is finished first, so the last save's is the one that stays.
    pub fn start(&mut self, project_dir: PathBuf, view: ImageData) {
        self.finish();
        let spawned = std::thread::Builder::new()
            .name("project picture".to_owned())
            .spawn(move || write(&project_dir, &view));
        match spawned {
            Ok(writing) => self.writing = Some(writing),
            Err(error) => {
                ackee_engine::core::log::warn!(%error, "the project's picture was not written");
            }
        }
    }

    /// Waits for the picture being written, if one is. A failure is only logged: a project
    /// without a picture gets the launcher's placeholder, and a save never fails for it.
    /// Returns the file where one was written.
    pub fn finish(&mut self) -> Option<PathBuf> {
        let written = self.writing.take()?.join();
        match written {
            Ok(Ok(path)) => Some(path),
            Ok(Err(error)) => {
                ackee_engine::core::log::warn!(%error, "the project's picture was not written");
                None
            }
            Err(_) => {
                ackee_engine::core::log::warn!("the thread writing the project's picture panicked");
                None
            }
        }
    }
}

impl Drop for PictureJob {
    /// The editor closing right after a save still leaves a whole picture.
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A view with something in every pixel that a filter would smear.
    fn view(width: u32, height: u32) -> ImageData {
        let mut rgba8 = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                rgba8.extend([(x % 256) as u8, (y % 256) as u8, ((x ^ y) % 256) as u8, 7]);
            }
        }
        ImageData {
            width,
            height,
            rgba8,
        }
    }

    fn decoded(png: &[u8]) -> image::DynamicImage {
        image::load_from_memory_with_format(png, image::ImageFormat::Png).unwrap()
    }

    #[test]
    fn a_picture_keeps_its_shape_and_is_never_longer_than_the_limit() {
        assert_eq!(fitted(1920, 1080), (640, 360));
        assert_eq!(fitted(1080, 1920), (360, 640));
        assert_eq!(fitted(1281, 713), (640, 356));
        assert_eq!(fitted(3840, 2160), (640, 360));
        // Small views are kept as they are, not blown up.
        assert_eq!(fitted(640, 360), (640, 360));
        assert_eq!(fitted(320, 200), (320, 200));
        // A sliver still has a pixel across.
        assert_eq!(fitted(4000, 2), (640, 1));
        assert_eq!(fitted(0, 0), (1, 1));
    }

    #[test]
    fn the_picture_is_a_small_opaque_png() {
        let png = encode(&view(1600, 900)).unwrap();
        let picture = decoded(&png);
        assert_eq!((picture.width(), picture.height()), (640, 360));
        assert_eq!(picture.color(), image::ColorType::Rgb8, "alpha is dropped");
        // Whatever the view shows, 640 by 640 pixels of three bytes bound the file.
        assert!(png.len() < 640 * 640 * 3 + 64 * 1024, "{} bytes", png.len());

        let small = decoded(&encode(&view(200, 100)).unwrap());
        assert_eq!((small.width(), small.height()), (200, 100));
        assert_eq!(small.to_rgb8().get_pixel(3, 5).0, [3, 5, 3 ^ 5]);

        assert!(encode(&view(0, 0)).is_err());
        let short = ImageData {
            width: 4,
            height: 4,
            rgba8: vec![0; 5],
        };
        assert!(encode(&short).is_err());
    }

    #[test]
    fn the_same_view_gives_the_same_bytes() {
        let (first, second) = (encode(&view(1280, 720)), encode(&view(1280, 720)));
        assert_eq!(first, second);
        assert_ne!(first, encode(&view(1280, 721)));
    }

    #[test]
    fn a_job_writes_the_picture_and_leaves_nothing_else() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/ackee-test-scratch/editor-launcher/picture");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut job = PictureJob::default();
        assert_eq!(job.finish(), None, "nothing was being written");
        job.start(dir.clone(), view(800, 600));
        // A second save before the first picture is out: the second is the one that stays.
        job.start(dir.clone(), view(1000, 500));
        let path = job.finish().expect("written");
        assert_eq!(path, dir.join(FILE));
        let picture = decoded(&std::fs::read(&path).unwrap());
        assert_eq!((picture.width(), picture.height()), (640, 320));
        let left: Vec<_> = std::fs::read_dir(dir.join(".ackee"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["thumbnail.png"]);

        // Dropping a job waits for it.
        let mut job = PictureJob::default();
        job.start(dir.clone(), view(64, 64));
        drop(job);
        let picture = decoded(&std::fs::read(&path).unwrap());
        assert_eq!((picture.width(), picture.height()), (64, 64));
    }
}
