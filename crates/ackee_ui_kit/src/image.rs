//! A picture as RGBA bytes: what a PNG decodes to, what an egui texture is made from, and what
//! [`crate::shell::render_offscreen`] returns.

use std::path::Path;

/// The window icon, as `docs/branding/export_logo.py` writes it.
const WINDOW_ICON: &[u8] = include_bytes!("../icons/window-icon-64.png");

/// Eight-bit RGBA, row by row from the top, not premultiplied.
#[derive(Clone, PartialEq, Eq)]
pub struct Image {
    /// Width and height in pixels.
    pub size: [u32; 2],
    /// `size[0] * size[1] * 4` bytes.
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Image")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl Image {
    /// Decodes a PNG of any color type and depth.
    pub fn from_png(bytes: &[u8]) -> Result<Self, String> {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        // Palettes and low depths expanded, 16 bits narrowed: what is left is 8-bit grey or
        // color, with or without alpha.
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
        let size = reader
            .output_buffer_size()
            .ok_or("the picture is too large to decode")?;
        let mut pixels = vec![0; size];
        let frame = reader.next_frame(&mut pixels).map_err(|e| e.to_string())?;
        pixels.truncate(frame.buffer_size());
        let rgba = match frame.color_type {
            png::ColorType::Rgba => pixels,
            png::ColorType::Rgb => {
                let (pixels, _) = pixels.as_chunks::<3>();
                pixels
                    .iter()
                    .flat_map(|&[r, g, b]| [r, g, b, 255])
                    .collect()
            }
            png::ColorType::Grayscale => pixels.iter().flat_map(|&v| [v, v, v, 255]).collect(),
            png::ColorType::GrayscaleAlpha => {
                let (pixels, _) = pixels.as_chunks::<2>();
                pixels.iter().flat_map(|&[v, a]| [v, v, v, a]).collect()
            }
            png::ColorType::Indexed => return Err("the picture's palette was not expanded".into()),
        };
        Ok(Self {
            size: [frame.width, frame.height],
            rgba,
        })
    }

    /// Reads and decodes a PNG file.
    pub fn load_png(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::from_png(&bytes).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Encodes the picture as a PNG.
    pub fn to_png(&self) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, self.size[0], self.size[1]);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer
            .write_image_data(&self.rgba)
            .map_err(|e| e.to_string())?;
        writer.finish().map_err(|e| e.to_string())?;
        Ok(bytes)
    }

    /// Writes the picture as a PNG file.
    pub fn save_png(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref();
        std::fs::write(path, self.to_png()?).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The pixel at `x`, `y`, counted from the top left.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let at = (y as usize * self.size[0] as usize + x as usize) * 4;
        [
            self.rgba[at],
            self.rgba[at + 1],
            self.rgba[at + 2],
            self.rgba[at + 3],
        ]
    }

    /// The picture as egui takes one.
    pub fn to_egui(&self) -> egui::ColorImage {
        egui::ColorImage::from_rgba_unmultiplied(
            [self.size[0] as usize, self.size[1] as usize],
            &self.rgba,
        )
    }

    /// The picture as a texture `context` can draw (`ui.image(&texture)`), smoothed when it is
    /// scaled. The texture lives as long as the handle does. `name` is for debugging.
    pub fn texture(&self, context: &egui::Context, name: &str) -> egui::TextureHandle {
        context.load_texture(name, self.to_egui(), egui::TextureOptions::LINEAR)
    }
}

/// The Ackee mark on its seed-black tile, 64 pixels a side: the icon of a window's title bar
/// and of its taskbar button. `None` if the embedded file does not decode, since a window
/// without an icon still works.
pub fn window_icon() -> Option<Image> {
    Image::from_png(WINDOW_ICON).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_icon_decodes() {
        let icon = window_icon().expect("icons/window-icon-64.png did not decode");
        assert_eq!(icon.size, [64, 64]);
        assert_eq!(icon.rgba.len(), 64 * 64 * 4);
        // The tile is opaque in the middle, where the seed is.
        assert_eq!(icon.pixel(32, 40)[3], 255);
    }

    #[test]
    fn a_picture_survives_png() {
        let image = Image {
            size: [3, 2],
            rgba: (0..24).map(|v| v * 10).collect(),
        };
        let decoded = Image::from_png(&image.to_png().unwrap()).unwrap();
        assert_eq!(decoded, image);
        assert_eq!(decoded.pixel(2, 1), [200, 210, 220, 230]);
    }

    #[test]
    fn grey_and_opaque_pictures_become_rgba() {
        for (color, bytes, expected) in [
            (png::ColorType::Grayscale, vec![7u8], [7, 7, 7, 255]),
            (png::ColorType::GrayscaleAlpha, vec![7, 9], [7, 7, 7, 9]),
            (png::ColorType::Rgb, vec![1, 2, 3], [1, 2, 3, 255]),
        ] {
            let mut file = Vec::new();
            let mut encoder = png::Encoder::new(&mut file, 1, 1);
            encoder.set_color(color);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&bytes).unwrap();
            writer.finish().unwrap();
            let image = Image::from_png(&file).unwrap();
            assert_eq!(image.pixel(0, 0), expected, "{color:?}");
        }
    }

    #[test]
    fn a_broken_file_is_an_error_not_a_panic() {
        assert!(Image::from_png(b"not a png").is_err());
    }
}
