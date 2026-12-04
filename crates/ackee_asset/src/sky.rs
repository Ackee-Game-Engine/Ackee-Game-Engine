//! Sky assets (Phase 50, ADR 0087): an image sky with its rotation, tint, exposure, sun and
//! ground, cooked into a backdrop and image-based lighting.
//!
//! A `*.sky.ron` names an image (an equirectangular `.hdr` or `.exr`, a cube map in a `.ktx2`
//! or `.dds`, or six square faces) and says how to show it:
//!
//! ```ron
//! (
//!     image: "skies/meadow_4k.exr",
//!     rotation: 120.0,
//!     exposure: Lux(30000.0),
//!     backdrop_size: 1024,
//!     sun: Extract,
//!     ground: Some((shape: Dome, radius: 150.0, capture_height: 1.7)),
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
//!   light does not count it twice ([`CookedSky::sun`]). The backdrop keeps it: the sun is
//!   seen in the sky and lit by the light, once each.
//! - **The tint** is not baked: the renderer multiplies the backdrop and the lighting by it
//!   ([`CookedSky::tint`]), so a tool can change it live. It is measured with, so a tinted sky
//!   calibrated to a lux value gives that value.
//! - **The backdrop** is cooked a face at a time to `backdrop_size` (up to 4096 a face) with
//!   its mips, as BC6H when the cook compresses ([`cook_with`]) and as half floats otherwise.
//! - **The ground** (50c) projects the lower half of the image onto a plane at the height the
//!   photograph was taken from, so a camera that walks away from the capture point sees the
//!   ground come towards it rather than slide with it.
//!
//! Everything is computed on fixed grids in a set order, as the rest of the environment cook
//! is, so a sky cooks to the same bytes on every machine that computes floats the same way. A
//! scene's plain `environment.skybox: "x.hdr"` is a sky with every default, and cooks exactly
//! as it always did.

use std::f32::consts::PI;
use std::path::Path;

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use ackee_gpu_jobs::{Equivalence, GpuJobs, Ran, Task, ToolDevice};

use crate::cooked_texture::{CookedTexture, GPU_BLOCK_PSNR, TextureEncoding};
use crate::environment::{CubeMap, Environment, EnvironmentSettings, HdrImage, face_direction};
use crate::mesh::ImageData;

/// The largest backdrop face the Full tier draws.
pub const MAX_BACKDROP_SIZE: u32 = 4096;
/// The largest backdrop face the Downlevel tier uploads: the cooked mips above it are left
/// out. A 1024 face is a texel every 0.09 degrees, and half floats of it are 50 MB, which a
/// 4 GB card running the Downlevel tier can afford beside a game.
pub const DOWNLEVEL_MAX_BACKDROP_SIZE: u32 = 1024;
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
    /// One file, relative to the sky file: an equirectangular `.hdr` or `.exr`, or a cube map
    /// (or an equirectangular image) in a `.ktx2` or `.dds`.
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
    /// No sun: the image lights the scene as it is, and the scene's sun light is its own.
    #[default]
    None,
    /// Found in the image and clamped out of the lighting. The scene's sun light follows it.
    Extract,
    /// Given: the direction towards the sun, its colour and its illuminance in lux, whatever
    /// the sky's exposure. Nothing is clamped. The scene's sun light follows it.
    Manual {
        direction: [f32; 3],
        color: [f32; 3],
        illuminance: f32,
    },
}

/// What the image's ground is projected onto (Phase 50c).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GroundShape {
    /// A hemisphere over the ground: the horizon comes in as the camera walks towards it.
    #[default]
    Dome,
    /// A wall round the ground, as high as it needs to be: the horizon keeps its height.
    Cylinder,
}

/// The ground of a sky's image, projected so the scene stands on it, as Unreal's HDRI Backdrop
/// projects it (Phase 50c).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkyGround {
    pub shape: GroundShape,
    /// How far the ground reaches from `origin` before it meets the dome or the wall, in
    /// metres: about how far away the image's horizon features were.
    pub radius: f32,
    /// How high above the ground the photograph was taken, in metres: a tripod's 1.7.
    pub capture_height: f32,
    /// The point on the ground under the camera that took it, in the scene.
    pub origin: [f32; 3],
    /// How far before `radius` the projected ground fades into the image as it is, in metres,
    /// so the horizon is the photograph's own.
    pub blend: f32,
    /// How dark the scene's shadows are on it, 0 to 1: 1 takes away the sun's whole share of
    /// the ground's light, as a real shadow would. The Downlevel tier draws none.
    pub shadows: f32,
}

impl Default for SkyGround {
    fn default() -> Self {
        Self {
            shape: GroundShape::Dome,
            radius: 150.0,
            capture_height: 1.7,
            origin: [0.0; 3],
            blend: 40.0,
            shadows: 1.0,
        }
    }
}

