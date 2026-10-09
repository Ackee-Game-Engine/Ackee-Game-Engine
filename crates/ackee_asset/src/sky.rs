//! Sky assets (Phase 50, ADR 0087): an image sky with its rotation, tint, exposure and sun,
//! cooked into image-based lighting.
//!
//! A `*.sky.ron` names an image (an equirectangular `.hdr` or `.exr`, or six square faces) and
//! says how to show it:
//!
//! ```ron
//! (
//!     image: "skies/meadow_4k.exr",
//!     rotation: 120.0,
//!     exposure: Lux(30000.0),
//!     backdrop_size: 1024,
//!     sun: Extract,
//! )
//! ```
//!
//! - **Exposure** is an EV offset (`Ev(1.0)` doubles it) or a target illuminance: the cook
//!   integrates what the sky (its sun included) puts on an upward-facing surface and scales the
//!   image to give `Lux(…)`, so an HDRI whose values run 0–5 and one that runs 0–100,000 light a
//!   scene alike. The cooked sky is in the renderer's units, where 1 is a kilolux.
//! - **The sun** can be found in the image (`Extract`): its brightest region, by a threshold
//!   over the rest of the sky, gives a direction, a colour and an illuminance from the energy
//!   above the threshold, and that energy is clamped out of the lighting so the scene's sun
//!   light does not count it twice ([`CookedSky::sun`]).
//!
//! Everything is computed on fixed grids in a set order, as the rest of the environment cook
//! is, so a sky cooks to the same bytes on every machine that computes floats the same way. A
//! scene's plain `environment.skybox: "x.hdr"` is a sky with every default, and cooks exactly
//! as it always did.

use std::f32::consts::PI;
use std::path::Path;

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::environment::{CubeMap, Environment, EnvironmentSettings, HdrImage, face_direction};

/// The largest backdrop face the Full tier draws.
pub const MAX_BACKDROP_SIZE: u32 = 4096;
/// The face size of the coarsest cube a sky is cooked into, for the clamp's margin.
const MEASURE_SIZE: u32 = 128;
/// Luminance weights (Rec. 709), the renderer's.
const LUMA: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);

fn luminance(c: Vec3) -> f32 {
    c.dot(LUMA)
}

/// Where the image is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SkyImage {
    /// An equirectangular image, relative to the sky file.
    Equirectangular(String),
    /// Six square faces, +X, -X, +Y, -Y, +Z, -Z, each relative to the sky file.
    Faces([String; 6]),
}

/// How bright the sky is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum SkyExposure {
    /// Stops over the image's own values.
    Ev(f32),
    /// The illuminance the sky (sun included) gives an upward-facing surface, in lux.
    Lux(f32),
}

impl Default for SkyExposure {
    fn default() -> Self {
        Self::Ev(0.0)
    }
}

/// Where the sky's sun comes from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum SunMode {
    /// No sun: the image lights the scene as it is.
    #[default]
    None,
    /// Found in the image and clamped out of the lighting.
    Extract,
    /// Given: the direction towards the sun, its colour and its illuminance in lux. Nothing is
    /// clamped.
    Manual {
        direction: [f32; 3],
        color: [f32; 3],
        illuminance: f32,
    },
}

/// A `*.sky.ron`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkyAsset {
    pub image: SkyImage,
    /// Degrees around +Y, turning the image towards +X from -Z.
    pub rotation: f32,
    /// Multiplies the image.
    pub tint: [f32; 3],
    /// 0 is grey, 1 the image, above 1 more vivid.
    pub saturation: f32,
    pub exposure: SkyExposure,
    /// The backdrop's face size (up to [`MAX_BACKDROP_SIZE`]).
    pub backdrop_size: u32,
    /// The specular cube's sharpest face size, its mips and the samples a texel.
    pub specular_size: u32,
    pub specular_mips: u32,
    pub samples: u32,
    pub sun: SunMode,
}

impl Default for SkyAsset {
    fn default() -> Self {
        let lighting = EnvironmentSettings::default();
        Self {
            image: SkyImage::Equirectangular(String::new()),
            rotation: 0.0,
            tint: [1.0; 3],
            saturation: 1.0,
            exposure: SkyExposure::default(),
            backdrop_size: lighting.skybox_size,
            specular_size: lighting.specular_size,
            specular_mips: lighting.specular_mips,
            samples: lighting.samples,
            sun: SunMode::None,
        }
    }
}

