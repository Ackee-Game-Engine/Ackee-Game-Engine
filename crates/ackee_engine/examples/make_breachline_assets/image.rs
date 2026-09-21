//! A small toolkit for drawing textures: float fields, tiling noise, anti-aliased shapes, and the
//! packing that turns them into the PNGs a physically based material asks for.
//!
//! Everything here is deterministic. Noise is an integer hash of its own coordinates rather than a
//! stream of random numbers, so a field never depends on the order it was filled in, and two runs
//! on two machines write the same bytes.
//!
//! Everything that reads a neighbour wraps round the far edge: the blur, the normals, the warp and
//! every shape the [`Canvas`] draws. A texture whose blur stopped at the edge would show that edge
//! as a seam the length of a corridor, which is the one flaw a player always finds.

use std::path::Path;
use std::sync::OnceLock;

// The external crate, spelled out: inside the example a module of this name sits beside this one.
use ::image::{Rgb, RgbImage, RgbaImage};

// ----- Fields ------------------------------------------------------------------------------------

/// A greyscale image of floats, nominally 0 to 1: a height, a mask, a roughness, a stage on the
/// way to one of those. Kept in floats the whole way because a mask that has been through eight
/// bits half a dozen times bands where it is darkest, which is where the grime is.
#[derive(Clone, Debug)]
pub struct Gray {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<f32>,
}

impl Gray {
    pub fn new(width: usize, height: usize) -> Self {
        Self::filled(width, height, 0.0)
    }

    pub fn filled(width: usize, height: usize, value: f32) -> Self {
        Self {
            width,
            height,
            pixels: vec![value; width * height],
        }
    }

    /// The readable way to write a recipe's arithmetic: one closure over as many fields as it
    /// likes, in the order the eye reads them.
    ///
    /// `Gray::from_fn(w, h, |x, y| 0.5 - seams.at(x, y) * 0.45 + rivets.at(x, y) * 0.14)`
    pub fn from_fn(width: usize, height: usize, f: impl Fn(usize, usize) -> f32) -> Self {
        let mut pixels = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                pixels.push(f(x, y));
            }
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    #[inline]
    pub fn at(&self, x: usize, y: usize) -> f32 {
        self.pixels[y * self.width + x]
    }

    /// A value at a coordinate that may be off the edge: it comes round the other side.
    #[inline]
    pub fn wrapped(&self, x: isize, y: isize) -> f32 {
        let x = x.rem_euclid(self.width as isize) as usize;
        let y = y.rem_euclid(self.height as isize) as usize;
        self.at(x, y)
    }

    /// A bilinear sample in pixels, wrapping. What a domain warp reads its source through.
    pub fn sample(&self, x: f32, y: f32) -> f32 {
        let (fx, fy) = (x - 0.5, y - 0.5);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let (x0, y0) = (x0 as isize, y0 as isize);
        let top = lerp(self.wrapped(x0, y0), self.wrapped(x0 + 1, y0), tx);
        let bottom = lerp(self.wrapped(x0, y0 + 1), self.wrapped(x0 + 1, y0 + 1), tx);
        lerp(top, bottom, ty)
    }

    pub fn map(&self, f: impl Fn(f32) -> f32) -> Self {
        Self {
            width: self.width,
            height: self.height,
            pixels: self.pixels.iter().map(|&v| f(v)).collect(),
        }
    }

    pub fn zip(&self, other: &Gray, f: impl Fn(f32, f32) -> f32) -> Self {
        Self {
            width: self.width,
            height: self.height,
            pixels: self
                .pixels
                .iter()
                .zip(&other.pixels)
                .map(|(&a, &b)| f(a, b))
                .collect(),
        }
    }

    /// Stretches `low`..`high` to 0..1 and clips: how a soft noise becomes patches with edges.
    /// `high` below `low` inverts, which is how a distance becomes the crack at the end of it.
    pub fn levels(&self, low: f32, high: f32) -> Self {
        let span = if (high - low).abs() < 1e-6 {
            1e-6
        } else {
            high - low
        };
        self.map(|v| ((v - low) / span).clamp(0.0, 1.0))
    }

