//! Generates the textures and sounds of `samples/blaster_assets` (the 2D sample).
//!
//! cargo run -p ackee_engine --example make_blaster_assets

use std::f32::consts::{PI, TAU};
use std::path::{Path, PathBuf};

const RATE: u32 = 44_100;

type Rgba = [f32; 4];

/// A float RGBA canvas with premultiplied "over" compositing.
struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<Rgba>,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![[0.0; 4]; (width * height) as usize],
        }
    }

    /// Paints `color` wherever `coverage(x, y)` (pixel centers, 0..1) is positive.
    fn paint(&mut self, color: Rgba, coverage: impl Fn(f32, f32) -> f32) {
        for y in 0..self.height {
            for x in 0..self.width {
                let a = coverage(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0) * color[3];
                if a <= 0.0 {
                    continue;
                }
                let p = &mut self.pixels[(y * self.width + x) as usize];
                let out_a = a + p[3] * (1.0 - a);
                for c in 0..3 {
                    p[c] = (color[c] * a + p[c] * p[3] * (1.0 - a)) / out_a.max(1e-6);
                }
                p[3] = out_a;
            }
        }
    }

    fn save(&self, path: &Path) {
        let image = image::RgbaImage::from_fn(self.width, self.height, |x, y| {
            let p = self.pixels[(y * self.width + x) as usize];
            image::Rgba(p.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8))
        });
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image.save(path).unwrap();
        println!("wrote {}", path.display());
    }
}

/// Antialiased coverage from a signed distance in pixels (negative inside).
fn cover(distance: f32) -> f32 {
    (0.5 - distance).clamp(0.0, 1.0)
}