/// A `*.sky.ron`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkyAsset {
    pub image: SkyImage,
    /// Degrees around +Y, turning the image towards +X from -Z.
    pub rotation: f32,
    /// Multiplies the image. Applied by the renderer, not baked.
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
    /// The image's ground projected under the scene (Phase 50c), or `None` for a sky at
    /// infinity in every direction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ground: Option<SkyGround>,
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
            ground: None,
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

    /// Whether the asset's values are ones it can be cooked with.
    pub fn check(&self) -> Result<(), String> {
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
        if self.tint.iter().any(|t| !(t.is_finite() && *t >= 0.0)) {
            return Err("`tint` is three numbers of at least 0".into());
        }
        if let Some(ground) = &self.ground
            && !(ground.radius > 0.0
                && ground.radius.is_finite()
                && ground.capture_height > 0.0
                && ground.capture_height < ground.radius
                && ground.blend >= 0.0)
        {
            return Err(
                "a ground has a positive `radius`, a `capture_height` above the ground and \
                 below the radius, and a `blend` of at least 0"
                    .into(),
            );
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

/// The sun a sky has: the direction towards it (in the sky's own frame, before a run-time
/// turn), its colour (luminance 1) and its illuminance on a surface facing it, in kilolux --
/// the unit of a directional light's `intensity` -- when the sky's exposure is in lux or the
/// sun was given, and in the image's own units times its EV otherwise.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkySun {
    pub direction: Vec3,
    pub color: Vec3,
    pub illuminance: f32,
}

/// What a sky says about the scene's sun light (Phase 50b): the light a run-time change of
/// sky moves and re-lights to match.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum SkyLight {
    /// Nothing: `sun: None`, or a plain image. The scene's sun is its own.
    #[default]
    Untouched,
    /// The sun light is this sun.
    Sun(SkySun),
    /// The sky was asked for its sun and has none, an overcast image: the sun light goes out.
    Dark,
}

/// A sky's backdrop: six faces with their mips (Phase 50a), BC6H or half floats.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backdrop {
    /// +X, -X, +Y, -Y, +Z, -Z, each square, the same size and encoding.
    pub faces: Vec<CookedTexture>,
}

impl Backdrop {
    /// Texels across a face of the top level.
    pub fn size(&self) -> u32 {
        self.faces.first().map_or(0, |f| f.width)
    }

    pub fn encoding(&self) -> TextureEncoding {
        self.faces
            .first()
            .map_or(TextureEncoding::Rgba16f, |f| f.encoding)
    }

    pub fn levels(&self) -> usize {
        self.faces.first().map_or(0, |f| f.levels.len())
    }

    /// The level whose faces are the largest at most `max_size` across.
    pub fn level_for(&self, max_size: u32) -> usize {
        let mut level = 0;
        while level + 1 < self.levels() && (self.size() >> level) > max_size {
            level += 1;
        }
        level
    }

    /// A level as a float cube map, for checks and previews.
    pub fn cube(&self, level: usize) -> CubeMap {
        let size = (self.size() >> level).max(1);
        let texels = self
            .faces
            .iter()
            .flat_map(|face| face.decode_level_rgb32f(level))
            .collect();
        CubeMap { size, texels }
    }

    /// Checks that it is six square faces of one size and encoding.
    pub fn validate(&self) -> Result<(), String> {
        if self.faces.len() != 6 {
            return Err(format!("a backdrop has 6 faces, not {}", self.faces.len()));
        }
        let first = &self.faces[0];
        for face in &self.faces {
            face.validate()?;
            if face.width != face.height
                || face.width != first.width
                || face.encoding != first.encoding
                || !face.encoding.is_float()
            {
                return Err("a backdrop's faces are square floats of one size".into());
            }
        }
        Ok(())
    }
}

/// A cooked sky.
#[derive(Debug, Clone, PartialEq)]
pub struct CookedSky {
    /// The lighting: the specular cube and the irradiance, with the sun clamped out of them
    /// where it was extracted. For a sky asset its `skybox` is a small copy of the backdrop, for
    /// what samples it on the CPU; for a plain image it is the backdrop the renderer draws.
    pub environment: Environment,
    /// The backdrop the renderer draws, for a sky asset. `None` draws `environment.skybox`.
    pub backdrop: Option<Backdrop>,
    /// What the image was multiplied by (the exposure and calibration).
    pub scale: f32,
    pub sun: Option<SkySun>,
    /// What the scene's sun light does when this sky arrives.
    pub light: SkyLight,
    /// The renderer multiplies the backdrop and the lighting by it.
    pub tint: [f32; 3],
    pub ground: Option<SkyGround>,
}

impl CookedSky {
    /// A plain image's sky: its environment, and nothing else.
    pub fn plain(environment: Environment) -> Self {
        Self {
            environment,
            backdrop: None,
            scale: 1.0,
            sun: None,
            light: SkyLight::Untouched,
            tint: [1.0; 3],
            ground: None,
        }
    }