    /// A Gaussian blur of `sigma` pixels, wrapping, done as two one-dimensional passes with a
    /// transpose between them: the cost is 2r per pixel rather than r squared, and both passes
    /// run along rows, which is the only direction a cache likes.
    pub fn blur(&self, sigma: f32) -> Self {
        if sigma <= 0.0 {
            return self.clone();
        }
        let once = blur_rows(self, sigma);
        let twice = blur_rows(&transpose(&once), sigma);
        transpose(&twice)
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn transpose(field: &Gray) -> Gray {
    let (w, h) = (field.width, field.height);
    let mut pixels = vec![0.0; w * h];
    for y in 0..h {
        for x in 0..w {
            pixels[x * h + y] = field.at(x, y);
        }
    }
    Gray {
        width: h,
        height: w,
        pixels,
    }
}

fn blur_rows(field: &Gray, sigma: f32) -> Gray {
    let radius = ((sigma * 3.0).ceil() as usize).max(1);
    let kernel: Vec<f32> = {
        let mut weights: Vec<f32> = (0..=2 * radius)
            .map(|k| {
                let d = (k as f32 - radius as f32) / sigma;
                (-0.5 * d * d).exp()
            })
            .collect();
        let total: f32 = weights.iter().sum();
        for weight in &mut weights {
            *weight /= total;
        }
        weights
    };
    let (w, h) = (field.width, field.height);
    let mut out = Gray::new(w, h);
    // The row plus a copy of each end wrapped round it, so the inner loop is a flat dot product.
    let mut padded = vec![0.0f32; w + 2 * radius];
    for y in 0..h {
        let row = &field.pixels[y * w..(y + 1) * w];
        for (i, value) in padded.iter_mut().enumerate() {
            *value = row[(i as isize - radius as isize).rem_euclid(w as isize) as usize];
        }
        let target = &mut out.pixels[y * w..(y + 1) * w];
        for (x, pixel) in target.iter_mut().enumerate() {
            let window = &padded[x..x + 2 * radius + 1];
            *pixel = window.iter().zip(&kernel).map(|(&v, &k)| v * k).sum();
        }
    }
    out
}

// ----- Noise -------------------------------------------------------------------------------------

/// SplitMix64's finaliser over the seed and the coordinates. Cheap, and well enough mixed that
/// neighbouring lattice points look unrelated.
fn hash(seed: u64, x: u64, y: u64) -> u64 {
    let mut v = seed
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
        .wrapping_add(x.wrapping_mul(0xbf58_476d_1ce4_e5b9))
        .wrapping_add(y.wrapping_mul(0x94d0_49bb_1331_11eb));
    v ^= v >> 30;
    v = v.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    v ^= v >> 27;
    v = v.wrapping_mul(0x94d0_49bb_1331_11eb);
    v ^ (v >> 31)
}

/// A hashed value in 0 to 1.
pub fn random(seed: u64, x: u64, y: u64) -> f32 {
    (hash(seed, x, y) >> 40) as f32 / (1u64 << 24) as f32
}

/// Three of them from one hash. A cell network asks for a point and a tone at every one of nine
/// neighbours of every pixel, and three hashes for that is three times the work of one.
fn random3(seed: u64, x: u64, y: u64) -> [f32; 3] {
    let bits = hash(seed, x, y);
    let scale = 1.0 / (1u64 << 20) as f32;
    [
        ((bits >> 44) & 0xf_ffff) as f32 * scale,
        ((bits >> 22) & 0xf_ffff) as f32 * scale,
        (bits & 0xf_ffff) as f32 * scale,
    ]
}

fn catmull_rom(t: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [
        -0.5 * t3 + t2 - 0.5 * t,
        1.5 * t3 - 2.5 * t2 + 1.0,
        -1.5 * t3 + 2.0 * t2 + 0.5 * t,
        0.5 * t3 - 0.5 * t2,
    ]
}

/// One octave: `cells` random values across the image, smoothed up to its full size with a cubic.
///
/// The lattice index wraps, so the field meets itself at the edges whatever the cell count. The
/// two axes are done in turn - the first into a buffer one lattice row tall - which is four taps
/// a pixel rather than sixteen.
fn value_noise(seed: u64, width: usize, height: usize, cells_x: usize, cells_y: usize) -> Gray {
    let mut rows = vec![0.0f32; cells_y * width];
    let taps = taps_for(width, cells_x);
    for row in 0..cells_y {
        let target = &mut rows[row * width..(row + 1) * width];
        for (x, pixel) in target.iter_mut().enumerate() {
            let (first, weights) = &taps[x];
            *pixel = weights
                .iter()
                .enumerate()
                .map(|(k, weight)| {
                    let ix = (first + k as isize).rem_euclid(cells_x as isize) as u64;
                    weight * random(seed, ix, row as u64)
                })
                .sum();
        }
    }
    let mut out = Gray::new(width, height);
    for (y, (first, weights)) in taps_for(height, cells_y).iter().enumerate() {
        let target = &mut out.pixels[y * width..(y + 1) * width];
        for (k, &weight) in weights.iter().enumerate() {
            let row = (first + k as isize).rem_euclid(cells_y as isize) as usize;
            let source = &rows[row * width..(row + 1) * width];
            for (pixel, &value) in target.iter_mut().zip(source) {
                *pixel += value * weight;
            }
        }
    }
    for pixel in &mut out.pixels {
        *pixel = pixel.clamp(0.0, 1.0);
    }
    out
}

/// For every pixel along an axis: the first of its four lattice points, and their weights.
fn taps_for(size: usize, cells: usize) -> Vec<(isize, [f32; 4])> {
    (0..size)
        .map(|i| {
            let u = (i as f32 + 0.5) * cells as f32 / size as f32 - 0.5;
            let base = u.floor();
            (base as isize - 1, catmull_rom(u - base))
        })
        .collect()
}

/// Several octaves of value noise on top of one another, each twice as fine and half as strong.
///
/// `stretch` divides the cell count on an axis, which pulls the noise out into streaks along it:
/// `(1, 12)` is grime running down a wall, `(16, 1)` is a scratch dragged sideways.
pub fn clouds(
    seed: u64,
    width: usize,
    height: usize,
    cells: usize,
    octaves: u32,
    stretch: (usize, usize),
) -> Gray {
    let mut total = Gray::new(width, height);
    let (mut weight, mut amplitude) = (0.0, 1.0f32);
    for octave in 0..octaves {
        let fine = cells << octave;
        let layer = value_noise(
            seed.wrapping_mul(31).wrapping_add(octave as u64),
            width,
            height,
            (fine / stretch.0).clamp(1, width),
            (fine / stretch.1).clamp(1, height),
        );
        for (sum, value) in total.pixels.iter_mut().zip(&layer.pixels) {
            *sum += value * amplitude;
        }
        weight += amplitude;
        amplitude *= 0.5;
    }
    for pixel in &mut total.pixels {
        *pixel /= weight;
    }
    total
}

/// A cellular (Worley) field: what facets, cracks, pebbles and cooled crust are made of.
#[derive(Clone, Debug)]
pub struct Cells {
    /// Distance to the nearest point, in cell widths.
    pub near: Gray,
    /// How much further the second-nearest point is, in cell widths: zero exactly on a border
    /// between two cells. `gap.levels(0.06, 0.0)` is therefore a crack six hundredths of a cell
    /// wide, and nothing else.
    pub gap: Gray,
    /// A value per cell, 0 to 1: one tone for a whole facet.
    pub id: Gray,
}

/// Jittered points, one per cell, and the distances to the two nearest. The cell index wraps, so
/// the field tiles; the distances are measured in pixels and then divided by the average cell
/// size, so a field with more cells one way than the other still looks isotropic.
pub fn cells(seed: u64, width: usize, height: usize, count: (usize, usize), jitter: f32) -> Cells {
    let (cx, cy) = (count.0.max(1), count.1.max(1));
    let (step_x, step_y) = (width as f32 / cx as f32, height as f32 / cy as f32);
    let unit = 0.5 * (step_x + step_y);
    let mut near = Gray::new(width, height);
    let mut gap = Gray::new(width, height);
    let mut id = Gray::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (home_x, home_y) = ((px / step_x).floor(), (py / step_y).floor());
            let (mut first, mut second, mut winner) = (f32::MAX, f32::MAX, 0.0);
            for oy in -1..=1 {
                for ox in -1..=1 {
                    let (ix, iy) = (home_x as isize + ox, home_y as isize + oy);
                    // Wrapped for the hash, unwrapped for the distance: that is what makes a
                    // point near one edge the nearest neighbour of a pixel near the other.
                    let (wx, wy) = (
                        ix.rem_euclid(cx as isize) as u64,
                        iy.rem_euclid(cy as isize) as u64,
                    );
                    let [rx, ry, tone] = random3(seed, wx, wy);
                    let jx = 0.5 + (rx - 0.5) * jitter;
                    let jy = 0.5 + (ry - 0.5) * jitter;
                    let dx = (ix as f32 + jx) * step_x - px;
                    let dy = (iy as f32 + jy) * step_y - py;
                    let distance = (dx * dx + dy * dy).sqrt();
                    if distance < first {
                        second = first;
                        first = distance;
                        winner = tone;
                    } else if distance < second {
                        second = distance;
                    }
                }
            }
            near.pixels[y * width + x] = first / unit;
            gap.pixels[y * width + x] = (second - first) / unit;
            id.pixels[y * width + x] = winner;
        }
    }
    Cells { near, gap, id }
}