fn circle(cx: f32, cy: f32, r: f32) -> impl Fn(f32, f32) -> f32 {
    move |x, y| cover(((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r)
}

/// Signed distance to a convex polygon (counter-clockwise or clockwise).
fn polygon(points: Vec<(f32, f32)>) -> impl Fn(f32, f32) -> f32 {
    move |x, y| {
        let mut inside = true;
        let mut nearest = f32::MAX;
        let n = points.len();
        for i in 0..n {
            let (ax, ay) = points[i];
            let (bx, by) = points[(i + 1) % n];
            let (ex, ey) = (bx - ax, by - ay);
            let t = (((x - ax) * ex + (y - ay) * ey) / (ex * ex + ey * ey)).clamp(0.0, 1.0);
            let (px, py) = (ax + ex * t - x, ay + ey * t - y);
            nearest = nearest.min((px * px + py * py).sqrt());
            let cross = ex * (y - ay) - ey * (x - ax);
            let area: f32 = points
                .iter()
                .zip(points.iter().cycle().skip(1))
                .map(|(a, b)| a.0 * b.1 - b.0 * a.1)
                .sum();
            if cross * area < 0.0 {
                inside = false;
            }
        }
        cover(if inside { -nearest } else { nearest })
    }
}

fn ship(canvas: &mut Canvas, ox: f32, thrust: bool) {
    let hull = [0.85, 0.92, 1.0, 1.0];
    let trim = [0.25, 0.75, 1.0, 1.0];
    let dark = [0.12, 0.16, 0.26, 1.0];
    if thrust {
        canvas.paint(
            [1.0, 0.55, 0.1, 1.0],
            polygon(vec![
                (ox + 24.0, 50.0),
                (ox + 40.0, 50.0),
                (ox + 32.0, 63.0),
            ]),
        );
        canvas.paint(
            [1.0, 0.95, 0.5, 1.0],
            polygon(vec![
                (ox + 28.0, 50.0),
                (ox + 36.0, 50.0),
                (ox + 32.0, 58.0),
            ]),
        );
    }
    canvas.paint(
        dark,
        polygon(vec![(ox + 32.0, 4.0), (ox + 58.0, 52.0), (ox + 6.0, 52.0)]),
    );
    canvas.paint(
        hull,
        polygon(vec![(ox + 32.0, 7.0), (ox + 54.0, 49.0), (ox + 10.0, 49.0)]),
    );
    canvas.paint(
        trim,
        polygon(vec![
            (ox + 10.0, 49.0),
            (ox + 22.0, 34.0),
            (ox + 24.0, 49.0),
        ]),
    );
    canvas.paint(
        trim,
        polygon(vec![
            (ox + 54.0, 49.0),
            (ox + 42.0, 34.0),
            (ox + 40.0, 49.0),
        ]),
    );
    canvas.paint([0.1, 0.55, 0.95, 1.0], circle(ox + 32.0, 30.0, 6.0));
    canvas.paint([0.75, 0.95, 1.0, 1.0], circle(ox + 30.0, 28.0, 2.0));
}

fn asteroid(canvas: &mut Canvas, ox: f32, angle: f32) {
    // A lumpy outline from a few summed sines, rotated per frame.
    let radius =
        |theta: f32| 26.0 + 3.0 * (3.0 * theta + 0.7).sin() + 2.0 * (5.0 * theta + 2.1).sin();
    let rock = [0.52, 0.46, 0.42, 1.0];
    canvas.paint(rock, move |x, y| {
        let (dx, dy) = (x - ox - 32.0, y - 32.0);
        let theta = dy.atan2(dx) - angle;
        cover((dx * dx + dy * dy).sqrt() - radius(theta))
    });
    // Shading towards the bottom right, and craters.
    canvas.paint([0.2, 0.17, 0.16, 0.45], move |x, y| {
        let (dx, dy) = (x - ox - 32.0, y - 32.0);
        let theta = dy.atan2(dx) - angle;
        let inside = cover((dx * dx + dy * dy).sqrt() - radius(theta));
        inside * ((dx + dy) / 40.0).clamp(0.0, 1.0)
    });
    for (r, a, size) in [(12.0, 0.4, 5.0), (15.0, 2.5, 4.0), (6.0, 4.2, 3.5)] {
        let (cx, cy) = (
            ox + 32.0 + r * (a + angle).cos(),
            32.0 + r * (a + angle).sin(),
        );
        canvas.paint([0.3, 0.26, 0.24, 1.0], circle(cx, cy, size));
        canvas.paint(
            [0.62, 0.56, 0.52, 1.0],
            circle(cx - 1.0, cy - 1.0, size * 0.5),
        );
    }
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/blaster_assets");

    let mut sheet = Canvas::new(128, 64);
    ship(&mut sheet, 0.0, false);
    ship(&mut sheet, 64.0, true);
    sheet.save(&root.join("textures/ship.png"));

    let mut icon = Canvas::new(32, 32);
    icon.paint(
        [0.85, 0.92, 1.0, 1.0],
        polygon(vec![(16.0, 3.0), (29.0, 27.0), (3.0, 27.0)]),
    );
    icon.paint([0.1, 0.55, 0.95, 1.0], circle(16.0, 17.0, 3.5));
    icon.save(&root.join("textures/ship_icon.png"));

    let mut rocks = Canvas::new(256, 64);
    for frame in 0..4 {
        asteroid(&mut rocks, frame as f32 * 64.0, frame as f32 * PI / 8.0);
    }
    rocks.save(&root.join("textures/asteroid.png"));

    let mut laser = Canvas::new(16, 64);
    laser.paint([1.0, 1.0, 1.0, 1.0], |x, y| {
        let dx = (x - 8.0).abs();
        let along = (y / 64.0 * PI).sin();
        (1.0 - dx / 7.0).max(0.0).powf(1.5) * along
    });
    laser.save(&root.join("textures/laser.png"));

    let mut nebula = Canvas::new(320, 180);
    nebula.paint([0.02, 0.02, 0.06, 1.0], |_, _| 1.0);
    for (cx, cy, r, color) in [
        (80.0, 50.0, 90.0, [0.25, 0.08, 0.35, 0.5]),
        (240.0, 130.0, 110.0, [0.05, 0.16, 0.35, 0.5]),
        (200.0, 40.0, 60.0, [0.35, 0.12, 0.2, 0.35]),
    ] {
        nebula.paint(color, move |x, y| {
            let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() / r;
            (1.0 - d).max(0.0).powi(2)
        });
    }
    // Fixed stars from a small LCG so the image is the same on every run.
    let mut seed = 12345u32;
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        seed as f32 / u32::MAX as f32
    };
    for _ in 0..140 {
        let (x, y, brightness) = (next() * 320.0, next() * 180.0, 0.4 + next() * 0.6);
        nebula.paint([1.0, 1.0, 1.0, brightness], circle(x, y, 0.6));
    }
    nebula.save(&root.join("textures/nebula.png"));

    // Sounds.
    let laser = sweep(1400.0, 380.0, 0.12, 0.28, true);
    let explode = noise_burst(0.45, 0.55);
    let hit = sweep(300.0, 60.0, 0.35, 0.5, true)
        .into_iter()
        .zip(noise_burst(0.35, 0.3))
        .map(|(a, b)| a + b)
        .collect::<Vec<_>>();
    let start = [440.0, 660.0, 880.0]
        .iter()
        .flat_map(|&f| sweep(f, f, 0.09, 0.35, false))
        .collect::<Vec<_>>();
    for (name, samples) in [
        ("laser", laser),
        ("explode", explode),
        ("hit", hit),
        ("start", start),
    ] {
        let path = root.join(format!("sounds/{name}.wav"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        ackee_engine::audio::write_wav(&path, RATE, &samples).unwrap();
        println!("wrote {}", path.display());
    }
}

/// A frequency sweep; `square` gives a retro buzz instead of a sine.
fn sweep(from_hz: f32, to_hz: f32, seconds: f32, gain: f32, square: bool) -> Vec<f32> {
    let count = (seconds * RATE as f32) as usize;
    let mut phase = 0.0f32;
    (0..count)
        .map(|i| {
            let t = i as f32 / count as f32;
            phase += TAU * (from_hz + (to_hz - from_hz) * t) / RATE as f32;
            let wave = if square {
                phase.sin().signum() * 0.6
            } else {
                phase.sin()
            };
            wave * (t * 60.0).min(1.0) * (1.0 - t) * gain
        })
        .collect()
}

/// Filtered noise with a fast attack and slow decay.
fn noise_burst(seconds: f32, gain: f32) -> Vec<f32> {
    let count = (seconds * RATE as f32) as usize;
    let mut state = 987_654_321u32;
    let mut smooth = 0.0f32;
    (0..count)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let white = state as f32 / u32::MAX as f32 * 2.0 - 1.0;
            let t = i as f32 / count as f32;
            // Low-pass that closes over time: a rumble after the crack.
            smooth += (white - smooth) * (0.6 - 0.5 * t);
            smooth * (t * 200.0).min(1.0) * (1.0 - t).powi(2) * gain
        })
        .collect()
}
