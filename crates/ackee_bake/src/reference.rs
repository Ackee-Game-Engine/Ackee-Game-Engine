//! A path-traced reference image (Phase 48b): the baker's path tracer from a camera, for
//! checking the renderer's lighting against ground truth.
//!
//! [`render`] is the CPU's answer, converged as far as it is asked. [`crate::gpu::view`]
//! accumulates the same image on a GPU a sample a pixel at a time, which is what the editor's
//! Path Traced view shows; the two agree once both have converged, not path for path.

use glam::Vec3;
use rayon::prelude::*;

use crate::scene::BakeScene;
use crate::tracer::{Rng, cosine_hemisphere};

/// Where the image is seen from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewCamera {
    pub position: Vec3,
    /// Unit vectors.
    pub forward: Vec3,
    pub up: Vec3,
    pub fov_y_radians: f32,
    pub width: u32,
    pub height: u32,
}

impl ViewCamera {
    /// The image plane at distance one: right and up scaled to its half-extents, so a pixel's
    /// direction is `forward + right * x + up * y` for `x` and `y` in -1..1.
    pub fn basis(&self) -> (Vec3, Vec3, Vec3) {
        let forward = self.forward.normalize_or(Vec3::NEG_Z);
        let right = forward.cross(self.up).normalize_or(Vec3::X);
        let up = right.cross(forward);
        let half_height = (self.fov_y_radians * 0.5).tan();
        let aspect = self.width as f32 / self.height.max(1) as f32;
        (forward, right * half_height * aspect, up * half_height)
    }

    /// The primary ray through a point of pixel (`x`, `y`), `jitter` in 0..1 each.
    pub fn ray(&self, x: u32, y: u32, jitter: (f32, f32)) -> Vec3 {
        let (forward, right, up) = self.basis();
        let px = (x as f32 + jitter.0) / self.width as f32 * 2.0 - 1.0;
        let py = 1.0 - (y as f32 + jitter.1) / self.height as f32 * 2.0;
        (forward + right * px + up * py).normalize()
    }
}

/// The CPU's image: `samples` paths a pixel of up to `bounces` bounces, the mean radiance of
/// each pixel in the renderer's units, row by row from the top left.
pub fn render(
    scene: &BakeScene,
    camera: &ViewCamera,
    samples: u32,
    bounces: u32,
    seed: u64,
) -> Vec<Vec3> {
    let pixels = (camera.width * camera.height) as usize;
    ackee_core::tasks::install(|| {
        (0..pixels)
            .into_par_iter()
            .map(|pixel| {
                let mut rng = Rng::new(seed ^ (pixel as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
                let (x, y) = (pixel as u32 % camera.width, pixel as u32 / camera.width);
                let mut sum = Vec3::ZERO;
                for _ in 0..samples.max(1) {
                    let jitter = (rng.next_f32(), rng.next_f32());
                    sum += radiance(
                        scene,
                        camera.position,
                        camera.ray(x, y, jitter),
                        bounces,
                        &mut rng,
                    );
                }
                sum / samples.max(1) as f32
            })
            .collect()
    })
}

/// What one path along `direction` brings back: [`crate::tracer`]'s path, without the probe's
/// bookkeeping.
pub fn radiance(
    scene: &BakeScene,
    origin: Vec3,
    direction: Vec3,
    bounces: u32,
    rng: &mut Rng,
) -> Vec3 {
    const SURFACE_OFFSET: f32 = 1e-3;
    let mut radiance = Vec3::ZERO;
    let mut throughput = Vec3::ONE;
    let (mut origin, mut direction) = (origin, direction);
    for depth in 0..=bounces {
        let Some(hit) = scene.bvh.intersect(origin, direction, f32::INFINITY) else {
            radiance += throughput * scene.sky.radiance(direction);
            break;
        };
        let triangle = &scene.bvh.triangles()[hit.triangle];
        let material = &scene.materials[triangle.material as usize];
        let mut normal = triangle.normal();
        if normal.dot(direction) >= 0.0 {
            if !material.double_sided {
                break;
            }
            normal = -normal;
        }
        let position = origin + direction * hit.distance + normal * SURFACE_OFFSET;
        radiance += throughput * material.emissive;
        if material.albedo == Vec3::ZERO {
            break;
        }
        radiance += throughput * material.albedo * scene.direct_light(position, normal)
            / std::f32::consts::PI;
        if depth == bounces {
            break;
        }
        throughput *= material.albedo;
        origin = position;
        direction = cosine_hemisphere(normal, rng.next_f32(), rng.next_f32());
    }
    radiance
}

/// How far `image` is from `reference`: the mean over pixels of the difference in luminance,
/// relative to the reference's mean luminance.
pub fn relative_error(image: &[Vec3], reference: &[Vec3]) -> f32 {
    let luminance = |c: Vec3| c.dot(Vec3::new(0.2126, 0.7152, 0.0722));
    let mean = reference.iter().map(|&c| luminance(c)).sum::<f32>() / reference.len().max(1) as f32;
    let difference = image
        .iter()
        .zip(reference)
        .map(|(&a, &b)| (luminance(a) - luminance(b)).abs())
        .sum::<f32>()
        / reference.len().max(1) as f32;
    difference / mean.max(1e-6)
}