// ----- Drawing -----------------------------------------------------------------------------------

/// A mask drawn in metres (or in pixels), at twice the size and shrunk again for its edges.
///
/// Every shape is a signed distance, so an edge is soft to within a supersampled pixel before the
/// downsample softens it again; and every shape wraps, so a seam drawn along `x = 0` is half a
/// seam there and half of one at the far edge, which is exactly what a tiling texture wants.
#[derive(Clone, Debug)]
pub struct Canvas {
    width: usize,
    height: usize,
    /// How many of the canvas's own units - metres, or pixels of the finished image - to a pixel
    /// of the supersampled buffer.
    per_unit: f32,
    pixels: Vec<f32>,
}

/// How much bigger than the finished image the drawing is made.
const SUPERSAMPLE: usize = 2;

impl Canvas {
    /// A square canvas whose coordinates are metres, covering `metres` of the ship.
    pub fn metres(size: usize, metres: f32) -> Self {
        Self::build(size, size, size as f32 * SUPERSAMPLE as f32 / metres)
    }

    /// A canvas whose coordinates are pixels of the finished image.
    pub fn pixels(width: usize, height: usize) -> Self {
        Self::build(width, height, SUPERSAMPLE as f32)
    }

    fn build(width: usize, height: usize, per_unit: f32) -> Self {
        Self {
            width,
            height,
            per_unit,
            pixels: vec![0.0; width * height * SUPERSAMPLE * SUPERSAMPLE],
        }
    }

