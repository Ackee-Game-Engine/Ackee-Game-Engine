//! Image-based lighting, cooked on the CPU from an equirectangular HDR image:
//! - a skybox cube map,
//! - a GGX-prefiltered specular cube map with one mip per roughness step,
//! - L2 spherical-harmonic irradiance,
//! - and the split-sum BRDF lookup table ([`brdf_lut`]), which doesn't depend on the image.
//!
//! Everything is computed with fixed sample patterns in a set order, so cooking the same image
//! gives the same data on every machine that computes floats the same way, and both render tiers
//! just sample textures.

use std::f32::consts::PI;

use glam::Vec3;

/// Cooking sizes. The defaults are what games use; tests use smaller ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnvironmentSettings {
    /// Face size of the skybox cube map.
    pub skybox_size: u32,
    /// Face size of the specular cube map's sharpest mip.
    pub specular_size: u32,
    /// Specular mips: roughness 0 to 1 in even steps.
    pub specular_mips: u32,
    /// GGX samples per prefiltered texel.
    pub samples: u32,
}

impl Default for EnvironmentSettings {
    fn default() -> Self {
        Self {
            skybox_size: 256,
            specular_size: 128,
            specular_mips: 5,
            samples: 128,
        }
    }
}

/// A linear RGB floating-point image, rows from the top.
#[derive(Clone, PartialEq)]
pub struct HdrImage {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<[f32; 3]>,
}

impl std::fmt::Debug for HdrImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HdrImage")
            .field("size", &(self.width, self.height))
            .finish_non_exhaustive()
    }
}

impl HdrImage {
    /// Decodes a Radiance `.hdr` (or any format `image` reads) as linear floats.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let image = image::load_from_memory(bytes)
            .map_err(|e| e.to_string())?
            .to_rgb32f();
        Ok(Self {
            width: image.width(),
            height: image.height(),
            rgb: image.pixels().map(|p| p.0).collect(),
        })
    }

    fn texel(&self, x: i64, y: i64) -> Vec3 {
        let x = x.rem_euclid(i64::from(self.width)) as u32;
        let y = y.clamp(0, i64::from(self.height) - 1) as u32;
        Vec3::from(self.rgb[(y * self.width + x) as usize])
    }

    /// Bilinear radiance along `direction`: longitude around +Y with -Z at the image's center
    /// column, latitude from +Y at the top row to -Y at the bottom.
    pub fn sample(&self, direction: Vec3) -> Vec3 {
        let d = direction.normalize_or(Vec3::NEG_Z);
        let u = 0.5 + d.x.atan2(-d.z) / (2.0 * PI);
        let v = 0.5 - d.y.clamp(-1.0, 1.0).asin() / PI;
        let x = u * self.width as f32 - 0.5;
        let y = v * self.height as f32 - 0.5;
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let top = self.texel(x0, y0).lerp(self.texel(x0 + 1, y0), fx);
        let bottom = self.texel(x0, y0 + 1).lerp(self.texel(x0 + 1, y0 + 1), fx);
        top.lerp(bottom, fy)
    }
}

/// A cube map: six square faces in wgpu's order (+X, -X, +Y, -Y, +Z, -Z), each row by row from
/// the top.
#[derive(Clone, PartialEq)]
pub struct CubeMap {
    pub size: u32,
    /// `6 * size * size` texels, face by face.
    pub texels: Vec<[f32; 3]>,
}

impl std::fmt::Debug for CubeMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CubeMap")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// The direction through a face coordinate, `u` and `v` in -1..=1 (v down).
pub(crate) fn face_direction(face: usize, u: f32, v: f32) -> Vec3 {
    match face {
        0 => Vec3::new(1.0, -v, -u),
        1 => Vec3::new(-1.0, -v, u),
        2 => Vec3::new(u, 1.0, v),
        3 => Vec3::new(u, -1.0, -v),
        4 => Vec3::new(u, -v, 1.0),
        _ => Vec3::new(-u, -v, -1.0),
    }
}