impl SkyAsset {
    /// The sky a scene's plain `skybox: "x.hdr"` means.
    pub fn image(path: &str) -> Self {
        Self {
            image: SkyImage::Equirectangular(path.to_owned()),
            ..Default::default()
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let asset: Self = ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
            .from_str(text)
            .map_err(|e| e.to_string())?;
        asset.check()?;
        Ok(asset)
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .expect("a sky asset serializes")
    }

    fn check(&self) -> Result<(), String> {
        if matches!(&self.image, SkyImage::Equirectangular(path) if path.is_empty()) {
            return Err("a sky needs an `image`".into());
        }
        if self.backdrop_size == 0 || self.backdrop_size > MAX_BACKDROP_SIZE {
            return Err(format!(
                "`backdrop_size` is 1 to {MAX_BACKDROP_SIZE}, not {}",
                self.backdrop_size
            ));
        }
        if self.specular_size == 0 || self.specular_mips == 0 || self.samples == 0 {
            return Err("`specular_size`, `specular_mips` and `samples` are at least 1".into());
        }
        if let SkyExposure::Lux(lux) = self.exposure
            && !(lux.is_finite() && lux > 0.0)
        {
            return Err(format!("`Lux({lux})` is not a positive illuminance"));
        }
        Ok(())
    }

    fn settings(&self) -> EnvironmentSettings {
        EnvironmentSettings {
            skybox_size: self.backdrop_size,
            specular_size: self.specular_size,
            specular_mips: self.specular_mips,
            samples: self.samples,
        }
    }

    /// Whether this is the plain sky an image alone means, which cooks exactly as an image.
    fn is_plain(&self) -> bool {
        let plain = Self {
            image: self.image.clone(),
            ..Default::default()
        };
        *self == plain
    }
}

/// The sun a sky has: the direction towards it, its colour (luminance 1) and its illuminance on
/// a surface facing it, in the sky's exposed units -- kilolux when the sky's exposure is in
/// lux, as a directional light's `intensity` is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkySun {
    pub direction: Vec3,
    pub color: Vec3,
    pub illuminance: f32,
}

/// A cooked sky.
#[derive(Debug, Clone, PartialEq)]
pub struct CookedSky {
    pub environment: Environment,
    /// What the image was multiplied by (the exposure and calibration).
    pub scale: f32,
    pub sun: Option<SkySun>,
}

/// The image a sky reads, by direction.
#[derive(Debug, Clone)]
pub enum SkySource {
    Equirectangular(HdrImage),
    Cube(CubeMap),
}

impl SkySource {
    pub fn sample(&self, direction: Vec3) -> Vec3 {
        match self {
            Self::Equirectangular(image) => image.sample(direction),
            Self::Cube(cube) => cube.sample(direction),
        }
    }

    /// Six square images as a cube map.
    pub fn from_faces(faces: &[HdrImage; 6]) -> Result<Self, String> {
        let size = faces[0].width;
        if faces.iter().any(|f| f.width != size || f.height != size) {
            return Err("a sky's six faces are squares of one size".into());
        }
        let texels = faces.iter().flat_map(|f| f.rgb.iter().copied()).collect();
        Ok(Self::Cube(CubeMap { size, texels }))
    }
}

/// Reads a sky asset's image from beside the sky file.
pub fn load_source(asset: &SkyAsset, sky_file: &Path) -> Result<SkySource, String> {
    let dir = sky_file.parent().unwrap_or(Path::new("."));
    let read = |name: &str| -> Result<HdrImage, String> {
        let path = dir.join(name);
        let bytes = ackee_vfs::read(&path).map_err(|e| format!("`{}`: {e}", path.display()))?;
        HdrImage::decode(&bytes).map_err(|e| format!("`{}`: {e}", path.display()))
    };
    match &asset.image {
        SkyImage::Equirectangular(name) => Ok(SkySource::Equirectangular(read(name)?)),
        SkyImage::Faces(names) => {
            let faces = [
                read(&names[0])?,
                read(&names[1])?,
                read(&names[2])?,
                read(&names[3])?,
                read(&names[4])?,
                read(&names[5])?,
            ];
            SkySource::from_faces(&faces)
        }
    }
}

/// Illuminance a cube of radiance gives a surface facing `normal`: the integral of radiance
/// times the cosine over the hemisphere.
pub fn illuminance(cube: &CubeMap, normal: Vec3) -> Vec3 {
    let mut sum = Vec3::ZERO;
    for face in 0..6 {
        for y in 0..cube.size {
            for x in 0..cube.size {
                let (u, v) = CubeMap::texel_coordinates(cube.size, x, y);
                let d = face_direction(face, u, v).normalize();
                let cos = d.dot(normal);
                if cos > 0.0 {
                    sum +=
                        cube.texel(face, x, y) * cos * CubeMap::texel_solid_angle(cube.size, u, v);
                }
            }
        }
    }
    sum
}