    pub fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, fill: f32) {
        self.rounded(x0, y0, x1, y1, 0.0, fill);
    }

    pub fn rounded(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, radius: f32, fill: f32) {
        let (ax, ay) = (x0.min(x1) * self.per_unit, y0.min(y1) * self.per_unit);
        let (bx, by) = (x0.max(x1) * self.per_unit, y0.max(y1) * self.per_unit);
        let r = (radius * self.per_unit)
            .min(0.5 * (bx - ax))
            .min(0.5 * (by - ay));
        self.stamp(ax, ay, bx, by, fill, |x, y| {
            let dx = (ax + r - x).max(x - (bx - r)).max(0.0);
            let dy = (ay + r - y).max(y - (by - r)).max(0.0);
            // Inside the rounded core both are zero, so fall back to the box's own distance.
            if dx > 0.0 || dy > 0.0 {
                (dx * dx + dy * dy).sqrt() - r
            } else {
                (ax - x).max(x - bx).max((ay - y).max(y - by))
            }
        });
    }

    /// Four bars around a box: a frame drawn on a console or a sign.
    pub fn frame(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32, fill: f32) {
        self.rect(x0, y0, x1, y0 + thickness, fill);
        self.rect(x0, y1 - thickness, x1, y1, fill);
        self.rect(x0, y0, x0 + thickness, y1, fill);
        self.rect(x1 - thickness, y0, x1, y1, fill);
    }

    pub fn disc(&mut self, x: f32, y: f32, radius: f32, fill: f32) {
        let (cx, cy, r) = (x * self.per_unit, y * self.per_unit, radius * self.per_unit);
        self.stamp(cx - r, cy - r, cx + r, cy + r, fill, |px, py| {
            ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - r
        });
    }

    /// A thick line with round caps.
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, fill: f32) {
        let (ax, ay) = (x0 * self.per_unit, y0 * self.per_unit);
        let (bx, by) = (x1 * self.per_unit, y1 * self.per_unit);
        let r = 0.5 * width * self.per_unit;
        let (ex, ey) = (bx - ax, by - ay);
        let length2 = (ex * ex + ey * ey).max(1e-6);
        self.stamp(
            ax.min(bx) - r,
            ay.min(by) - r,
            ax.max(bx) + r,
            ay.max(by) + r,
            fill,
            |px, py| {
                let t = (((px - ax) * ex + (py - ay) * ey) / length2).clamp(0.0, 1.0);
                let (dx, dy) = (px - (ax + ex * t), py - (ay + ey * t));
                (dx * dx + dy * dy).sqrt() - r
            },
        );
    }

    /// A run of thick lines, corner to corner: a readout's graph, a crack, a root.
    pub fn polyline(&mut self, points: &[(f32, f32)], width: f32, fill: f32) {
        for pair in points.windows(2) {
            self.line(pair[0].0, pair[0].1, pair[1].0, pair[1].1, width, fill);
        }
    }

    /// A convex polygon: the distance is the furthest of its edges' half-planes, which is only
    /// the polygon's own distance while it stays convex - hazard stripes, chevrons, facets.
    pub fn polygon(&mut self, points: &[(f32, f32)], fill: f32) {
        let corners: Vec<(f32, f32)> = points
            .iter()
            .map(|&(x, y)| (x * self.per_unit, y * self.per_unit))
            .collect();
        if corners.len() < 3 {
            return;
        }
        let area: f32 = corners
            .iter()
            .zip(corners.iter().cycle().skip(1))
            .map(|(a, b)| a.0 * b.1 - b.0 * a.1)
            .sum();
        let wind = if area < 0.0 { -1.0 } else { 1.0 };
        let (x0, x1) = span(corners.iter().map(|c| c.0));
        let (y0, y1) = span(corners.iter().map(|c| c.1));
        self.stamp(x0, y0, x1, y1, fill, |px, py| {
            let mut distance = f32::MIN;
            for (a, b) in corners.iter().zip(corners.iter().cycle().skip(1)) {
                let (ex, ey) = (b.0 - a.0, b.1 - a.1);
                let length = (ex * ex + ey * ey).sqrt().max(1e-6);
                // The outward normal of an anticlockwise edge, and how far the pixel is past it.
                let side = ((px - a.0) * ey - (py - a.1) * ex) / length * wind;
                distance = distance.max(side);
            }
            distance
        });
    }

    /// Coverage from a signed distance in supersampled pixels, taking the brightest of what is
    /// already there and what this shape puts down.
    fn stamp(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        fill: f32,
        distance: impl Fn(f32, f32) -> f32,
    ) {
        let (w, h) = (self.width * SUPERSAMPLE, self.height * SUPERSAMPLE);
        let (lo_x, lo_y) = ((x0 - 1.0).floor() as isize, (y0 - 1.0).floor() as isize);
        let (hi_x, hi_y) = ((x1 + 1.0).ceil() as isize, (y1 + 1.0).ceil() as isize);
        for py in lo_y..=hi_y {
            let row = py.rem_euclid(h as isize) as usize * w;
            for px in lo_x..=hi_x {
                let coverage = (0.5 - distance(px as f32 + 0.5, py as f32 + 0.5)).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    let index = row + px.rem_euclid(w as isize) as usize;
                    self.pixels[index] = self.pixels[index].max(coverage * fill);
                }
            }
        }
    }

    /// The finished mask: the supersampled buffer averaged down.
    pub fn done(&self) -> Gray {
        let wide = self.width * SUPERSAMPLE;
        let scale = 1.0 / (SUPERSAMPLE * SUPERSAMPLE) as f32;
        Gray::from_fn(self.width, self.height, |x, y| {
            let mut total = 0.0;
            for dy in 0..SUPERSAMPLE {
                for dx in 0..SUPERSAMPLE {
                    total += self.pixels[(y * SUPERSAMPLE + dy) * wide + x * SUPERSAMPLE + dx];
                }
            }
            total * scale
        })
    }

    /// The finished mask, blurred: a bevel rather than a step.
    pub fn softened(&self, sigma: f32) -> Gray {
        self.done().blur(sigma)
    }
}