/// The face and coordinates (-1..=1, v down) a direction points at.
fn face_coordinates(d: Vec3) -> (usize, f32, f32) {
    let a = d.abs();
    if a.x >= a.y && a.x >= a.z {
        if d.x > 0.0 {
            (0, -d.z / a.x, -d.y / a.x)
        } else {
            (1, d.z / a.x, -d.y / a.x)
        }
    } else if a.y >= a.z {
        if d.y > 0.0 {
            (2, d.x / a.y, d.z / a.y)
        } else {
            (3, d.x / a.y, -d.z / a.y)
        }
    } else if d.z > 0.0 {
        (4, d.x / a.z, -d.y / a.z)
    } else {
        (5, -d.x / a.z, -d.y / a.z)
    }
}

impl CubeMap {
    /// A cube map whose texels are `f(direction through the texel's center)`.
    pub fn from_fn(size: u32, mut f: impl FnMut(Vec3) -> Vec3) -> Self {
        let mut texels = Vec::with_capacity(6 * (size * size) as usize);
        for face in 0..6 {
            for y in 0..size {
                for x in 0..size {
                    let (u, v) = Self::texel_coordinates(size, x, y);
                    texels.push(f(face_direction(face, u, v).normalize()).to_array());
                }
            }
        }
        Self { size, texels }
    }

    /// The direction through the centre of a texel of a face, as [`CubeMap::from_fn`] samples
    /// it.
    pub fn texel_direction(size: u32, face: usize, x: u32, y: u32) -> Vec3 {
        let (u, v) = Self::texel_coordinates(size, x, y);
        face_direction(face, u, v).normalize()
    }

    pub(crate) fn texel_coordinates(size: u32, x: u32, y: u32) -> (f32, f32) {
        (
            2.0 * (x as f32 + 0.5) / size as f32 - 1.0,
            2.0 * (y as f32 + 0.5) / size as f32 - 1.0,
        )
    }

    pub(crate) fn texel(&self, face: usize, x: u32, y: u32) -> Vec3 {
        Vec3::from(
            self.texels[face * (self.size * self.size) as usize + (y * self.size + x) as usize],
        )
    }

