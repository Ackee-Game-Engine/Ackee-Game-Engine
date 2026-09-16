//! The studio environment, as an equirectangular Radiance (`.hdr`) image.
//!
//! It is a photographer's lighting setup: a large soft key box high on one side, a wider and
//! dimmer fill on the other, a cool rim light behind, and a grey cyclorama that fades into the
//! floor. The scene's own lights point the same way, so the shadows they cast agree with the
//! reflections and the ambient light the image provides.

use ackee_engine::core::math::Vec3;

const WIDTH: usize = 1024;
const HEIGHT: usize = 512;

/// A soft box: where it is, how big it looks and how bright it is.
struct Box {
    /// Degrees round from the character's front (-Z), turning towards +X.
    azimuth: f32,
    /// Degrees above the horizon.
    elevation: f32,
    /// Half width and half height in degrees.
    size: (f32, f32),
    /// Radiance, linear.
    colour: Vec3,
}

const BOXES: [Box; 3] = [
    // Key: high and to the character's left, warm.
    Box {
        azimuth: -42.0,
        elevation: 43.0,
        size: (16.0, 12.0),
        colour: Vec3::new(34.0, 32.0, 29.0),
    },
    // Fill: wider, lower, dimmer and cooler.
    Box {
        azimuth: 54.0,
        elevation: 37.0,
        size: (22.0, 16.0),
        colour: Vec3::new(4.6, 5.0, 5.8),
    },
    // Rim: behind and above, cool, to draw an edge along the shoulders and the hair.
    Box {
        azimuth: 152.0,
        elevation: 47.0,
        size: (13.0, 10.0),
        colour: Vec3::new(15.0, 16.5, 20.0),
    },
];

/// The radiance arriving from `direction`.
fn radiance(direction: Vec3) -> Vec3 {
    let up = direction.y;
    // The cyclorama: a grey wall that lifts towards the ceiling and falls away to the floor.
    let wall = Vec3::new(0.046, 0.047, 0.052);
    let ceiling = Vec3::new(0.15, 0.153, 0.162);
    let floor = Vec3::new(0.028, 0.027, 0.026);
    let mut colour = if up >= 0.0 {
        wall + (ceiling - wall) * smoothstep(0.0, 0.85, up)
    } else {
        wall + (floor - wall) * smoothstep(0.0, 0.55, -up)
    };
    // The soft boxes, with edges that fall off over a couple of degrees.
    for light in &BOXES {
        let azimuth = light.azimuth.to_radians();
        let elevation = light.elevation.to_radians();
        let centre = Vec3::new(
            azimuth.sin() * elevation.cos(),
            elevation.sin(),
            -azimuth.cos() * elevation.cos(),
        );
        // Local axes of the box: across and up.
        let across = Vec3::new(azimuth.cos(), 0.0, azimuth.sin()).normalize();
        let up_axis = centre.cross(across).normalize();
        let x = direction.dot(across).asin().to_degrees();
        let y = direction.dot(up_axis).asin().to_degrees();
        if direction.dot(centre) <= 0.0 {
            continue;
        }
        let inside = smoothstep(light.size.0, light.size.0 - 2.5, x.abs())
            * smoothstep(light.size.1, light.size.1 - 2.5, y.abs());
        colour += light.colour * inside;
    }
    colour
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One pixel as shared-exponent RGBE.
fn rgbe(colour: Vec3) -> [u8; 4] {
    let brightest = colour.max_element();
    if brightest < 1e-32 {
        return [0, 0, 0, 0];
    }
    let exponent = brightest.log2().floor() + 1.0;
    let scale = 256.0 / exponent.exp2();
    let mut pixel = [
        (colour.x * scale) as u8,
        (colour.y * scale) as u8,
        (colour.z * scale) as u8,
        (exponent + 128.0) as u8,
    ];
    // (1, 1, 1, e) starts a run in the old-style encoding; nudge it so readers see a pixel.
    if pixel[..3] == [1, 1, 1] {
        pixel[2] = 2;
    }
    pixel
}

/// The studio as a Radiance file.
pub fn hdr() -> Vec<u8> {
    let mut out =
        format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y {HEIGHT} +X {WIDTH}\n").into_bytes();
    for y in 0..HEIGHT {
        let latitude =
            std::f32::consts::FRAC_PI_2 - (y as f32 + 0.5) / HEIGHT as f32 * std::f32::consts::PI;
        for x in 0..WIDTH {
            let longitude = ((x as f32 + 0.5) / WIDTH as f32 - 0.5) * std::f32::consts::TAU;
            let direction = Vec3::new(
                latitude.cos() * longitude.sin(),
                latitude.sin(),
                -latitude.cos() * longitude.cos(),
            );
            out.extend_from_slice(&rgbe(radiance(direction)));
        }
    }
    out
}
