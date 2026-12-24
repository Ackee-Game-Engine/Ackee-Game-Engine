//! The startup splash (`[window] splash`): a picture and a progress bar on the window while
//! the renderer builds its pipelines.
//!
//! Building every pipeline is most of a cold start, and on a slow GPU, or the first start after
//! a driver update has emptied the pipeline cache, it takes seconds. A window that shows nothing
//! for that long looks hung. The splash is drawn on the CPU and copied into the swapchain
//! image, so it needs no pipeline of its own. The window shows it from the moment the device is
//! up, and it is presented again as each group of pipelines is built. It stays on screen,
//! because nothing else is presented, until the game's first frame replaces it.
//!
//! The layout is fixed, so a game can draw the same picture over its first frames and carry
//! the bar on while it loads (see [`StartupSplash::progress_end`]). It is written in fractions
//! of the window:
//!
//! - the background colour covers the window;
//! - the image keeps its aspect and is as large as fits in 60% of the window's width and 50%
//!   of its height, centred at half the width and [`IMAGE_CENTRE_Y`] of the height;
//! - the bar is [`BAR_WIDTH`] of the width and [`BAR_HEIGHT`] of the height, centred across,
//!   with its top at [`BAR_TOP`] of the height. The track is drawn in full and the fill from
//!   its left edge;
//! - the text, a line saying what is happening, is [`TEXT_SIZE`] of the height tall, centred
//!   across, with its baseline [`TEXT_ABOVE_BAR`] of the height above the bar's top.
//!
//! Only 8-bit surface formats take the picture: an HDR surface (16-bit float or 10-bit) shows
//! the background alone, cleared by a render pass with no pipeline either.

use crate::graph::BeginPass as _;
use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use ackee_asset::ImageData;

/// Where the image's centre is, as a fraction of the window's height.
pub const IMAGE_CENTRE_Y: f32 = 0.44;
/// The largest share of the window's width the image may take.
pub const IMAGE_MAX_WIDTH: f32 = 0.6;
/// The largest share of the window's height the image may take.
pub const IMAGE_MAX_HEIGHT: f32 = 0.5;
/// The bar's width, as a fraction of the window's width.
pub const BAR_WIDTH: f32 = 0.36;
/// The bar's height, as a fraction of the window's height.
pub const BAR_HEIGHT: f32 = 0.012;
/// Where the bar's top edge is, as a fraction of the window's height.
pub const BAR_TOP: f32 = 0.8;
/// The text's size (its font's em), as a fraction of the window's height.
pub const TEXT_SIZE: f32 = 0.032;
/// How far above the bar's top the text's baseline sits, as a fraction of the window's height.
pub const TEXT_ABOVE_BAR: f32 = 0.022;

/// What the window shows while the renderer builds.
#[derive(Debug, Clone, PartialEq)]
pub struct StartupSplash {
    /// The picture, or `None` for the background and the bar alone.
    pub image: Option<ImageData>,
    /// The window's colour behind everything, in sRGB.
    pub background: [u8; 3],
    /// The bar's empty track, in sRGB.
    pub track: [u8; 3],
    /// The bar's filled part, in sRGB.
    pub fill: [u8; 3],
    /// How far along the bar the renderer's build takes it, from 0 to 1. A game that keeps
    /// loading after its first frame draws the same splash and fills the rest of the bar
    /// itself; one that does not leaves this at 1.
    pub progress_end: f32,
    /// The line above the bar, already in the player's language; `None` for none.
    pub text: Option<String>,
    /// The text's colour, in sRGB.
    pub text_color: [u8; 3],
    /// TrueType or OpenType files the text is drawn in: each character in the first that has
    /// it, so a fallback after the game's own font covers the scripts it lacks.
    pub fonts: Vec<Vec<u8>>,
}

impl Default for StartupSplash {
    fn default() -> Self {
        Self {
            image: None,
            background: [0, 0, 0],
            track: [48, 48, 48],
            fill: [230, 230, 230],
            progress_end: 1.0,
            text: None,
            text_color: [230, 230, 230],
            fonts: Vec::new(),
        }
    }
}

static SPLASH: Mutex<Option<StartupSplash>> = Mutex::new(None);