fn span(values: impl Iterator<Item = f32>) -> (f32, f32) {
    values.fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)))
}

// ----- Text --------------------------------------------------------------------------------------

/// Which end of the line the position given to [`text`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    Left,
    Centre,
}

/// The editor's own face, embedded so that the example needs nothing installed. Open Font
/// Licence, and its licence is in the repository beside it.
const FONT: &[u8] = include_bytes!("../../../ackee_editor/fonts/HankenGrotesk-SemiBold.ttf");

fn font() -> &'static fontdue::Font {
    static FACE: OnceLock<fontdue::Font> = OnceLock::new();
    FACE.get_or_init(|| {
        fontdue::Font::from_bytes(FONT, fontdue::FontSettings::default())
            .expect("the embedded font should parse")
    })
}

/// Draws a line of text into a mask, `size` pixels tall, brightest where the glyph is solid.
///
/// `at` is vertically the middle of the ink rather than the baseline: signs and consoles are laid
/// out by the box the lettering has to sit in, and nobody measures a descender.
pub fn text(mask: &mut Gray, line: &str, at: (f32, f32), size: f32, anchor: Anchor, value: f32) {
    let face = font();
    let mut advance = 0.0;
    let (mut top, mut bottom) = (f32::MAX, f32::MIN);
    for character in line.chars() {
        let metrics = face.metrics(character, size);
        advance += metrics.advance_width;
        if metrics.width > 0 && metrics.height > 0 {
            top = top.min(-(metrics.ymin + metrics.height as i32) as f32);
            bottom = bottom.max(-metrics.ymin as f32);
        }
    }
    if top > bottom {
        return;
    }
    let mut pen = match anchor {
        Anchor::Left => at.0,
        Anchor::Centre => at.0 - advance * 0.5,
    };
    let baseline = at.1 - 0.5 * (top + bottom);
    for character in line.chars() {
        let (metrics, bitmap) = face.rasterize(character, size);
        let left = (pen + metrics.xmin as f32).round() as isize;
        let up = (baseline - (metrics.ymin + metrics.height as i32) as f32).round() as isize;
        for row in 0..metrics.height {
            let y = up + row as isize;
            if y < 0 || y >= mask.height as isize {
                continue;
            }
            for column in 0..metrics.width {
                let x = left + column as isize;
                if x < 0 || x >= mask.width as isize {
                    continue;
                }
                let coverage = bitmap[row * metrics.width + column] as f32 / 255.0 * value;
                let index = y as usize * mask.width + x as usize;
                mask.pixels[index] = mask.pixels[index].max(coverage);
            }
        }
        pen += metrics.advance_width;
    }
}