    /// The backdrop's face size as drawn.
    pub fn backdrop_size(&self) -> u32 {
        self.backdrop
            .as_ref()
            .map_or(self.environment.skybox.size, Backdrop::size)
    }
}

/// Radiance by direction, for [`SkySource::Function`].
pub type SkyFunction = std::sync::Arc<dyn Fn(Vec3) -> Vec3 + Send + Sync>;

/// The image a sky reads, by direction.
#[derive(Clone)]
pub enum SkySource {
    Equirectangular(HdrImage),
    Cube(CubeMap),
    /// A sky given as radiance by direction: one a tool computes rather than loads, and the
    /// tests' analytic skies, which can carry more detail than any image of them would. It is
    /// measured on a [`FUNCTION_GRID`] grid.
    Function(SkyFunction),
}

/// The equirectangular grid a [`SkySource::Function`] is measured on, its width (it is half as
/// high).
pub const FUNCTION_GRID: u32 = 1024;

impl std::fmt::Debug for SkySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Equirectangular(image) => f.debug_tuple("Equirectangular").field(image).finish(),
            Self::Cube(cube) => f.debug_tuple("Cube").field(cube).finish(),
            Self::Function(_) => f.write_str("Function"),
        }
    }
}

impl SkySource {
    pub fn sample(&self, direction: Vec3) -> Vec3 {
        match self {
            Self::Equirectangular(image) => image.sample(direction),
            Self::Cube(cube) => cube.sample(direction),
            Self::Function(f) => f(direction.normalize_or(Vec3::NEG_Z)),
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

    /// A file's bytes as a sky's image: a KTX2 or DDS (a cube map or an image) by its name, or
    /// any image format `image` reads (`.hdr`, `.exr`).
    pub fn decode(name: &str, bytes: &[u8]) -> Result<Self, String> {
        use crate::sky_image::{ContainerImage, decode_dds, decode_ktx2};
        let lower = name.to_ascii_lowercase();
        let container = if lower.ends_with(".ktx2") {
            Some(decode_ktx2(bytes)?)
        } else if lower.ends_with(".dds") {
            Some(decode_dds(bytes)?)
        } else {
            None
        };
        Ok(match container {
            Some(ContainerImage::Cube(cube)) => Self::Cube(cube),
            Some(ContainerImage::Flat(image)) => Self::Equirectangular(image),
            None => Self::Equirectangular(HdrImage::decode(bytes)?),
        })
    }
}

/// Reads a sky asset's image from beside the sky file.
pub fn load_source(asset: &SkyAsset, sky_file: &Path) -> Result<SkySource, String> {
    let dir = sky_file.parent().unwrap_or(Path::new("."));
    let read = |name: &str| -> Result<Vec<u8>, String> {
        let path = dir.join(name);
        ackee_vfs::read(&path).map_err(|e| format!("`{}`: {e}", path.display()))
    };
    match &asset.image {
        SkyImage::Equirectangular(name) => {
            SkySource::decode(name, &read(name)?).map_err(|e| format!("`{name}`: {e}"))
        }
        SkyImage::Faces(names) => {
            let face = |name: &str| -> Result<HdrImage, String> {
                match SkySource::decode(name, &read(name)?).map_err(|e| format!("`{name}`: {e}"))? {
                    SkySource::Equirectangular(image) => Ok(image),
                    _ => Err(format!("`{name}` is a cube map, not one face")),
                }
            };
            let faces = [
                face(&names[0])?,
                face(&names[1])?,
                face(&names[2])?,
                face(&names[3])?,
                face(&names[4])?,
                face(&names[5])?,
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
            Self::Function(radiance) => {
                let (w, h) = (FUNCTION_GRID, FUNCTION_GRID / 2);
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
                        f(d, radiance(d), solid_angle);
                    }
                }
            }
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
    let level = sun_level(peak, median)?;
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
    found_sun(level, energy, weighted, |direction| {
        texels
            .iter()
            .filter(|t| luminance(t.1) > level)
            .map(|t| t.0.dot(direction).clamp(-1.0, 1.0).acos())
            .fold(0.0f32, f32::max)
    })
}

/// The level a sun is found above, from a sky's brightest and median luminance: `None` for a
/// sky without one.
fn sun_level(peak: f32, median: f32) -> Option<f32> {
    // The sun is a small region tens of times brighter than the sky around it; a sky without
    // one has nothing that far above its median.
    let level = (median * 20.0).max(peak * 0.02);
    if peak <= level || peak <= 0.0 {
        return None;
    }
    Some(level)
}

/// The sun from the energy above its level and that energy's luminance-weighted direction;
/// `reach` gives how far from the direction the bright region reaches, in radians.
fn found_sun(
    level: f32,
    energy: Vec3,
    weighted: Vec3,
    reach: impl FnOnce(Vec3) -> f32,
) -> Option<FoundSun> {
    let direction = weighted.normalize_or_zero();
    let illuminance = luminance(energy);
    if direction == Vec3::ZERO || illuminance <= 0.0 {
        return None;
    }
    // How far the bright region reaches from its centre, so the clamp covers all of it, and
    // a little more for the coarser texels of the cubes it is cooked into.
    let radius = reach(direction) + 2.0 / MEASURE_SIZE as f32;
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
    let tint = Vec3::from(asset.tint);
    // The image's own texels, turned and coloured into the sky's frame, tinted as they will
    // be drawn: the sun's colour and the calibration are of the sky the scene sees.
    let mut texels = Vec::new();
    let inverse = rotation.inverse();
    source.texels(|n, c, w| texels.push((inverse * n, colour(c) * tint, w)));
    let found = match asset.sun {
        SunMode::Extract => find_sun(&texels),
        _ => None,
    };
    let measured: Result<Measured, std::convert::Infallible> = exposed(asset, found, |found| {
        Ok(texels
            .iter()
            .map(|&(d, c, w)| luminance(clamp_level(found, d, c)) * d.y.max(0.0) * w)
            .sum())
    });
    match measured {
        Ok(measured) => measured,
    }
}

/// [`measure`] with an equirectangular image's texels measured on the GPU (Phase 57c): the
/// same quantities by the same arithmetic, summed in rows rather than in one run, and so held
/// to the CPU's within `gpu_sky`'s tolerances.
fn measure_gpu(
    jobs: &mut ackee_gpu_jobs::GpuJobs,
    asset: &SkyAsset,
    image: &HdrImage,
) -> Result<Measured, String> {
    let rotation = Quat::from_rotation_y(asset.rotation.to_radians());
    let passes = crate::gpu_sky::HdriPasses::new(
        image,
        rotation.inverse(),
        asset.saturation,
        Vec3::from(asset.tint),
    );
    let found = match asset.sun {
        SunMode::Extract => {
            let (peak, median) = passes.peak_and_median(jobs)?;
            match sun_level(peak, median) {
                Some(level) => {
                    let (energy, weighted) = passes.above(jobs, level)?;
                    let mut reach_error = None;
                    let found = found_sun(level, energy, weighted, |direction| {
                        passes.reach(jobs, level, direction).unwrap_or_else(|e| {
                            reach_error = Some(e);
                            0.0
                        })
                    });
                    if let Some(error) = reach_error {
                        return Err(error);
                    }
                    found
                }
                None => None,
            }
        }
        _ => None,
    };
    exposed(asset, found, |found| {
        passes.upper_hemisphere(jobs, found.map(|f| (f.level, f.sun.direction, f.radius)))
    })
}

/// The exposure scale and the sun's light, from the sun found (if any) and the upper
/// hemisphere's luminance integral with that sun clamped out, which `upper` gives when the
/// exposure asks for it.
fn exposed<E>(
    asset: &SkyAsset,
    found: Option<FoundSun>,
    upper: impl FnOnce(Option<FoundSun>) -> Result<f32, E>,
) -> Result<Measured, E> {
    let manual = match asset.sun {
        SunMode::Manual {
            direction,
            color,
            illuminance,
        } => Some(SkySun {
            direction: Vec3::from(direction).normalize_or(Vec3::Y),
            color: Vec3::from(color) / luminance(Vec3::from(color)).max(1e-6),
            // Given in lux whatever the exposure, and the renderer's unit is the kilolux.
            illuminance: illuminance.max(0.0) / 1000.0,
        }),
        _ => None,
    };
    let scale = match asset.exposure {
        SkyExposure::Ev(ev) => 2f32.powf(ev),
        SkyExposure::Lux(target) => {
            let sky: f32 = upper(found)?;
            // The renderer's units are kilolux: a directional light's `intensity`, and a sky
            // value of 1 lighting like one.
            let target = target / 1000.0;
            match (found, manual) {
                // The found sun is in the image's units and scales with it.
                (Some(found), _) => {
                    let from_sun = found.sun.illuminance * found.sun.direction.y.max(0.0);
                    target / (sky + from_sun).max(1e-6)
                }
                // A given sun is already in kilolux; the image makes up the rest, and never
                // less than a hundredth of the target, so a sun brighter than the whole
                // target does not leave a black sky.
                (None, Some(sun)) => {
                    let from_sun = sun.illuminance * sun.direction.y.max(0.0);
                    (target - from_sun).max(target * 0.01) / sky.max(1e-6)
                }
                (None, None) => target / sky.max(1e-6),
            }
        }
    };
    let sun = match (found, manual) {
        (Some(found), _) => Some(SkySun {
            illuminance: found.sun.illuminance * scale,
            ..found.sun
        }),
        (None, manual) => manual,
    };
    Ok(Measured { found, sun, scale })
}

/// The asset's saturation (its tint is the renderer's).
fn colour(asset: &SkyAsset) -> impl Fn(Vec3) -> Vec3 + use<> {
    let saturation = asset.saturation;
    move |c: Vec3| {
        let grey = luminance(c);
        (Vec3::splat(grey) + (c - Vec3::splat(grey)) * saturation).max(Vec3::ZERO)
    }
}

/// The sun's region clamped to the level it was found above.
fn clamp_level(found: Option<FoundSun>, d: Vec3, c: Vec3) -> Vec3 {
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

/// [`clamp_level`] for a texel before its tint: the test is on the tinted luminance, the
/// scale on the texel.
fn clamp_untinted(found: Option<FoundSun>, d: Vec3, c: Vec3, tint: Vec3) -> Vec3 {
    match found {
        Some(f) => {
            let l = luminance(c * tint);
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

/// What a sky asset does to the scene's sun light, without cooking it: the measuring pass
/// alone, for a world with nothing to draw the sky in that still keeps its sun where the sky
/// says (a headless run, a server).
pub fn light(asset: &SkyAsset, source: &SkySource) -> SkyLight {
    match asset.sun {
        SunMode::None => SkyLight::Untouched,
        _ => sun(asset, source).map_or(SkyLight::Dark, SkyLight::Sun),
    }
}

/// The light a sun mode and what was found make.
fn light_of(mode: SunMode, sun: Option<SkySun>) -> SkyLight {
    match mode {
        SunMode::None => SkyLight::Untouched,
        _ => sun.map_or(SkyLight::Dark, SkyLight::Sun),
    }
}

/// Cooks a sky from its image, its backdrop as half floats: a loose load, which has no time
/// for block compression.
pub fn cook(asset: &SkyAsset, source: &SkySource) -> CookedSky {
    cook_with(asset, source, false)
}

/// Cooks a sky from its image, its backdrop BC6H when `compress` (what `ackee cook` does).
pub fn cook_with(
    asset: &SkyAsset,
    source: &SkySource,
    compress: impl Into<crate::TextureTarget>,
) -> CookedSky {
    let compress = compress.into();
    let settings = asset.settings();
    if asset.is_plain()
        && let SkySource::Equirectangular(image) = source
    {
        // Exactly the cook a plain `skybox` always had.
        return CookedSky::plain(Environment::from_equirectangular(image, settings));
    }
    let Measured { found, sun, scale } = measure(asset, source);
    let rotation = Quat::from_rotation_y(asset.rotation.to_radians());
    let colour = colour(asset);
    let tint = Vec3::from(asset.tint);
    // The picture, sun and all: what the backdrop draws.
    let seen = |d: Vec3| colour(source.sample(rotation * d)) * scale;
    // The lighting, with the sun that is a light of its own taken out.
    let lit = |d: Vec3| clamp_untinted(found, d, colour(source.sample(rotation * d)), tint) * scale;
    // The lighting at its own sizes; its skybox a small copy of the picture, for whatever
    // samples a sky on the CPU (a baker, a preview).
    let environment = Environment::from_fns(
        seen,
        lit,
        EnvironmentSettings {
            skybox_size: asset.specular_size.min(asset.backdrop_size),
            ..settings
        },
    );
    // A face at a time, its rows on the engine's workers: a 4096 face is a quarter of a
    // gigabyte of floats before it is encoded, and six at once would be a gigabyte and a half.
    let size = asset.backdrop_size;
    let rows: Vec<u32> = (0..size).collect();
    let faces = (0..6)
        .map(|face| {
            let texels = ackee_core::tasks::par_chunks(&rows, 32, |_, rows| {
                rows.iter()
                    .flat_map(|&y| {
                        (0..size).map(move |x| {
                            seen(CubeMap::texel_direction(size, face, x, y))
                                .extend(1.0)
                                .to_array()
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .concat();
            CookedTexture::cook_float(size, size, texels, compress)
        })
        .collect();
    CookedSky {
        environment,
        backdrop: Some(Backdrop { faces }),
        scale,
        sun,
        light: light_of(asset.sun, sun),
        tint: asset.tint,
        ground: asset.ground,
    }
}

/// [`sun`] on the device asked for (Phase 57c): an equirectangular image's sun measured on
/// the GPU, held to the CPU's direction within `gpu_sky::SUN_DIRECTION_TOLERANCE_DEGREES` and
/// its illuminance within `gpu_sky::SUM_TOLERANCE`. Other sources are measured on the CPU.
pub fn sun_on(
    asset: &SkyAsset,
    source: &SkySource,
    device: ToolDevice,
    verify: bool,
) -> Result<(Option<SkySun>, Ran), String> {
    let SkySource::Equirectangular(image) = source else {
        return Ok((sun(asset, source), Ran::Cpu { reason: None }));
    };
    let compare = |a: &Option<SkySun>, b: &Option<SkySun>| suns_agree(a.as_ref(), b.as_ref());
    let task = Task {
        name: "sky sun",
        equivalence: Equivalence::Within(f64::from(
            crate::gpu_sky::SUN_DIRECTION_TOLERANCE_DEGREES,
        )),
        compare: &compare,
    };
    ackee_gpu_jobs::run(
        device,
        verify,
        &task,
        |jobs| sun_gpu(jobs, asset, image),
        || sun(asset, source),
    )
}

/// An equirectangular image's sun measured on a GPU the caller holds: the GPU half of
/// [`sun_on`].
pub fn sun_gpu(
    jobs: &mut GpuJobs,
    asset: &SkyAsset,
    image: &HdrImage,
) -> Result<Option<SkySun>, String> {
    measure_gpu(jobs, asset, image).map(|m| m.sun)
}

/// Whether two suns are the same within the GPU's tolerances: none for both, or directions
/// within `SUN_DIRECTION_TOLERANCE_DEGREES` and illuminances within `SUM_TOLERANCE`.
fn suns_agree(a: Option<&SkySun>, b: Option<&SkySun>) -> Result<(), String> {
    match (a, b) {
        (None, None) => Ok(()),
        (Some(a), Some(b)) => {
            let degrees = a.direction.angle_between(b.direction).to_degrees();
            if degrees.is_nan() || degrees > crate::gpu_sky::SUN_DIRECTION_TOLERANCE_DEGREES {
                return Err(format!("the sun points {degrees} degrees apart"));
            }
            let relative = f64::from((a.illuminance - b.illuminance).abs())
                / f64::from(b.illuminance.abs().max(f32::MIN_POSITIVE));
            if relative > crate::gpu_sky::SUM_TOLERANCE {
                return Err(format!(
                    "the sun's illuminance differs by {:.3}%",
                    relative * 100.0
                ));
            }
            Ok(())
        }
        _ => Err("one found a sun and the other did not".to_owned()),
    }
}

/// [`cook_with`] on the device asked for (Phase 57c): the HDRI measured, the specular cube
/// prefiltered, the irradiance projected and the backdrop block-compressed on the GPU, each
/// held to the CPU's within its tolerance ([`CookedSky::held_to`]). `auto` keeps the CPU,
/// whose bytes are the ones committed and hashed.
pub fn cook_with_on(
    asset: &SkyAsset,
    source: &SkySource,
    compress: impl Into<crate::TextureTarget>,
    device: ToolDevice,
    verify: bool,
) -> Result<(CookedSky, Ran), String> {
    let compress = compress.into();
    let compare = |a: &CookedSky, b: &CookedSky| a.held_to(b);
    let task = Task {
        name: "sky",
        equivalence: Equivalence::Within(crate::gpu_sky::SPECULAR_TOLERANCE),
        compare: &compare,
    };
    ackee_gpu_jobs::run(
        device,
        verify,
        &task,
        |jobs| cook_with_gpu(jobs, asset, source, compress),
        || cook_with(asset, source, compress),
    )
}

/// [`cook_with`] on a GPU the caller holds, with no fallback: the GPU half of
/// [`cook_with_on`]. A cube or function source is measured on the CPU; everything after the
/// measuring is the same either way.
pub fn cook_with_gpu(
    jobs: &mut GpuJobs,
    asset: &SkyAsset,
    source: &SkySource,
    compress: impl Into<crate::TextureTarget>,
) -> Result<CookedSky, String> {
    let compress = compress.into();
    let settings = asset.settings();
    if asset.is_plain()
        && let SkySource::Equirectangular(image) = source
    {
        let sky = |d: Vec3| image.sample(d);
        return Ok(CookedSky::plain(Environment::from_fns_gpu(
            jobs, sky, sky, settings,
        )?));
    }
    let Measured { found, sun, scale } = match source {
        SkySource::Equirectangular(image) => measure_gpu(jobs, asset, image)?,
        _ => measure(asset, source),
    };
    let rotation = Quat::from_rotation_y(asset.rotation.to_radians());
    let colour = colour(asset);
    let tint = Vec3::from(asset.tint);
    let seen = |d: Vec3| colour(source.sample(rotation * d)) * scale;
    let lit = |d: Vec3| clamp_untinted(found, d, colour(source.sample(rotation * d)), tint) * scale;
    let environment = Environment::from_fns_gpu(
        jobs,
        seen,
        lit,
        EnvironmentSettings {
            skybox_size: asset.specular_size.min(asset.backdrop_size),
            ..settings
        },
    )?;
    let size = asset.backdrop_size;
    let rows: Vec<u32> = (0..size).collect();
    let mut faces = Vec::with_capacity(6);
    for face in 0..6 {
        let texels = ackee_core::tasks::par_chunks(&rows, 32, |_, rows| {
            rows.iter()
                .flat_map(|&y| {
                    (0..size).map(move |x| {
                        seen(CubeMap::texel_direction(size, face, x, y))
                            .extend(1.0)
                            .to_array()
                    })
                })
                .collect::<Vec<_>>()
        })
        .concat();
        faces.push(CookedTexture::cook_float_gpu(
            jobs, size, size, texels, compress,
        )?);
    }
    Ok(CookedSky {
        environment,
        backdrop: Some(Backdrop { faces }),
        scale,
        sun,
        light: light_of(asset.sun, sun),
        tint: asset.tint,
        ground: asset.ground,
    })
}

impl CookedSky {
    /// How close this sky, cooked on the GPU, is to `reference`, the same sky cooked on the
    /// CPU: the specular cube as `gpu_sky::specular_held_to` holds it, the irradiance within `gpu_sky::SH_TOLERANCE` of its largest coefficient, the
    /// sun within `SUN_DIRECTION_TOLERANCE_DEGREES` and the exposure scale within
    /// `SUM_TOLERANCE`, the skybox the same, and the backdrop's faces within
    /// `GPU_BLOCK_PSNR` over their whole range.
    pub fn held_to(&self, reference: &CookedSky) -> Result<(), String> {
        use crate::gpu_sky::{
            SH_TOLERANCE, SUM_TOLERANCE, brightest, cube_difference, sh_difference,
            specular_held_to,
        };
        // The skybox is the CPU's picture at the exposure the GPU measured, within the
        // exposure's own tolerance.
        let skybox = cube_difference(
            std::slice::from_ref(&self.environment.skybox),
            std::slice::from_ref(&reference.environment.skybox),
            brightest(std::slice::from_ref(&reference.environment.skybox)),
        )?;
        if skybox > SUM_TOLERANCE {
            return Err(format!(
                "the skybox is {skybox:e} of its brightest from the CPU's"
            ));
        }
        specular_held_to(&self.environment.specular, &reference.environment.specular)?;
        let sh = sh_difference(
            &self.environment.irradiance,
            &reference.environment.irradiance,
        );
        if sh > SH_TOLERANCE {
            return Err(format!(
                "the irradiance is {sh:e} of its largest coefficient from the CPU's, past \
                 {SH_TOLERANCE:e}"
            ));
        }
        let scale = f64::from((self.scale - reference.scale).abs())
            / f64::from(reference.scale.abs().max(f32::MIN_POSITIVE));
        if scale > SUM_TOLERANCE {
            return Err(format!(
                "the exposure scale differs by {:.3}%",
                scale * 100.0
            ));
        }
        suns_agree(self.sun.as_ref(), reference.sun.as_ref())?;
        if std::mem::discriminant(&self.light) != std::mem::discriminant(&reference.light) {
            return Err("the sun light differs".to_owned());
        }
        match (&self.backdrop, &reference.backdrop) {
            (None, None) => Ok(()),
            (Some(a), Some(b)) => {
                for (face, (x, y)) in a.faces.iter().zip(&b.faces).enumerate() {
                    for level in 0..y.levels.len() {
                        let psnr = x.level_psnr(y, level);
                        if psnr < GPU_BLOCK_PSNR {
                            return Err(format!(
                                "backdrop face {face} level {level} is {psnr:.1} dB from the \
                                 CPU's, under {GPU_BLOCK_PSNR} dB"
                            ));
                        }
                    }
                }
                Ok(())
            }
            _ => Err("one has a backdrop and the other does not".to_owned()),
        }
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

/// A cooked sky as a 360° picture (Phase 50g): `width` × `width / 2`, equirectangular, its
/// tint applied, exposed by `ev` stops and tone mapped to sRGB. What the Library's preview and
/// MCP's `sky.preview` show, on the CPU so neither needs a GPU.
pub fn preview(sky: &CookedSky, width: u32, ev: f32) -> ImageData {
    let width = width.max(4);
    let height = width / 2;
    // A face a little finer than the picture's texels.
    let wanted = (width / 4).max(1);
    let cube = match &sky.backdrop {
        Some(backdrop) => backdrop.cube(backdrop.level_for(wanted.next_power_of_two())),
        None => sky.environment.skybox.clone(),
    };
    let gain = Vec3::from(sky.tint) * 2f32.powf(ev);
    let picture = equirectangular(width, height, |d| cube.sample(d) * gain);
    ImageData {
        width,
        height,
        rgba8: picture
            .rgb
            .iter()
            .flat_map(|&[r, g, b]| [tone(r), tone(g), tone(b), 255])
            .collect(),
    }
}

/// A sky as a picture looking out from the middle of it (Phase 50g): `yaw` degrees round from
/// -Z towards +X, `pitch` degrees up, a lens `fov` degrees high, its tint applied, exposed by
/// `ev` stops and tone mapped to sRGB. The 360° view a tool turns with the mouse.
pub fn view(
    sky: &CookedSky,
    yaw: f32,
    pitch: f32,
    fov: f32,
    size: (u32, u32),
    ev: f32,
) -> ImageData {
    let (width, height) = (size.0.max(1), size.1.max(1));
    let half = (fov.clamp(1.0, 170.0).to_radians() * 0.5).tan();
    // A face about as fine as the view's pixels.
    let wanted = ((height as f32 / (2.0 * half)) as u32)
        .max(1)
        .next_power_of_two();
    let cube = match &sky.backdrop {
        Some(backdrop) => backdrop.cube(backdrop.level_for(wanted)),
        None => sky.environment.skybox.clone(),
    };
    let turn = Quat::from_rotation_y(-yaw.to_radians()) * Quat::from_rotation_x(pitch.to_radians());
    let gain = Vec3::from(sky.tint) * 2f32.powf(ev);
    let aspect = width as f32 / height as f32;
    let mut rgba8 = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let ndc_x = (x as f32 + 0.5) / width as f32 * 2.0 - 1.0;
            let ndc_y = 1.0 - (y as f32 + 0.5) / height as f32 * 2.0;
            let d = turn * Vec3::new(ndc_x * half * aspect, ndc_y * half, -1.0).normalize();
            let c = cube.sample(d) * gain;
            rgba8.extend([tone(c.x), tone(c.y), tone(c.z), 255]);
        }
    }
    ImageData {
        width,
        height,
        rgba8,
    }
}

/// A plain filmic curve (Reinhard on luminance would grey a sunset), then sRGB, to eight bits.
fn tone(v: f32) -> u8 {
    let v = v.max(0.0);
    let mapped = v / (1.0 + v);
    let srgb = if mapped <= 0.003_130_8 {
        mapped * 12.92
    } else {
        1.055 * mapped.powf(1.0 / 2.4) - 0.055
    };
    (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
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
        // A ground, with its defaults filled in, round-trips; a nonsense one is refused.
        let grounded =
            SkyAsset::parse(r#"(image: "a.hdr", ground: Some((shape: Cylinder, radius: 80.0)))"#)
                .unwrap();
        let ground = grounded.ground.unwrap();
        assert_eq!(ground.shape, GroundShape::Cylinder);
        assert_eq!(ground.capture_height, 1.7);
        assert_eq!(SkyAsset::parse(&grounded.to_ron()).unwrap(), grounded);
        assert!(!grounded.is_plain());
        assert!(
            SkyAsset::parse(
                r#"(image: "a.hdr", ground: Some((radius: 1.0, capture_height: 2.0)))"#
            )
            .is_err()
        );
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

    #[test]
    fn a_view_looks_where_it_is_turned() {
        let image = equirectangular(64, 32, |d| Vec3::new(d.x.max(0.0), d.y.max(0.0), 0.0) * 4.0);
        let mut asset = SkyAsset::image("a.hdr");
        asset.backdrop_size = 32;
        asset.specular_size = 8;
        asset.samples = 4;
        asset.rotation = 0.0001;
        let sky = cook(&asset, &SkySource::Equirectangular(image));
        // Turned a quarter towards +X, the middle is red; tilted up, it is green.
        let east = view(&sky, 90.0, 0.0, 30.0, (16, 16), 0.0);
        let up = view(&sky, 0.0, 90.0, 30.0, (16, 16), 0.0);
        let centre = |image: &ImageData| {
            let i = ((8 * 16 + 8) * 4) as usize;
            [image.rgba8[i], image.rgba8[i + 1]]
        };
        let (east, up) = (centre(&east), centre(&up));
        assert!(east[0] > 150 && east[0] > east[1] * 2, "{east:?}");
        assert!(up[1] > 150 && up[1] > up[0] * 2, "{up:?}");
    }

    #[test]
    fn a_previews_picture_is_the_sky_exposed() {
        let image = equirectangular(64, 32, |d| Vec3::splat(if d.y > 0.0 { 1.0 } else { 0.1 }));
        let mut asset = SkyAsset::image("a.hdr");
        asset.backdrop_size = 16;
        asset.specular_size = 8;
        asset.samples = 4;
        asset.rotation = 0.0001;
        let sky = cook(&asset, &SkySource::Equirectangular(image));
        let picture = preview(&sky, 64, 0.0);
        assert_eq!((picture.width, picture.height), (64, 32));
        let top = picture.rgba8[(2 * 64 + 10) * 4];
        let bottom = picture.rgba8[(29 * 64 + 10) * 4];
        assert!(top > 150 && bottom < 100, "{top} {bottom}");
    }
}