impl SkySource {
    /// Every texel of the image as it is stored: its direction, its radiance and the solid
    /// angle it covers. What the cook integrates, so a sun a few texels across is measured
    /// whole rather than sampled at a coarser grid's centres.
    pub fn texels(&self, mut f: impl FnMut(Vec3, Vec3, f32)) {
        match self {
            Self::Equirectangular(image) => {
                let (w, h) = (image.width, image.height);
                let (dl, dp) = (2.0 * PI / w as f32, PI / h as f32);
                for y in 0..h {
                    let latitude = (0.5 - (y as f32 + 0.5) / h as f32) * PI;
                    let solid_angle = latitude.cos() * dl * dp;
                    for x in 0..w {
                        let longitude = ((x as f32 + 0.5) / w as f32 - 0.5) * 2.0 * PI;
                        let d = Vec3::new(
                            latitude.cos() * longitude.sin(),
                            latitude.sin(),
                            -latitude.cos() * longitude.cos(),
                        );
                        f(d, Vec3::from(image.rgb[(y * w + x) as usize]), solid_angle);
                    }
                }
            }
            Self::Cube(cube) => {
                for face in 0..6 {
                    for y in 0..cube.size {
                        for x in 0..cube.size {
                            let (u, v) = CubeMap::texel_coordinates(cube.size, x, y);
                            let d = face_direction(face, u, v).normalize();
                            f(
                                d,
                                cube.texel(face, x, y),
                                CubeMap::texel_solid_angle(cube.size, u, v),
                            );
                        }
                    }
                }
            }
        }
    }
}

/// A sun found in a sky: the light, the luminance it was clamped to and how far from its
/// direction the clamp reaches.
#[derive(Debug, Clone, Copy)]
struct FoundSun {
    sun: SkySun,
    level: f32,
    radius: f32,
}

/// The sun in `texels` (direction, radiance, solid angle, in the sky's frame): texels far above
/// the rest of the sky, their energy above that level and its direction.
fn find_sun(texels: &[(Vec3, Vec3, f32)]) -> Option<FoundSun> {
    let mut luminances: Vec<f32> = texels.iter().map(|t| luminance(t.1)).collect();
    let peak = luminances.iter().copied().fold(0.0f32, f32::max);
    luminances.sort_by(f32::total_cmp);
    let median = luminances[luminances.len() / 2];
    // The sun is a small region tens of times brighter than the sky around it; a sky without
    // one has nothing that far above its median.
    let level = (median * 20.0).max(peak * 0.02);
    if peak <= level || peak <= 0.0 {
        return None;
    }
    let mut energy = Vec3::ZERO;
    let mut weighted = Vec3::ZERO;
    for &(d, radiance, solid_angle) in texels {
        let l = luminance(radiance);
        if l > level {
            let above = radiance * ((l - level) / l) * solid_angle;
            energy += above;
            weighted += d * luminance(above);
        }
    }
    let direction = weighted.normalize_or_zero();
    let illuminance = luminance(energy);
    if direction == Vec3::ZERO || illuminance <= 0.0 {
        return None;
    }
    // How far the bright region reaches from its centre, so the clamp covers all of it, and
    // a little more for the coarser texels of the cubes it is cooked into.
    let radius = texels
        .iter()
        .filter(|t| luminance(t.1) > level)
        .map(|t| t.0.dot(direction).clamp(-1.0, 1.0).acos())
        .fold(0.0f32, f32::max)
        + 2.0 / MEASURE_SIZE as f32;
    Some(FoundSun {
        sun: SkySun {
            direction,
            color: energy / illuminance,
            illuminance,
        },
        level,
        radius,
    })
}

/// What the cook works out before it draws anything: the sun and the exposure.
struct Measured {
    found: Option<FoundSun>,
    sun: Option<SkySun>,
    scale: f32,
}

fn measure(asset: &SkyAsset, source: &SkySource) -> Measured {
    let rotation = Quat::from_rotation_y(asset.rotation.to_radians());
    let colour = colour(asset);
    // The image's own texels, turned and coloured into the sky's frame.
    let mut texels = Vec::new();
    let inverse = rotation.inverse();
    source.texels(|n, c, w| texels.push((inverse * n, colour(c), w)));
    let found = match asset.sun {
        SunMode::Extract => find_sun(&texels),
        _ => None,
    };
    let mut sun = match asset.sun {
        SunMode::Extract => found.map(|f| f.sun),
        SunMode::Manual {
            direction,
            color,
            illuminance,
        } => Some(SkySun {
            direction: Vec3::from(direction).normalize_or(Vec3::Y),
            color: Vec3::from(color) / luminance(Vec3::from(color)).max(1e-6),
            illuminance,
        }),
        SunMode::None => None,
    };
    let scale = match asset.exposure {
        SkyExposure::Ev(ev) => 2f32.powf(ev),
        SkyExposure::Lux(target) => {
            let sky: f32 = texels
                .iter()
                .map(|&(d, c, w)| luminance(clamp(found, d, c)) * d.y.max(0.0) * w)
                .sum();
            let from_sun = sun.map_or(0.0, |s| s.illuminance * s.direction.y.max(0.0));
            // The renderer's units are kilolux: a directional light's `intensity`, and a sky
            // value of 1 lighting like one.
            target / 1000.0 / (sky + from_sun).max(1e-6)
        }
    };
    if let Some(sun) = &mut sun {
        sun.illuminance *= scale;
    }
    Measured { found, sun, scale }
}