    /// Bilinear radiance along `direction`, clamped at face edges.
    pub fn sample(&self, direction: Vec3) -> Vec3 {
        let (face, u, v) = face_coordinates(direction);
        let max = (self.size - 1) as f32;
        let x = ((u + 1.0) * 0.5 * self.size as f32 - 0.5).clamp(0.0, max);
        let y = ((v + 1.0) * 0.5 * self.size as f32 - 0.5).clamp(0.0, max);
        let (x0, y0) = (x.floor() as u32, y.floor() as u32);
        let (x1, y1) = ((x0 + 1).min(self.size - 1), (y0 + 1).min(self.size - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let top = self.texel(face, x0, y0).lerp(self.texel(face, x1, y0), fx);
        let bottom = self.texel(face, x0, y1).lerp(self.texel(face, x1, y1), fx);
        top.lerp(bottom, fy)
    }

    /// Half the size, each texel the average of four.
    fn downsample(&self) -> Self {
        let size = (self.size / 2).max(1);
        let mut texels = Vec::with_capacity(6 * (size * size) as usize);
        for face in 0..6 {
            for y in 0..size {
                for x in 0..size {
                    let (sx, sy) = (x * 2, y * 2);
                    let (sx1, sy1) = ((sx + 1).min(self.size - 1), (sy + 1).min(self.size - 1));
                    let sum = self.texel(face, sx, sy)
                        + self.texel(face, sx1, sy)
                        + self.texel(face, sx, sy1)
                        + self.texel(face, sx1, sy1);
                    texels.push((sum * 0.25).to_array());
                }
            }
        }
        Self { size, texels }
    }

    /// The solid angle of a texel at face coordinates `(u, v)`.
    pub(crate) fn texel_solid_angle(size: u32, u: f32, v: f32) -> f32 {
        let texel = 2.0 / size as f32;
        texel * texel / (1.0 + u * u + v * v).powf(1.5)
    }
}

/// Image-based lighting cooked from one environment image.
#[derive(Debug, Clone, PartialEq)]
pub struct Environment {
    pub skybox: CubeMap,
    /// Mip 0 reflects a mirror (roughness 0); the last one roughness 1.
    pub specular: Vec<CubeMap>,
    /// L2 spherical-harmonic coefficients of irradiance divided by π, so a Lambertian surface
    /// reflects `albedo * irradiance(normal)`. Order: Y00, Y1-1, Y10, Y11, Y2-2, Y2-1, Y20,
    /// Y21, Y22.
    pub irradiance: [[f32; 3]; 9],
}

/// The nine real L2 spherical harmonics at a unit direction.
pub fn sh_basis(d: Vec3) -> [f32; 9] {
    [
        0.282_095,
        0.488_603 * d.y,
        0.488_603 * d.z,
        0.488_603 * d.x,
        1.092_548 * d.x * d.y,
        1.092_548 * d.y * d.z,
        0.315_392 * (3.0 * d.z * d.z - 1.0),
        1.092_548 * d.x * d.z,
        0.546_274 * (d.x * d.x - d.y * d.y),
    ]
}

/// The `i`th of `n` points of the Hammersley sequence.
fn hammersley(i: u32, n: u32) -> (f32, f32) {
    (
        i as f32 / n as f32,
        i.reverse_bits() as f32 * (1.0 / 4_294_967_296.0),
    )
}

/// A GGX half vector around `n` for a sample point and roughness.
fn importance_sample_ggx(xi: (f32, f32), n: Vec3, roughness: f32) -> Vec3 {
    let a = roughness * roughness;
    let phi = 2.0 * PI * xi.0;
    let cos_theta = ((1.0 - xi.1) / (1.0 + (a * a - 1.0) * xi.1)).sqrt();
    let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
    let h = Vec3::new(sin_theta * phi.cos(), sin_theta * phi.sin(), cos_theta);
    let up = if n.z.abs() < 0.999 { Vec3::Z } else { Vec3::X };
    let tangent = up.cross(n).normalize();
    let bitangent = n.cross(tangent);
    (tangent * h.x + bitangent * h.y + n * h.z).normalize()
}

fn distribution_ggx(n_dot_h: f32, roughness: f32) -> f32 {
    let a = roughness * roughness;
    let a2 = a * a;
    let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    a2 / (PI * d * d)
}

impl Environment {
    /// Cooks an equirectangular image.
    pub fn from_equirectangular(image: &HdrImage, settings: EnvironmentSettings) -> Self {
        Self::from_fn(|d| image.sample(d), settings)
    }

    /// Cooks any sky given as radiance by direction (a sky asset's adjusted image, Phase 50).
    pub fn from_fn(sky: impl Fn(Vec3) -> Vec3, settings: EnvironmentSettings) -> Self {
        Self::from_fns(&sky, &sky, settings)
    }

    /// The same, with the skybox drawn from one function and the lighting cooked from another:
    /// a sky whose sun is a light of its own keeps the sun in the picture and takes it out of
    /// the lighting, so the sun is seen once and counted once (Phase 50b).
    pub fn from_fns(
        backdrop: impl Fn(Vec3) -> Vec3,
        sky: impl Fn(Vec3) -> Vec3,
        settings: EnvironmentSettings,
    ) -> Self {
        let skybox = CubeMap::from_fn(settings.skybox_size, &backdrop);
        let source = source_chain(&sky, settings);
        let specular = prefilter(&source, settings);
        let irradiance = project_irradiance(&source);
        Self {
            skybox,
            specular,
            irradiance,
        }
    }

    /// [`Environment::from_fns`] with the GGX prefilter and the SH projection on a GPU the
    /// caller holds (Phase 57c): the skybox and the source chain are the CPU's, and the rest is
    /// held to the CPU's within `gpu_sky`'s tolerances.
    pub fn from_fns_gpu(
        jobs: &mut ackee_gpu_jobs::GpuJobs,
        backdrop: impl Fn(Vec3) -> Vec3,
        sky: impl Fn(Vec3) -> Vec3,
        settings: EnvironmentSettings,
    ) -> Result<Self, String> {
        let skybox = CubeMap::from_fn(settings.skybox_size, &backdrop);
        let source = source_chain(&sky, settings);
        let specular = crate::gpu_sky::prefilter_on(jobs, &source, settings)?;
        let irradiance = crate::gpu_sky::irradiance_on(jobs, &source)?;
        Ok(Self {
            skybox,
            specular,
            irradiance,
        })
    }

    /// This environment `t` of the way to `other` (Phase 50d): every cube texel and SH
    /// coefficient mixed linearly, `other` resampled to this one's sizes where they differ.
    /// Plain arithmetic in a set order, so a blend's frames are the same bytes every run.
    pub fn lerp(&self, other: &Environment, t: f32) -> Environment {
        let mix = |a: &CubeMap, b: &CubeMap| {
            if a.size == b.size {
                CubeMap {
                    size: a.size,
                    texels: a
                        .texels
                        .iter()
                        .zip(&b.texels)
                        .map(|(x, y)| Vec3::from(*x).lerp(Vec3::from(*y), t).to_array())
                        .collect(),
                }
            } else {
                let mut i = 0;
                CubeMap::from_fn(a.size, |d| {
                    let x = Vec3::from(a.texels[i]);
                    i += 1;
                    x.lerp(b.sample(d), t)
                })
            }
        };
        let specular = self
            .specular
            .iter()
            .enumerate()
            .map(|(mip, a)| {
                // A sky with fewer mips gives its roughest for the rest.
                let b = &other.specular[mip.min(other.specular.len() - 1)];
                mix(a, b)
            })
            .collect();
        Environment {
            skybox: mix(&self.skybox, &other.skybox),
            specular,
            irradiance: std::array::from_fn(|i| {
                Vec3::from(self.irradiance[i])
                    .lerp(Vec3::from(other.irradiance[i]), t)
                    .to_array()
            }),
        }
    }

    /// The same sizes as this one, black: what a sky blends from or to when there is none.
    pub fn black_like(&self) -> Environment {
        let black = |c: &CubeMap| CubeMap {
            size: c.size,
            texels: vec![[0.0; 3]; c.texels.len()],
        };
        Environment {
            skybox: black(&self.skybox),
            specular: self.specular.iter().map(black).collect(),
            irradiance: [[0.0; 3]; 9],
        }
    }

    /// Irradiance / π at a unit normal: what a white Lambertian surface reflects.
    pub fn irradiance(&self, normal: Vec3) -> Vec3 {
        sh_basis(normal)
            .iter()
            .zip(&self.irradiance)
            .map(|(b, c)| Vec3::from(*c) * *b)
            .sum()
    }
}

/// Blurrier copies of the sky down to one texel a face, the specular size first, so each GGX
/// sample reads the mip matching its footprint: what [`prefilter`] and
/// [`project_irradiance`] read.
pub fn source_chain(sky: impl Fn(Vec3) -> Vec3, settings: EnvironmentSettings) -> Vec<CubeMap> {
    let mut source = vec![CubeMap::from_fn(settings.specular_size, &sky)];
    while source.last().expect("one level").size > 1 {
        let next = source.last().expect("one level").downsample();
        source.push(next);
    }
    source
}

/// Radiance along `direction` from a [`source_chain`] at a fractional level, the two levels
/// either side mixed.
pub(crate) fn sample_chain(source: &[CubeMap], direction: Vec3, lod: f32) -> Vec3 {
    let lod = lod.clamp(0.0, (source.len() - 1) as f32);
    let (low, t) = (lod.floor() as usize, lod.fract());
    let high = (low + 1).min(source.len() - 1);
    source[low]
        .sample(direction)
        .lerp(source[high].sample(direction), t)
}

/// The GGX-prefiltered specular cube's mips from a [`source_chain`]: mip 0 the sky itself,
/// the last roughness 1 (Phase 57c holds the GPU's to this).
pub fn prefilter(source: &[CubeMap], settings: EnvironmentSettings) -> Vec<CubeMap> {
    let sample_source = |direction: Vec3, lod: f32| sample_chain(source, direction, lod);
    let texel_solid_angle =
        4.0 * PI / (6.0 * (settings.specular_size * settings.specular_size) as f32);
    let mips = settings.specular_mips.max(1);
    (0..mips)
        .map(|mip| {
            let size = (settings.specular_size >> mip).max(1);
            let roughness = mip as f32 / (mips - 1).max(1) as f32;
            if mip == 0 {
                return CubeMap::from_fn(size, |d| sample_source(d, 0.0));
            }
            CubeMap::from_fn(size, |n| {
                // N = V = R, as the split-sum approximation assumes.
                let mut sum = Vec3::ZERO;
                let mut weight = 0.0;
                for i in 0..settings.samples {
                    let h = importance_sample_ggx(hammersley(i, settings.samples), n, roughness);
                    let v_dot_h = n.dot(h);
                    let l = h * (2.0 * v_dot_h) - n;
                    let n_dot_l = n.dot(l);
                    if n_dot_l > 0.0 {
                        let pdf = distribution_ggx(n.dot(h).max(0.0), roughness) * 0.25;
                        let sample_solid_angle = 1.0 / (settings.samples as f32 * pdf + 1e-4);
                        let lod = 0.5 * (sample_solid_angle / texel_solid_angle).log2() + 1.0;
                        sum += sample_source(l, lod) * n_dot_l;
                        weight += n_dot_l;
                    }
                }
                if weight > 0.0 {
                    sum / weight
                } else {
                    sample_source(n, 0.0)
                }
            })
        })
        .collect()
}

/// The cube of a [`source_chain`] the irradiance is projected from: the first at most 32 a face.
pub fn irradiance_source(source: &[CubeMap]) -> &CubeMap {
    source
        .iter()
        .find(|level| level.size <= 32)
        .unwrap_or(source.last().expect("one level"))
}

/// The cosine lobe's factor for each L2 band, applied to projected radiance to give
/// irradiance divided by pi.
pub(crate) const IRRADIANCE_BANDS: [f32; 9] = [
    1.0,
    2.0 / 3.0,
    2.0 / 3.0,
    2.0 / 3.0,
    0.25,
    0.25,
    0.25,
    0.25,
    0.25,
];

/// Irradiance / pi as L2 spherical harmonics from a [`source_chain`]: a small copy of the sky
/// projected onto the SH basis, then convolved with a cosine lobe.
pub fn project_irradiance(source: &[CubeMap]) -> [[f32; 3]; 9] {
    let projected = irradiance_source(source);
    let mut coefficients = [Vec3::ZERO; 9];
    let mut total_solid_angle = 0.0;
    for face in 0..6 {
        for y in 0..projected.size {
            for x in 0..projected.size {
                let (u, v) = CubeMap::texel_coordinates(projected.size, x, y);
                let direction = face_direction(face, u, v).normalize();
                let solid_angle = CubeMap::texel_solid_angle(projected.size, u, v);
                let radiance = projected.texel(face, x, y);
                for (c, basis) in coefficients.iter_mut().zip(sh_basis(direction)) {
                    *c += radiance * basis * solid_angle;
                }
                total_solid_angle += solid_angle;
            }
        }
    }
    irradiance_from(coefficients, total_solid_angle)
}

/// Projected radiance and the texels' total solid angle as irradiance / pi: rescaled to 4 pi
/// (the texel solid angles sum to slightly less) and convolved with the cosine lobe.
pub(crate) fn irradiance_from(coefficients: [Vec3; 9], total_solid_angle: f32) -> [[f32; 3]; 9] {
    let correction = 4.0 * PI / total_solid_angle;
    std::array::from_fn(|i| (coefficients[i] * correction * IRRADIANCE_BANDS[i]).to_array())
}

/// The split-sum BRDF lookup table: for each `n·v` (x, left to right) and roughness (y, top to
/// bottom), the scale and bias applied to F0. Row by row.
pub fn brdf_lut(size: u32, samples: u32) -> Vec<[f32; 2]> {
    let mut lut = Vec::with_capacity((size * size) as usize);
    let n = Vec3::Z;
    for y in 0..size {
        let roughness = (y as f32 + 0.5) / size as f32;
        let k = roughness * roughness / 2.0;
        for x in 0..size {
            let n_dot_v = ((x as f32 + 0.5) / size as f32).max(1e-3);
            let v = Vec3::new((1.0 - n_dot_v * n_dot_v).sqrt(), 0.0, n_dot_v);
            let (mut scale, mut bias) = (0.0, 0.0);
            for i in 0..samples {
                let h = importance_sample_ggx(hammersley(i, samples), n, roughness);
                let l = h * (2.0 * v.dot(h)) - v;
                let n_dot_l = l.z.max(0.0);
                let n_dot_h = h.z.max(0.0);
                let v_dot_h = v.dot(h).max(0.0);
                if n_dot_l > 0.0 {
                    let g = (n_dot_v / (n_dot_v * (1.0 - k) + k))
                        * (n_dot_l / (n_dot_l * (1.0 - k) + k));
                    let g_vis = g * v_dot_h / (n_dot_h * n_dot_v).max(1e-6);
                    let fc = (1.0 - v_dot_h).powi(5);
                    scale += (1.0 - fc) * g_vis;
                    bias += fc * g_vis;
                }
            }
            lut.push([scale / samples as f32, bias / samples as f32]);
        }
    }
    lut
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> EnvironmentSettings {
        EnvironmentSettings {
            skybox_size: 16,
            specular_size: 16,
            specular_mips: 5,
            samples: 32,
        }
    }

    fn constant(value: f32) -> HdrImage {
        HdrImage {
            width: 32,
            height: 16,
            rgb: vec![[value; 3]; 32 * 16],
        }
    }

    /// Bright above the horizon, dark below.
    fn sky() -> HdrImage {
        let (width, height) = (64, 32);
        let rgb = (0..width * height)
            .map(|i| {
                if i / width < height / 2 {
                    [2.0, 2.0, 2.0]
                } else {
                    [0.1, 0.1, 0.1]
                }
            })
            .collect();
        HdrImage { width, height, rgb }
    }

    #[test]
    fn cube_faces_and_coordinates_round_trip() {
        for face in 0..6 {
            for (u, v) in [(0.0, 0.0), (0.5, -0.25), (-0.9, 0.9)] {
                let d = face_direction(face, u, v);
                let (f, u2, v2) = face_coordinates(d);
                assert_eq!(f, face);
                assert!(
                    (u - u2).abs() < 1e-5 && (v - v2).abs() < 1e-5,
                    "{face} {u} {v}"
                );
            }
        }
        // The +Y face's top row looks towards -Z, like a skybox seen from inside.
        assert!(face_direction(2, 0.0, -1.0).z < 0.0);
    }

    #[test]
    fn equirectangular_sampling_follows_the_image_layout() {
        let image = sky();
        assert!(image.sample(Vec3::Y).x > 1.9);
        assert!(image.sample(Vec3::NEG_Y).x < 0.2);
        assert!(image.sample(Vec3::new(1.0, 0.3, 0.0)).x > 1.9);
    }

    #[test]
    fn constant_environments_light_evenly() {
        let environment = Environment::from_equirectangular(&constant(0.5), small());
        for n in [Vec3::X, Vec3::NEG_Y, Vec3::new(0.3, 0.8, -0.5).normalize()] {
            let e = environment.irradiance(n);
            assert!((e.x - 0.5).abs() < 0.01, "{n}: {e}");
        }
        for mip in &environment.specular {
            assert!(
                mip.texels.iter().all(|t| (t[0] - 0.5).abs() < 1e-3),
                "{mip:?}"
            );
        }
        assert!(
            environment
                .skybox
                .texels
                .iter()
                .all(|t| (t[0] - 0.5).abs() < 1e-5)
        );
    }

    #[test]
    fn a_bright_sky_lights_upward_surfaces_and_blurs_with_roughness() {
        let environment = Environment::from_equirectangular(&sky(), small());
        let (up, down) = (
            environment.irradiance(Vec3::Y).x,
            environment.irradiance(Vec3::NEG_Y).x,
        );
        assert!(up > 1.5 && down < 0.5, "{up} {down}");
        // Looking at the horizon: a mirror sees the sharp edge, a rough surface a blend.
        let horizon = Vec3::new(0.0, 0.05, -1.0).normalize();
        let sharp = environment.specular[0].sample(horizon).x;
        let rough = environment.specular[4].sample(horizon).x;
        assert!(sharp > 1.5, "{sharp}");
        assert!(rough < sharp && rough > 0.3, "{rough}");
        // Deterministic.
        assert_eq!(
            environment,
            Environment::from_equirectangular(&sky(), small())
        );
    }

    #[test]
    fn the_brdf_lut_stays_in_range() {
        let lut = brdf_lut(16, 64);
        for &[scale, bias] in &lut {
            assert!((0.0..=1.0).contains(&scale) && (0.0..=1.0).contains(&bias));
            assert!(scale + bias <= 1.0 + 1e-3);
        }
        // Smooth, head-on: nearly all energy in the scale term.
        let [scale, bias] = lut[15];
        assert!(scale > 0.9 && bias < 0.05, "{scale} {bias}");
    }
}
