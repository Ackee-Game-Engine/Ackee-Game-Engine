//! The path tracer that fills a probe volume.
//!
//! Each probe traces `samples` paths in uniformly random directions. A path that leaves the
//! scene picks up the sky; one that hits a surface picks up its emission and the direct light
//! on it (with shadow rays), then continues in a cosine-weighted direction for up to `bounces`
//! more surfaces. Radiance is projected onto L1 spherical harmonics and convolved with the
//! cosine lobe, giving irradiance divided by π in the renderer's units.
//!
//! Every probe seeds its own generator from the bake seed and its index, and rayon keeps
//! results in probe order, so a bake is the same for any number of threads.
//!
//! [`crate::gpu`] runs the same paths, with the same random numbers, on a GPU.

use std::f32::consts::PI;

use ackee_asset::probes::{Probe, ProbeVolumeData, SH_L0, SH_L1};
use glam::Vec3;
use rayon::prelude::*;

use crate::scene::BakeScene;

/// Rays per probe and bounces per path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BakeSettings {
    pub samples: u32,
    pub bounces: u32,
    pub seed: u64,
}

impl Default for BakeSettings {
    fn default() -> Self {
        Self {
            samples: 256,
            bounces: 2,
            seed: 0x00ac_ee00,
        }
    }
}

/// A probe counts as inside geometry when more than this share of its rays hit back faces.
const BACKFACE_LIMIT: f32 = 0.25;
/// Rays leave surfaces this far along the normal.
const SURFACE_OFFSET: f32 = 1e-3;

/// Bakes the probes of a volume from `min` to `max`.
pub fn bake_volume(
    scene: &BakeScene,
    min: Vec3,
    max: Vec3,
    counts: [u32; 3],
    settings: BakeSettings,
) -> ProbeVolumeData {
    let mut volume = ProbeVolumeData {
        min: min.to_array(),
        max: max.max(min + Vec3::splat(1e-3)).to_array(),
        counts,
        probes: Vec::new(),
    };
    let count = ProbeVolumeData::probe_count(counts);
    // On the engine's pool rather than rayon's global one, so a bake shares the machine with
    // whatever else the editor or the CLI is doing instead of competing with it. Each probe
    // seeds its own generator from its index, so the split changes nothing.
    let probes = ackee_core::tasks::install(|| {
        (0..count)
            .into_par_iter()
            .map(|index| {
                let position = volume.position(volume.cell(index));
                bake_probe(scene, position, volume.max_distance(), index, settings)
            })
            .collect()
    });
    volume.probes = probes;
    volume
}

/// One probe at `position`.
pub fn bake_probe(
    scene: &BakeScene,
    position: Vec3,
    max_distance: f32,
    index: usize,
    settings: BakeSettings,
) -> Probe {
    let mut rng = Rng::new(crate::gpu::random::probe_seed(settings.seed, index));
    let samples = settings.samples.max(1);
    let mut sh = [Vec3::ZERO; 4];
    let mut distance = 0.0;
    let mut backfaces = 0u32;
    for _ in 0..samples {
        let direction = uniform_sphere(rng.next_f32(), rng.next_f32());
        let (radiance, first) = trace_path(scene, position, direction, settings.bounces, &mut rng);
        match first {
            First::Miss => distance += max_distance,
            First::Front(d) => distance += d.min(max_distance),
            First::Back(d) => {
                distance += d.min(max_distance);
                backfaces += 1;
            }
        }
        let basis = [
            SH_L0,
            SH_L1 * direction.y,
            SH_L1 * direction.z,
            SH_L1 * direction.x,
        ];
        for (coefficient, b) in sh.iter_mut().zip(basis) {
            *coefficient += radiance * b;
        }
    }
    finish_probe(sh, distance, backfaces, samples)
}

/// A probe from its sums over `samples` paths: the radiance projected onto each SH basis
/// function, the first-hit distances and the back-face count. The CPU and GPU bakes both end
/// here, so they agree about everything after the sums.
pub(crate) fn finish_probe(sh: [Vec3; 4], distance: f32, backfaces: u32, samples: u32) -> Probe {
    // Radiance coefficients (4π / samples per ray), convolved with the clamped cosine lobe
    // (π for band 0, 2π/3 for band 1) and divided by π.
    let weight = 4.0 * PI / samples as f32;
    let bands = [1.0, 2.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0];
    Probe {
        sh: std::array::from_fn(|i| (sh[i] * weight * bands[i]).to_array()),
        distance: distance / samples as f32,
        validity: if backfaces as f32 > BACKFACE_LIMIT * samples as f32 {
            0.0
        } else {
            1.0
        },
    }
}

/// What a path's first ray hit.
#[derive(Debug, Clone, Copy, PartialEq)]
enum First {
    Miss,
    Front(f32),
    Back(f32),
}

fn trace_path(
    scene: &BakeScene,
    origin: Vec3,
    direction: Vec3,
    bounces: u32,
    rng: &mut Rng,
) -> (Vec3, First) {
    let mut first = First::Miss;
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
        let front = normal.dot(direction) < 0.0;
        if depth == 0 {
            first = if front || material.double_sided {
                First::Front(hit.distance)
            } else {
                First::Back(hit.distance)
            };
        }
        if !front {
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
        // What a Lambertian surface sends back: what arrives, times what it reflects, over
        // pi -- the same `albedo / PI` the forward shader uses, so a baked probe and a lit
        // pixel agree about how bright a bounce is.
        radiance += throughput * material.albedo * scene.direct_light(position, normal) / PI;
        if depth == bounces {
            break;
        }
        // Cosine-weighted sampling cancels the cosine and the 1/π of the diffuse reflectance.
        throughput *= material.albedo;
        origin = position;
        direction = cosine_hemisphere(normal, rng.next_f32(), rng.next_f32());
    }
    (radiance, first)
}

fn uniform_sphere(u: f32, v: f32) -> Vec3 {
    let z = 1.0 - 2.0 * u;
    let r = (1.0 - z * z).max(0.0).sqrt();
    let phi = 2.0 * PI * v;
    Vec3::new(r * phi.cos(), r * phi.sin(), z)
}

pub(crate) fn cosine_hemisphere(normal: Vec3, u: f32, v: f32) -> Vec3 {
    let r = u.sqrt();
    let phi = 2.0 * PI * v;
    let (tangent, bitangent) = normal.any_orthonormal_pair();
    (tangent * (r * phi.cos()) + bitangent * (r * phi.sin()) + normal * (1.0 - u).max(0.0).sqrt())
        .normalize_or(normal)
}

/// SplitMix64.
#[derive(Debug, Clone)]
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Uniform in [0, 1).
    pub(crate) fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
}