// ----- Packing and saving ------------------------------------------------------------------------

/// A float 0 to 1 as the byte a texture stores.
pub fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Linear light as the byte an sRGB texture stores.
pub fn srgb_byte(linear: f32) -> u8 {
    let v = linear.clamp(0.0, 1.0);
    // Computed rather than looked up: the dark end of the curve is steep, and that is where every
    // one of these textures spends most of its range.
    let encoded = if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    byte(encoded)
}

/// Paints flat linear-RGB colours over one another through masks, in order, and encodes the
/// result as sRGB. The blending is linear because that is what mixing paint and rust does;
/// only the last step is the transfer function.
pub fn colour(
    width: usize,
    height: usize,
    ground: [f32; 3],
    layers: &[([f32; 3], &Gray)],
) -> RgbImage {
    let mut out = RgbImage::new(width as u32, height as u32);
    for (index, pixel) in out.pixels_mut().enumerate() {
        let (x, y) = (index % width, index / width);
        let mut lit = ground;
        for (paint, mask) in layers {
            let m = mask.at(x, y).clamp(0.0, 1.0);
            for (channel, &target) in lit.iter_mut().zip(paint) {
                *channel += (target - *channel) * m;
            }
        }
        *pixel = Rgb([srgb_byte(lit[0]), srgb_byte(lit[1]), srgb_byte(lit[2])]);
    }
    out
}