/// What windowed renderers created from now on show while they build; `None` for nothing (the
/// default). Offscreen renderers never show it.
pub fn set_startup_splash(splash: Option<StartupSplash>) {
    *SPLASH.lock().unwrap_or_else(|e| e.into_inner()) = splash;
}

fn startup_splash() -> Option<StartupSplash> {
    SPLASH.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// A rectangle in pixels: left, top, width, height.
type PixelRect = (u32, u32, u32, u32);

/// Where the image goes in a `width` by `height` window, for an image of `image` pixels.
pub fn image_rect(width: u32, height: u32, image: (u32, u32)) -> PixelRect {
    let (w, h) = (width as f32, height as f32);
    let (iw, ih) = (image.0.max(1) as f32, image.1.max(1) as f32);
    let scale = (IMAGE_MAX_WIDTH * w / iw).min(IMAGE_MAX_HEIGHT * h / ih);
    let (dw, dh) = ((iw * scale).round().max(1.0), (ih * scale).round().max(1.0));
    let left = ((w - dw) / 2.0).round().max(0.0);
    let top = (IMAGE_CENTRE_Y * h - dh / 2.0).round().max(0.0);
    (left as u32, top as u32, dw as u32, dh as u32)
}

/// Where the bar's track goes in a `width` by `height` window.
pub fn bar_rect(width: u32, height: u32) -> PixelRect {
    let (w, h) = (width as f32, height as f32);
    let bw = (BAR_WIDTH * w).round().max(1.0);
    let bh = (BAR_HEIGHT * h).round().max(2.0);
    let left = ((w - bw) / 2.0).round();
    let top = (BAR_TOP * h).round();
    (left as u32, top as u32, bw as u32, bh as u32)
}

/// The splash composed at `width` by `height` in sRGB RGBA8, the bar filled to `progress` (0
/// to 1): what the window shows, before any swizzle for its format.
pub fn compose(splash: &StartupSplash, width: u32, height: u32, progress: f32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for _ in 0..width as usize * height as usize {
        pixels.extend_from_slice(&[
            splash.background[0],
            splash.background[1],
            splash.background[2],
            255,
        ]);
    }
    if let Some(image) = splash
        .image
        .as_ref()
        .filter(|i| i.width > 0 && i.height > 0)
    {
        draw_image(&mut pixels, width, height, image);
    }
    if let Some(text) = splash.text.as_deref().filter(|t| !t.trim().is_empty()) {
        draw_text(&mut pixels, width, height, splash, text);
    }
    let (bx, by, bw, bh) = bar_rect(width, height);
    fill_rect(&mut pixels, width, height, (bx, by, bw, bh), splash.track);
    let filled = (bw as f32 * progress.clamp(0.0, 1.0)).round() as u32;
    fill_rect(
        &mut pixels,
        width,
        height,
        (bx, by, filled, bh),
        splash.fill,
    );
    pixels
}

fn fill_rect(pixels: &mut [u8], width: u32, height: u32, rect: PixelRect, color: [u8; 3]) {
    let (x0, y0, w, h) = rect;
    for y in y0..(y0 + h).min(height) {
        for x in x0..(x0 + w).min(width) {
            let i = (y as usize * width as usize + x as usize) * 4;
            pixels[i..i + 3].copy_from_slice(&color);
        }
    }
}

/// Draws the line of text above the bar, centred, each character in the first font that has
/// it. Fonts that do not parse are skipped; with none, nothing is drawn.
fn draw_text(pixels: &mut [u8], width: u32, height: u32, splash: &StartupSplash, text: &str) {
    let fonts: Vec<fontdue::Font> = splash
        .fonts
        .iter()
        .filter_map(|bytes| {
            fontdue::Font::from_bytes(bytes.as_slice(), fontdue::FontSettings::default())
                .inspect_err(|error| tracing::warn!(%error, "a splash font does not parse"))
                .ok()
        })
        .collect();
    let Some(first) = fonts.first() else {
        return;
    };
    let px = (TEXT_SIZE * height as f32).max(8.0);
    let font_for = |c: char| {
        fonts
            .iter()
            .find(|font| font.lookup_glyph_index(c) != 0)
            .unwrap_or(first)
    };
    let glyphs: Vec<(fontdue::Metrics, Vec<u8>)> =
        text.chars().map(|c| font_for(c).rasterize(c, px)).collect();
    let advance: f32 = glyphs.iter().map(|(m, _)| m.advance_width).sum();
    let mut pen = (width as f32 - advance) / 2.0;
    let (_, bar_top, _, _) = bar_rect(width, height);
    let baseline = bar_top as f32 - TEXT_ABOVE_BAR * height as f32;
    for (metrics, coverage) in &glyphs {
        let left = (pen + metrics.xmin as f32).round() as i64;
        let top = (baseline - metrics.height as f32 - metrics.ymin as f32).round() as i64;
        for gy in 0..metrics.height {
            for gx in 0..metrics.width {
                let (x, y) = (left + gx as i64, top + gy as i64);
                if x < 0 || y < 0 || x >= i64::from(width) || y >= i64::from(height) {
                    continue;
                }
                let alpha = f32::from(coverage[gy * metrics.width + gx]) / 255.0;
                let i = (y as usize * width as usize + x as usize) * 4;
                for k in 0..3 {
                    let under = f32::from(pixels[i + k]);
                    let over = f32::from(splash.text_color[k]);
                    pixels[i + k] = (under + (over - under) * alpha).round() as u8;
                }
            }
        }
        pen += metrics.advance_width;
    }
}

/// Draws `image` into its place, scaled bilinearly and blended over what is there by its alpha.
fn draw_image(pixels: &mut [u8], width: u32, height: u32, image: &ImageData) {
    let (x0, y0, dw, dh) = image_rect(width, height, (image.width, image.height));
    let sx = image.width as f32 / dw as f32;
    let sy = image.height as f32 / dh as f32;
    let texel = |x: u32, y: u32| -> [f32; 4] {
        let p = image.pixel(x.min(image.width - 1), y.min(image.height - 1));
        [
            f32::from(p[0]),
            f32::from(p[1]),
            f32::from(p[2]),
            f32::from(p[3]),
        ]
    };
    for y in 0..dh {
        let py = y0 + y;
        if py >= height {
            break;
        }
        let fy = ((y as f32 + 0.5) * sy - 0.5).max(0.0);
        let (iy, ty) = (fy.floor() as u32, fy.fract());
        for x in 0..dw {
            let px = x0 + x;
            if px >= width {
                break;
            }
            let fx = ((x as f32 + 0.5) * sx - 0.5).max(0.0);
            let (ix, tx) = (fx.floor() as u32, fx.fract());
            let (a, b) = (texel(ix, iy), texel(ix + 1, iy));
            let (c, d) = (texel(ix, iy + 1), texel(ix + 1, iy + 1));
            let mut s = [0.0f32; 4];
            for k in 0..4 {
                let top = a[k] + (b[k] - a[k]) * tx;
                let bottom = c[k] + (d[k] - c[k]) * tx;
                s[k] = top + (bottom - top) * ty;
            }
            let alpha = s[3] / 255.0;
            let i = (py as usize * width as usize + px as usize) * 4;
            for k in 0..3 {
                let under = f32::from(pixels[i + k]);
                pixels[i + k] = (under + (s[k] - under) * alpha).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// The splash on one window while its renderer builds.
struct Showing {
    splash: StartupSplash,
    surface: Arc<wgpu::Surface<'static>>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    /// The picture composed once, at the window's size, without the bar's fill.
    base: Vec<u8>,
    /// The progress last presented, so the bar never goes back.
    shown: f32,
}

thread_local! {
    /// The splash showing on this thread: the renderer builds on the thread that made its
    /// window's surface, so the build's [`progress`] calls find it here.
    static SHOWING: RefCell<Option<Showing>> = const { RefCell::new(None) };
}

/// Whether the splash, if one is set, can write into a surface configured as `config` would
/// be: the surface takes copies, and its format is one the picture is composed in.
fn takes_picture(format: wgpu::TextureFormat) -> bool {
    use wgpu::TextureFormat as F;
    matches!(
        format,
        F::Rgba8Unorm | F::Rgba8UnormSrgb | F::Bgra8Unorm | F::Bgra8UnormSrgb
    )
}

/// Adds what the splash needs to a window's surface configuration before it is configured:
/// copies into the swapchain image, where the surface allows them. Nothing without a splash.
pub(crate) fn prepare(config: &mut wgpu::SurfaceConfiguration, caps: &wgpu::SurfaceCapabilities) {
    if startup_splash().is_some() && caps.usages.contains(wgpu::TextureUsages::COPY_DST) {
        config.usage |= wgpu::TextureUsages::COPY_DST;
    }
}

/// Starts showing the splash, if one is set, on a surface just configured as `config`, and
/// presents it at no progress.
pub(crate) fn begin(
    surface: &Arc<wgpu::Surface<'static>>,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    config: &wgpu::SurfaceConfiguration,
) {
    let Some(splash) = startup_splash() else {
        return;
    };
    let picture =
        takes_picture(config.format) && config.usage.contains(wgpu::TextureUsages::COPY_DST);
    let base = match picture {
        true => compose(&splash, config.width, config.height, 0.0),
        false => Vec::new(),
    };
    SHOWING.with_borrow_mut(|showing| {
        *showing = Some(Showing {
            splash,
            surface: Arc::clone(surface),
            device: device.clone(),
            queue: queue.clone(),
            config: config.clone(),
            base,
            shown: -1.0,
        });
    });
    progress(0.0);
}

/// Presents the splash with the renderer's build `done` of the way through (0 to 1); nothing
/// where no splash is showing on this thread.
pub(crate) fn progress(done: f32) {
    SHOWING.with_borrow_mut(|showing| {
        let Some(showing) = showing else {
            return;
        };
        let at = done.clamp(0.0, 1.0) * showing.splash.progress_end.clamp(0.0, 1.0);
        if at <= showing.shown {
            return;
        }
        showing.shown = at;
        showing.present(at);
    });
}

/// Stops showing the splash; what was presented last stays on the window until the next frame.
pub(crate) fn end() {
    progress(1.0);
    SHOWING.with_borrow_mut(Option::take);
}

impl Showing {
    fn present(&self, at: f32) {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            _ => {
                tracing::debug!("the startup splash has no swapchain image");
                return;
            }
        };
        let (width, height) = (frame.texture.width(), frame.texture.height());
        if self.base.is_empty() || (width, height) != (self.config.width, self.config.height) {
            self.clear(&frame.texture);
        } else {
            self.write(&frame.texture, at);
        }
        self.queue.present(frame);
    }

    /// The picture and the bar, copied into the swapchain image.
    fn write(&self, texture: &wgpu::Texture, at: f32) {
        let (width, height) = (self.config.width, self.config.height);
        let mut pixels = self.base.clone();
        let (bx, by, bw, bh) = bar_rect(width, height);
        let filled = (bw as f32 * at).round() as u32;
        fill_rect(
            &mut pixels,
            width,
            height,
            (bx, by, filled, bh),
            self.splash.fill,
        );
        if matches!(
            self.config.format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        ) {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([]);
    }

    /// The background alone, by a render pass that only clears: for a surface the picture
    /// cannot be copied into.
    fn clear(&self, texture: &wgpu::Texture) {
        // Through the sRGB view of a plain image, where the window has such images.
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            format: self.config.view_formats.first().copied(),
            ..Default::default()
        });
        let linear = |c: u8| {
            let c = f64::from(c) / 255.0;
            match c <= 0.04045 {
                true => c / 12.92,
                false => ((c + 0.055) / 1.055).powf(2.4),
            }
        };
        let [r, g, b] = self.splash.background;
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("startup splash"),
            });
        drop(encoder.begin_pass(&wgpu::RenderPassDescriptor {
            label: Some("startup splash"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: linear(r),
                        g: linear(g),
                        b: linear(b),
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        }));
        self.queue.submit([encoder.finish()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let i = (y as usize * width as usize + x as usize) * 4;
        pixels[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn the_image_fits_and_keeps_its_aspect() {
        // A wide logo in a 16:10 window is held by the width.
        let (x, y, w, h) = image_rect(1280, 800, (1000, 400));
        assert_eq!((w, h), (768, 307));
        assert_eq!(x, (1280 - 768) / 2);
        assert_eq!(y, (0.44f32 * 800.0 - 307.0 / 2.0).round() as u32);
        // A tall one by the height.
        let (_, _, w, h) = image_rect(1280, 800, (400, 1000));
        assert_eq!((w, h), (160, 400));
    }

    #[test]
    fn the_bar_fills_from_its_left_edge() {
        let splash = StartupSplash {
            background: [10, 20, 30],
            track: [100, 100, 100],
            fill: [200, 150, 50],
            ..StartupSplash::default()
        };
        let (width, height) = (400, 300);
        let pixels = compose(&splash, width, height, 0.5);
        let (bx, by, bw, bh) = bar_rect(width, height);
        let row = by + bh / 2;
        assert_eq!(at(&pixels, width, bx, row), [200, 150, 50, 255]);
        assert_eq!(
            at(&pixels, width, bx + bw / 2 - 1, row),
            [200, 150, 50, 255]
        );
        assert_eq!(
            at(&pixels, width, bx + bw / 2 + 1, row),
            [100, 100, 100, 255]
        );
        assert_eq!(at(&pixels, width, bx + bw - 1, row), [100, 100, 100, 255]);
        assert_eq!(at(&pixels, width, 0, 0), [10, 20, 30, 255]);
    }

    #[test]
    fn the_image_blends_by_its_alpha() {
        // A 2x2 image, opaque red on the left and clear on the right.
        let image = ImageData {
            width: 2,
            height: 2,
            rgba8: vec![
                255, 0, 0, 255, 0, 0, 0, 0, //
                255, 0, 0, 255, 0, 0, 0, 0,
            ],
        };
        let splash = StartupSplash {
            image: Some(image),
            background: [0, 0, 255],
            ..StartupSplash::default()
        };
        let (width, height) = (200, 200);
        let pixels = compose(&splash, width, height, 0.0);
        let (x, y, w, h) = image_rect(width, height, (2, 2));
        let middle = y + h / 2;
        assert_eq!(at(&pixels, width, x, middle), [255, 0, 0, 255]);
        assert_eq!(at(&pixels, width, x + w - 1, middle), [0, 0, 255, 255]);
    }

    /// The engine's own Hack, which the UI keeps for its debug text.
    fn test_font() -> Vec<u8> {
        include_bytes!("../fonts/Hack-Regular.ttf").to_vec()
    }

    #[test]
    fn the_text_sits_above_the_bar_and_is_centred() {
        let font = test_font();
        let splash = StartupSplash {
            background: [0, 0, 0],
            text: Some("Preparing shaders...".into()),
            text_color: [255, 255, 255],
            fonts: vec![font],
            ..StartupSplash::default()
        };
        let (width, height) = (800, 500);
        let pixels = compose(&splash, width, height, 0.0);
        let (_, bar_top, _, _) = bar_rect(width, height);
        let lit: Vec<(u32, u32)> = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .filter(|&(x, y)| y < bar_top && at(&pixels, width, x, y)[0] > 128)
            .collect();
        assert!(!lit.is_empty(), "the text drew nothing");
        let (min_x, max_x) = (
            lit.iter().map(|p| p.0).min().unwrap(),
            lit.iter().map(|p| p.0).max().unwrap(),
        );
        let max_y = lit.iter().map(|p| p.1).max().unwrap();
        // Centred within a few pixels, and wholly above the bar.
        let centre = (min_x + max_x) as i64 / 2;
        assert!(
            (centre - i64::from(width) / 2).abs() <= 4,
            "centred at {centre}"
        );
        assert!(max_y < bar_top, "the text reaches the bar");
        // Without fonts the same splash draws no text and does not fail.
        let bare = StartupSplash {
            fonts: Vec::new(),
            ..splash
        };
        let pixels = compose(&bare, width, height, 0.0);
        assert!((0..bar_top).all(|y| at(&pixels, width, width / 2, y)[0] == 0));
    }

    #[test]
    fn nothing_shows_without_a_splash() {
        // No splash showing on this thread: progress is a no-op, not a panic.
        progress(0.5);
        end();
    }
}