/// The asset's tint and saturation.
fn colour(asset: &SkyAsset) -> impl Fn(Vec3) -> Vec3 + use<> {
    let tint = Vec3::from(asset.tint);
    let saturation = asset.saturation;
    move |c: Vec3| {
        let grey = luminance(c);
        (Vec3::splat(grey) + (c - Vec3::splat(grey)) * saturation).max(Vec3::ZERO) * tint
    }
}

/// The sun's region clamped to the level it was found above.
fn clamp(found: Option<FoundSun>, d: Vec3, c: Vec3) -> Vec3 {
    match found {
        Some(f) => {
            let l = luminance(c);
            if l > f.level && d.dot(f.sun.direction).clamp(-1.0, 1.0).acos() <= f.radius {
                c * (f.level / l)
            } else {
                c
            }
        }
        None => c,
    }
}

/// The sky's sun, exposed, without cooking its lighting: what a tool needs to light a scene to
/// match it.
pub fn sun(asset: &SkyAsset, source: &SkySource) -> Option<SkySun> {
    measure(asset, source).sun
}

/// Cooks a sky from its image.
pub fn cook(asset: &SkyAsset, source: &SkySource) -> CookedSky {
    let settings = asset.settings();
    if asset.is_plain()
        && let SkySource::Equirectangular(image) = source
    {
        // Exactly the cook a plain `skybox` always had.
        return CookedSky {
            environment: Environment::from_equirectangular(image, settings),
            scale: 1.0,
            sun: None,
        };
    }
    let Measured { found, sun, scale } = measure(asset, source);
    let rotation = Quat::from_rotation_y(asset.rotation.to_radians());
    let colour = colour(asset);
    let lit = |d: Vec3| clamp(found, d, colour(source.sample(rotation * d)));
    CookedSky {
        environment: Environment::from_fn(|d| lit(d) * scale, settings),
        scale,
        sun,
    }
}

/// The same sky drawn by an equirectangular image of its own, for checks: `f` at each texel's
/// direction.
pub fn equirectangular(width: u32, height: u32, f: impl Fn(Vec3) -> Vec3) -> HdrImage {
    let mut rgb = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            let u = (x as f32 + 0.5) / width as f32;
            let v = (y as f32 + 0.5) / height as f32;
            let longitude = (u - 0.5) * 2.0 * PI;
            let latitude = (0.5 - v) * PI;
            let d = Vec3::new(
                latitude.cos() * longitude.sin(),
                latitude.sin(),
                -latitude.cos() * longitude.cos(),
            );
            rgb.push(f(d).to_array());
        }
    }
    HdrImage { width, height, rgb }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assets_parse_and_check() {
        let asset = SkyAsset::parse(
            r#"(image: "skies/a.exr", rotation: 90.0, exposure: Lux(20000.0), sun: Extract)"#,
        )
        .unwrap();
        assert_eq!(asset.exposure, SkyExposure::Lux(20000.0));
        assert_eq!(SkyAsset::parse(&asset.to_ron()).unwrap(), asset);
        assert!(SkyAsset::parse("()").unwrap_err().contains("image"));
        assert!(
            SkyAsset::parse(r#"(image: "a.hdr", backdrop_size: 8192)"#)
                .unwrap_err()
                .contains("backdrop_size")
        );
        let faces = SkyAsset::parse(
            r#"(image: ["px.hdr", "nx.hdr", "py.hdr", "ny.hdr", "pz.hdr", "nz.hdr"])"#,
        )
        .unwrap();
        assert!(matches!(faces.image, SkyImage::Faces(_)));
        assert!(SkyAsset::image("a.hdr").is_plain());
    }

    #[test]
    fn the_sample_directions_round_trip() {
        // `equirectangular` writes the direction `HdrImage::sample` reads at each texel.
        let image = equirectangular(64, 32, |d| d * 0.5 + Vec3::splat(0.5));
        for d in [Vec3::X, Vec3::NEG_Z, Vec3::new(0.3, 0.5, 0.8).normalize()] {
            let got = (image.sample(d) - Vec3::splat(0.5)) * 2.0;
            assert!(got.distance(d) < 0.08, "{d} read back as {got}");
        }
    }
}