/// Multiplies a finished colour by a mask: dirt and shadow over paint that is already mixed.
///
/// Done on the sRGB bytes rather than in linear light, which is not physical but is what a
/// painter does - a half-strength grime reads as half as dark, not as a quarter.
pub fn shade(image: &RgbImage, by: &Gray) -> RgbImage {
    let mut out = image.clone();
    let width = image.width() as usize;
    for (index, pixel) in out.pixels_mut().enumerate() {
        let factor = by.at(index % width, index / width).clamp(0.0, 1.0);
        for channel in &mut pixel.0 {
            *channel = byte(*channel as f32 / 255.0 * factor);
        }
    }
    out
}

/// Occlusion, roughness and metallic in one image: a material names it twice, as its occlusion
/// map and as its metallic-roughness map.
pub fn orm(occlusion: &Gray, roughness: &Gray, metallic: &Gray) -> RgbImage {
    let width = occlusion.width;
    let mut out = RgbImage::new(width as u32, occlusion.height as u32);
    for (index, pixel) in out.pixels_mut().enumerate() {
        let (x, y) = (index % width, index / width);
        *pixel = Rgb([
            byte(occlusion.at(x, y)),
            byte(roughness.at(x, y)),
            byte(metallic.at(x, y)),
        ]);
    }
    out
}

/// Tangent-space normals from a height field, wrapping at the edges as the texture will.
///
/// Red is minus the slope across the image and green plus the slope down it, which is the +Y-up
/// convention glTF and OpenGL read: a bump lit from above gets a bright top edge.
pub fn normal_map(height: &Gray, strength: f32) -> RgbImage {
    let mut out = RgbImage::new(height.width as u32, height.height as u32);
    for (index, pixel) in out.pixels_mut().enumerate() {
        let (x, y) = (
            (index % height.width) as isize,
            (index / height.width) as isize,
        );
        let dx = (height.wrapped(x + 1, y) - height.wrapped(x - 1, y)) * strength;
        let dy = (height.wrapped(x, y + 1) - height.wrapped(x, y - 1)) * strength;
        let scale = (dx * dx + dy * dy + 1.0).powf(-0.5);
        *pixel = Rgb([
            byte(0.5 - dx * scale * 0.5),
            byte(0.5 + dy * scale * 0.5),
            byte(0.5 + scale * 0.5),
        ]);
    }
    out
}

fn prepare(path: &Path) {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).expect("the asset folder should be writable");
    }
}

pub fn save_rgb(image: &RgbImage, path: &Path) {
    prepare(path);
    image.save(path).expect("the texture should be writable");
}

pub fn save_rgba(image: &RgbaImage, path: &Path) {
    prepare(path);
    image.save(path).expect("the decal should be writable");
}

/// A Radiance HDR: the one format here that keeps values above one, which is what a star has to
/// have if the bloom is to find it.
pub fn save_hdr(pixels: &[Rgb<f32>], width: usize, height: usize, path: &Path) {
    prepare(path);
    let file = std::fs::File::create(path).expect("the sky should be writable");
    let writer = std::io::BufWriter::new(file);
    ::image::codecs::hdr::HdrEncoder::new(writer)
        .encode(pixels, width, height)
        .expect("the sky should encode");
}
