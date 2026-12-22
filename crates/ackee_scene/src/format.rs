//! Scene and prefab files (RON).
//!
//! A scene is a flat list of entity descriptions. Entities may instantiate a prefab
//! (a single entity description in its own file) and override parts of it. Script
//! components are named without their module (`"PlayerController"`), so the same
//! scene works with a C++ or a Rust gameplay module that defines those components.
//!
//! ```ron
//! (
//!     entities: [
//!         (
//!             name: Some("Crate"),
//!             prefab: Some("prefabs/crate.ron"),
//!             transform: (translation: (2.0, 1.0, 0.0)),
//!             components: [(type: "Spinner", properties: { "degrees_per_second": 45.0 })],
//!         ),
//!     ],
//! )
//! ```

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use ackee_reflect::Reflect;
use serde::{Deserialize, Serialize};

use crate::Transform;
use ackee_core::math::{EulerRot, Quat, Vec3};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneFile {
    #[serde(skip_serializing_if = "is_default")]
    pub environment: EnvironmentDesc,
    /// Named numbers shared by gameplay code (score, collected count, ...).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub globals: BTreeMap<String, f64>,
    pub entities: Vec<EntityDesc>,
    /// Scenes added to this one while playing (Phase 43a), in the order they were added: what
    /// a save records so that loading it adds them back. A scene file written by hand has none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub added_scenes: Vec<AddedSceneDesc>,
    /// Sub-levels (Phase 43b): other scene files that are parts of this one, edited together
    /// with it in the editor and each saved to its own file. At run time the ones `loaded`
    /// arrive with this scene as added scenes; the others wait for a streaming volume or for
    /// gameplay to add them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sub_levels: Vec<SubLevelDesc>,
    /// Where the world's origin had moved to when a save was written (Phase 55c): its
    /// entities' positions are relative to it. Left out, the origin never moved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world_origin: Option<[f64; 3]>,
    /// Module resources' values (Phase 26), by qualified name and field: what a save records,
    /// and what a scene may start a resource as. A resource the scene does not name keeps its
    /// defaults.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub resources: BTreeMap<String, BTreeMap<String, PropertyLiteral>>,
}

/// A sub-level of a persistent scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubLevelDesc {
    /// Its scene file, relative to the asset directory.
    pub path: String,
    /// Whether it arrives with the persistent scene.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub loaded: bool,
}

fn default_true() -> bool {
    true
}

/// A scene added to the world, as a save records it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AddedSceneDesc {
    /// Its file, relative to the asset directory.
    pub path: String,
    /// The namespace its entities' ids are in ([`crate::ids::NAMESPACE_SHIFT`]).
    pub namespace: u64,
    /// The handle gameplay was given for it.
    pub handle: u32,
}

/// Scene-wide settings: sky, post-processing and physics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct EnvironmentDesc {
    /// The sky image (relative to the asset directory) shown as the sky and lighting the scene
    /// (image-based lighting): an equirectangular `.hdr` or `.exr`, or a `*.sky.ron` sky asset
    /// that turns, tints, exposes and grounds one (Phase 50).
    #[reflect(asset, label = "Sky")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skybox: Option<String>,
    /// Multiplies the sky image, for the skybox and its lighting.
    #[reflect(range(0.0, 4.0))]
    #[serde(skip_serializing_if = "is_one_f32")]
    pub sky_intensity: f32,
    /// How much of the sky image shows, and lights the scene, over a computed sky
    /// (`sky_atmosphere`) when the scene has both (Phase 50d): 0 is the computed sky alone, as
    /// a scene with both always drew, 1 the image with the computed sky's clouds, haze and fog
    /// over it. A render volume or a weather preset can fade it, into the computed sky at dusk.
    #[reflect(range(0.0, 1.0), label = "Image over computed sky")]
    #[serde(skip_serializing_if = "is_zero_f32")]
    pub image_sky_weight: f32,
    /// A star catalogue (the Yale Bright Star Catalogue's `catalog` text, relative to the
    /// asset directory) whose stars the computed sky draws at night in place of its hashed
    /// field, turned by the latitude and the weather's clock (Phase 50e). The engine ships
    /// none: the catalogue is public domain, and a project puts it in its own content.
    #[reflect(asset)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub star_catalogue: Option<String>,
    /// The manual exposure multiplier, and what `exposure_mode: None` means. Every scene
    /// written before the physical camera has only this, and renders exactly as it did.
    #[reflect(range(0.1, 4.0), label = "Exposure multiplier")]
    pub exposure: f32,
    /// The camera's photographic settings, or a meter, instead of the multiplier above.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposure_mode: Option<ExposureModeDesc>,
    /// HDR luminance above which pixels bloom.
    #[reflect(range(0.0, 4.0))]
    pub bloom_threshold: f32,
    #[reflect(range(0.0, 2.0))]
    pub bloom_intensity: f32,
    /// Meters per second squared.
    #[reflect(step = 0.05)]
    pub gravity: [f32; 3],
    /// ACES tonemapping of the lit scene. 2D games usually turn it off to keep exact colors.
    pub tonemapping: bool,
    /// Screen-space ambient occlusion: darker creases and contact areas. Off by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ambient_occlusion: Option<AmbientOcclusionDesc>,
    /// How edges are smoothed.
    #[reflect(label = "Anti-aliasing")]
    #[serde(skip_serializing_if = "is_default")]
    pub anti_aliasing: AntiAliasingDesc,
    /// How far below the window an upscaler (`Fsr` or `Dlss`) draws; choosing one sets the
    /// render scale. The other modes ignore it.
    #[reflect(label = "Upscaler quality")]
    #[serde(skip_serializing_if = "is_default")]
    pub upscaler_quality: UpscalerQualityDesc,
    /// How much an upscaler sharpens what it reconstructs, 0 (none) to 1 (most). The other
    /// modes ignore it.
    #[reflect(range(0.0, 1.0))]
    #[serde(skip_serializing_if = "is_default_sharpness")]
    pub sharpness: f32,
    /// Indirect light that follows the scene as it changes, from probes tracing a voxel
    /// clipmap around the camera. Off by default, and ignored on WebGL2-class GPUs, which
    /// keep their baked light probe volumes.
    #[reflect(label = "Dynamic GI")]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub dynamic_gi: bool,
    /// Reflections on smooth surfaces, over the reflection probes and the sky. Off by
    /// default, and ignored on WebGL2-class GPUs. `reflections: true` in an older scene file
    /// still reads, as the defaults.
    #[serde(
        default,
        deserialize_with = "reflections_field",
        skip_serializing_if = "Option::is_none"
    )]
    pub reflections: Option<ReflectionsDesc>,
    /// How virtual geometry picks its cut of a cluster DAG and how many pages it keeps
    /// resident. The defaults are what a scene without the section gets, so a scene with a
    /// virtual model needs nothing here.
    #[serde(skip_serializing_if = "is_default")]
    pub virtual_geometry: VirtualGeometryDesc,
    /// Tonemapping, colour grading and the film effects. A scene without this section gets
    /// the ACES curve and a neutral grade, which is what it had before there was a section.
    #[serde(skip_serializing_if = "is_default")]
    pub grading: GradingDesc,
    /// The lens's depth of field. Off by default; the camera's `physical` section is what
    /// decides where the focus plane is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth_of_field: Option<DepthOfFieldDesc>,
    /// Motion blur from the frame's motion vectors. Off by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub motion_blur: Option<MotionBlurDesc>,
    /// How far the main light's shadows reach and how they are filtered. A scene that says
    /// nothing gets the cascades it always had, hard.
    #[serde(skip_serializing_if = "is_default")]
    pub shadows: ShadowsDesc,
    /// The fog the whole scene is under, before any volume adds to it. Density zero is none.
    #[serde(skip_serializing_if = "is_default")]
    pub fog: FogDesc,
    /// Toon (cel) shading of every lit material in the scene: the direct light quantised into
    /// soft-edged bands, the shadow side tinted, a rim of light at the silhouette and one hard
    /// highlight. Off by default, which renders exactly the frame a scene without it always
    /// did; a material opts out with `toon: Some(false)`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub toon: Option<ToonDesc>,
    /// Ink outlines drawn over the frame from its depth and normals, fading out with distance
    /// and into the fog. Off by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outline: Option<OutlineDesc>,
    /// Which simulation moves the scene's strand hair.
    #[reflect(label = "Hair simulation")]
    #[serde(skip_serializing_if = "is_default")]
    pub hair: SimulationModeDesc,
    /// Which simulation moves the scene's cloth.
    ///
    /// A field of its own rather than one setting for both, because the two are paid for
    /// separately: a scene may want the hair it can hash and the cape the GPU gives away, or a
    /// garment stepped on the CPU over a hundred heads of compute-simulated hair. Scenes
    /// written before there was cloth say `hair:` and nothing else, and mean it.
    #[reflect(label = "Cloth simulation")]
    #[serde(skip_serializing_if = "is_default")]
    pub cloth: SimulationModeDesc,
    /// The weather's wind, in metres a second, world space: what hair and cloth are blown by.
    ///
    /// It initialises the engine's `Wind` resource when the scene loads and is not read again,
    /// so gameplay that drives the weather sets the resource rather than rewriting the scene.
    /// Left out is still air, which is what every scene written before there was weather gets.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wind: Option<[f32; 3]>,
    /// The weather the scene starts in, and whether its clock runs.
    ///
    /// Left out is no weather at all: no state, no sun moved by the time of day and no
    /// `weather` in the report -- which is what every scene written before there was weather
    /// is, and has to go on being. Where a scene has both this and `wind` above, the weather
    /// wins from the first tick: its own wind is written to the same resource every tick and
    /// `wind` is only ever the value the scene loaded with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weather: Option<WeatherDesc>,
    /// A cloud deck overhead, and what it is made of.
    ///
    /// Left out is a sky with nothing in it, which is what every scene written before there
    /// were clouds is and has to go on being. How much of the deck there is at any moment
    /// comes from the weather's `cloud_cover` rather than from here: this says how high the
    /// clouds are, what they are made of and how fast they travel, and the weather says how
    /// many of them there are today.
    ///
    /// It needs a `sky_atmosphere` in the scene. A deck hangs in an atmosphere and takes the
    /// light on it from the sky-view table; a scene with a cube-map sky, or none, draws no
    /// clouds however much the weather has covered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volumetric_clouds: Option<VolumetricCloudsDesc>,
    /// Global material parameters the scene starts with: named `vec4`s that materials,
    /// terrain and gameplay share (see [`crate::volume`] for overriding them per volume).
    /// A parameter nobody sets reads one, so naming a parameter changes nothing by itself.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub parameters: BTreeMap<String, [f32; 4]>,
    /// Navigation meshes for the scene's agents (see [`crate::navigation`]). Left out, the
    /// scene has no navigation, which is what every scene written before there was any is.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub navigation: Option<crate::navigation::NavigationDesc>,
    /// A floating origin (Phase 55c): the world is moved under the camera when it strays this
    /// far from the origin, so that what is near the camera is always near `(0, 0, 0)` and
    /// `f32` is as fine there as anywhere. Left out, the world never moves, which is what every
    /// scene written before there was one is.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub floating_origin: Option<FloatingOriginDesc>,
    /// The scene simulates 2D physics (Phase 58b) with this gravity; 3D physics is still there
    /// for anything that asks for it.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub physics_2d: Option<ackee_2d::physics::Physics2dSettings>,
    /// The scene's sprites are lit by 2D lights (Phase 58c), on top of this ambient light
    /// (linear RGB).
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ambient_2d: Option<[f32; 3]>,
    /// The game's own post effects (Phase 63c): `*.post.ron` files, relative to the asset
    /// directory, each named by its file's stem.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub post_effects: Vec<String>,
    /// The match's rules (Phase 87d): a `*.rules.ron` relative to the asset directory, started
    /// with the scene unless a match is already running (one carried over a scene change goes
    /// on). Left out, there is no match.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rules: Option<String>,
    /// Seed for gameplay random numbers and particles, so runs repeat exactly.
    pub seed: u32,
}

/// When and by how much the world moves under the camera (Phase 55c).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FloatingOriginDesc {
    /// How far (metres, along X or Z) the camera goes from the origin before the world moves.
    pub threshold: f32,
    /// The world moves by whole multiples of this (metres), so grids snapped to it — the
    /// surface grid, the ripples, the voxel and probe cascades — stay snapped.
    pub step: f32,
    /// Moves the height too, for flight and space.
    pub vertical: bool,
}

impl Default for FloatingOriginDesc {
    fn default() -> Self {
        Self {
            threshold: 2048.0,
            step: 1024.0,
            vertical: false,
        }
    }
}

/// Scene-wide settings for virtual geometry ([`MeshDesc::Virtual`]).
///
/// These live in the scene's `environment` because that is where every other scene-wide
/// rendering setting lives; `ackee.toml` describes the project and the window, not the frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct VirtualGeometryDesc {
    /// The screen error in pixels a cluster is allowed before the traversal expands it.
    ///
    /// One pixel is the default and is what "as fine as the screen can show" means: a cluster
    /// whose simplification moved the surface by less than a pixel cannot be told from its
    /// children. Raising it trades detail for triangles, which is the one dial a scene that
    /// misses its frame budget should reach for.
    #[reflect(range(0.25, 16.0), label = "Cluster error")]
    pub error: f32,
    /// Cluster pages kept resident at most, in mebibytes. Pages are 128 KiB, so the default is
    /// four thousand of them.
    ///
    /// The renderer keeps this under what the device will bind as one storage buffer and says
    /// so when it has to; a budget past that is a wish, not a promise.
    #[reflect(range(16, 2048), label = "Cluster pages")]
    pub page_budget_mib: u32,
    /// Page reads running at once. Low enough that a burst of requests does not swamp the I/O
    /// workers the rest of the engine shares.
    pub max_pending_reads: u32,
    /// Whether clusters that come out only a few pixels across are rasterized in a compute
    /// shader rather than drawn.
    ///
    /// Past a certain size a triangle costs more to set up than it covers, which is what a
    /// compute rasterizer is for. Off by default all the same: in the gallery the small bin
    /// measures four times cheaper through the hardware pipeline than walked by hand, because a
    /// cluster there is tens of pixels across rather than a handful (`docs/perf.md`). Turn it on
    /// for a scene of many tiny clusters, and measure — the two paths draw the same picture and
    /// only their cost differs, which is what `the_compute_rasterizer_draws_what_the_hardware_
    /// draws` holds them to.
    #[reflect(label = "Compute rasterizer")]
    pub software_raster: bool,
    /// How the hardware raster draws its clusters: through mesh shaders where the GPU has them
    /// (`Auto`, the default), or always as indirect draws through a vertex shader. The two draw
    /// the same picture — `the_mesh_raster_draws_what_the_vertex_raster_draws` holds them to
    /// it — so this is for measuring, and for narrowing down a frame that looks wrong.
    #[reflect(label = "Raster")]
    pub raster: VirtualRasterDesc,
}

impl Default for VirtualGeometryDesc {
    fn default() -> Self {
        Self {
            error: 1.0,
            page_budget_mib: 512,
            max_pending_reads: 8,
            software_raster: false,
            raster: VirtualRasterDesc::Auto,
        }
    }
}

/// Which pipeline draws virtual geometry's clusters ([`VirtualGeometryDesc::raster`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum VirtualRasterDesc {
    /// Mesh shaders where the GPU has them, and the vertex path everywhere else.
    #[default]
    Auto,
    /// Indirect draws through a vertex shader, on every GPU.
    Vertex,
    /// Mesh shaders, where the GPU has them; the vertex path where it has not.
    Mesh,
    /// Mesh shaders behind a task (amplification) stage, where the GPU has them. Measured
    /// slower than `Mesh` on the scenes in `docs/perf.md`; kept for measuring on others.
    MeshAmplified,
}

/// How reflections are traced.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum ReflectionModeDesc {
    /// Ray traced where the GPU has ray queries, and screen space everywhere else.
    #[default]
    Auto,
    /// Always the screen-space trace, even on a GPU that could trace the scene.
    ScreenSpace,
    /// Ray traced. On a GPU without ray queries the screen-space trace stands in.
    RayTraced,
}

/// Rays per pixel for the ray-traced reflections.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum ReflectionResolutionDesc {
    /// A ray per 2x2 pixels, denoised back up.
    #[default]
    Half,
    /// A ray per pixel.
    Full,
}

/// Reflections on smooth surfaces. The Full tier only.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct ReflectionsDesc {
    pub mode: ReflectionModeDesc,
    /// Ray traced: rays per pixel.
    pub resolution: ReflectionResolutionDesc,
    /// Ray traced: how far a ray travels, and how far from the camera a mesh joins the ray
    /// scene, in meters.
    #[reflect(range(10.0, 1000.0))]
    pub distance: f32,
    /// Roughness at which a surface stops taking the traced reflection and keeps only the
    /// environment's. The ray-traced path reaches further than this on its own.
    #[reflect(range(0.0, 1.0))]
    pub max_roughness: f32,
}

impl Default for ReflectionsDesc {
    fn default() -> Self {
        Self {
            mode: ReflectionModeDesc::Auto,
            resolution: ReflectionResolutionDesc::Half,
            distance: 250.0,
            max_roughness: 0.4,
        }
    }
}

/// Reads `reflections:` from a scene file. Scenes written before Phase 16 say `true`, which
/// there is no reason to make them stop saying, so this takes a flag as well as the settings:
///
/// - `reflections: true` — the defaults, which are `Auto`: traced wherever the GPU can.
/// - `reflections: false` — off, as leaving the field out is.
/// - `reflections: (mode: RayTraced, distance: 80.0)` — the settings, the rest defaulted.
/// - `reflections: Some((...))` and `None` — what the editor writes back, since the field is
///   an `Option` and that is how serde spells one.
fn reflections_field<'de, D>(deserializer: D) -> Result<Option<ReflectionsDesc>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct Field;

    impl<'de> serde::de::Visitor<'de> for Field {
        type Value = Option<ReflectionsDesc>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("`true`, `false`, or reflection settings")
        }

        fn visit_bool<E: serde::de::Error>(self, on: bool) -> Result<Self::Value, E> {
            Ok(on.then(ReflectionsDesc::default))
        }

        fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_some<D: serde::Deserializer<'de>>(
            self,
            deserializer: D,
        ) -> Result<Self::Value, D::Error> {
            ReflectionsDesc::deserialize(deserializer).map(Some)
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            ReflectionsDesc::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                .map(Some)
        }
    }

    deserializer.deserialize_any(Field)
}

/// Screen-space ambient occlusion settings.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct AmbientOcclusionDesc {
    /// How far occluders reach, in meters.
    #[reflect(range(0.05, 4.0))]
    pub radius: f32,
    /// Above 1 darkens the occlusion, below 1 lightens it.
    #[reflect(range(0.0, 4.0))]
    pub intensity: f32,
}

impl Default for AmbientOcclusionDesc {
    fn default() -> Self {
        Self {
            radius: 0.5,
            intensity: 1.0,
        }
    }
}

/// Edge smoothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum AntiAliasingDesc {
    #[default]
    None,
    /// Fast approximate anti-aliasing: cheap, slightly soft.
    Fxaa,
    /// Temporal anti-aliasing: smooths edges and shimmer best; fast motion can soften briefly.
    Taa,
    /// AMD's FSR upscaler in place of TAA: the scene is drawn below the window's size and
    /// reconstructed at it, on every Full-tier GPU. TAA on WebGL2-class GPUs.
    Fsr,
    /// NVIDIA DLSS where the GPU and its library are there, and FSR where they are not.
    Dlss,
}

/// How far below the window an upscaler draws, per axis.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum UpscalerQualityDesc {
    /// At the window's size: the upscaler as anti-aliasing alone (DLAA, or FSR's native
    /// anti-aliasing).
    Native,
    /// 1.5 times below.
    #[default]
    Quality,
    /// 1.7 times below.
    Balanced,
    /// Twice below.
    Performance,
    /// Three times below.
    UltraPerformance,
}

/// The sharpness a scene has unless it says otherwise: FidelityFX FSR's samples' default.
pub const DEFAULT_SHARPNESS: f32 = 0.8;

fn is_default_sharpness(value: &f32) -> bool {
    *value == DEFAULT_SHARPNESS
}

/// Which simulation moves a scene's strand hair, and which moves its cloth.
///
/// The two agree on the numbers and very nearly on the answer, and they differ in who pays and
/// in what can be said about the result. The renderer's compute simulation is free on a Full
/// tier GPU and is not something the engine can hash; the CPU one costs a few hundred
/// microseconds a head or a garment and repeats bit for bit, which is what a replay, a parity
/// test and a simulation report need.
///
/// One enum for both because the choice is the same choice: `ackee_anim::xpbd` holds both
/// simulations and the renderer holds both compute passes, so a scene that can say `hair: Cpu`
/// has no reason to spell `cloth: Cpu` differently.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum SimulationModeDesc {
    /// The renderer's compute simulation where there is one, and the CPU otherwise: headless,
    /// on a WebGL2-class device, and in a player built for deterministic physics.
    #[default]
    Auto,
    /// The renderer's, wherever the device can. Falls back to the CPU where it cannot, because
    /// the alternative is hair and cloth that do not move at all.
    Gpu,
    /// `ackee_anim::xpbd`'s, on the fixed step, hashed into the simulation report.
    Cpu,
}

/// What falls out of the sky, when anything does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum PrecipitationKindDesc {
    #[default]
    Rain,
    Snow,
    /// Whatever the temperature makes of it (Phase 53c): rain above 2 °C, sleet down to 0 °C,
    /// snow below.
    Auto,
    /// Half-melted snow: wets the ground and settles a little.
    Sleet,
    /// Ice from a storm tower: bounces, gathers briefly and melts.
    Hail,
    /// Dust or sand on the wind: nothing settles, and the fog says how far one can see.
    Dust,
    /// Volcanic ash: falls slowly and greys the ground.
    Ash,
}

impl PrecipitationKindDesc {
    /// What falls at `temperature` degrees: the kind itself, or for `Auto` rain, sleet or snow.
    pub fn at_temperature(self, temperature: f32) -> Self {
        match self {
            Self::Auto if temperature > 2.0 => Self::Rain,
            Self::Auto if temperature > 0.0 => Self::Sleet,
            Self::Auto => Self::Snow,
            kind => kind,
        }
    }

    /// The kind's number in hashes and on the wire. Rain and snow keep the numbers they always
    /// had, so a hash from before the other kinds is the hash it was.
    pub fn index(self) -> u8 {
        match self {
            Self::Rain => 0,
            Self::Snow => 1,
            Self::Auto => 2,
            Self::Sleet => 3,
            Self::Hail => 4,
            Self::Dust => 5,
            Self::Ash => 6,
        }
    }

    /// The kind with that number; rain for one that is none.
    pub fn from_index(index: u8) -> Self {
        match index {
            1 => Self::Snow,
            2 => Self::Auto,
            3 => Self::Sleet,
            4 => Self::Hail,
            5 => Self::Dust,
            6 => Self::Ash,
            _ => Self::Rain,
        }
    }

    /// How much of it wets the ground and how much settles as snow, each 0 to 1.
    pub fn wet_and_settle(self) -> (f32, f32) {
        match self {
            Self::Rain | Self::Auto => (1.0, 0.0),
            Self::Snow => (0.0, 1.0),
            Self::Sleet => (0.7, 0.3),
            Self::Hail => (0.4, 0.6),
            Self::Dust | Self::Ash => (0.0, 0.0),
        }
    }
}

/// How far one can see through fog of this density, metres: where the contrast of a dark object
/// against the sky has fallen to 2 % (Koschmieder's 3.912 over the extinction).
pub fn visibility(fog_density: f32) -> f32 {
    if fog_density <= 0.0 {
        f32::INFINITY
    } else {
        3.912 / fog_density
    }
}

/// How hard it is raining or snowing.
///
/// The kind is a switch and the intensity is a dial, which is why they are one section rather
/// than two fields: turning the snow into rain is a different act from turning it up, and a
/// state that only carried a number could not tell them apart.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct PrecipitationDesc {
    pub kind: PrecipitationKindDesc,
    /// 0 is dry, 1 is as hard as this weather goes.
    #[reflect(range(0.0, 1.0), step = 0.05)]
    pub intensity: f32,
}

/// The wind the weather blows, as a bearing and two speeds rather than a vector.
///
/// A bearing because that is how wind is talked about and how a preset wants to say it --
/// "northerly, twelve metres a second, gusting" -- and because an angle is one number to move
/// smoothly where a vector is three that have to stay normalized while they move. The engine
/// turns it into the metres a second every groom, garment and blade of grass reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct WindDesc {
    /// Degrees clockwise from north, of the direction the wind blows *towards*. North is
    /// -Z and east is +X, so 0 blows towards -Z and 90 towards +X.
    #[reflect(range(0.0, 360.0), step = 1.0)]
    pub direction: f32,
    /// Metres a second, before the gusts.
    #[reflect(range(0.0, 40.0), step = 0.5)]
    pub speed: f32,
    /// How much of the speed the gusts add on top, at most: 0 is a steady wind, 1 doubles it
    /// at the peak of a gust.
    #[reflect(range(0.0, 1.0), step = 0.05)]
    pub gustiness: f32,
}

/// The shape of a [`WindZoneDesc`]: where the local wind is felt.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum WindZoneShapeDesc {
    /// A box of [`WindZoneDesc::size`] half-extents, centred on the entity and turned with it.
    #[default]
    Box,
    /// A sphere of [`WindZoneDesc::radius`], centred on the entity.
    Sphere,
}

/// A `wind_zone` entity section: local wind for a fan, a vent, an alley or the lee of a cliff.
///
/// The weather's wind is one vector for the world, and a world is not one wind: the draught a
/// fan throws is a metre wide and the calm behind a wall is the shape of the wall. A zone is
/// how a scene says so, and it is placed on an entity rather than given world coordinates so
/// that moving the fan moves its draught.
///
/// The wind is written in the entity's **local** frame and turned into the world by the
/// entity's rotation, so a vent that blows along its own -Z goes on blowing along its own -Z
/// however the level is laid out. The extents are local too, which means an entity's scale
/// scales its zone.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct WindZoneDesc {
    pub shape: WindZoneShapeDesc,
    /// Half-extents in metres, in the entity's local frame. A [`WindZoneShapeDesc::Sphere`]
    /// ignores it.
    pub size: [f32; 3],
    /// Radius in metres. A [`WindZoneShapeDesc::Box`] ignores it.
    #[reflect(range(0.0, 200.0), step = 0.5)]
    pub radius: f32,
    /// Metres a second, in the entity's local frame (see the type's docs).
    pub wind: [f32; 3],
    /// Metres of blend at the edge: the zone is at full strength this far in from its face and
    /// fades to nothing across it. Zero is a hard edge, which nothing outdoors wants.
    #[reflect(range(0.0, 50.0), step = 0.25)]
    pub falloff: f32,
    /// Adds to whatever wind is already blowing instead of replacing it. A vent in a gale adds;
    /// the shelter of a barn replaces.
    pub additive: bool,
}

impl Default for WindZoneDesc {
    fn default() -> Self {
        Self {
            shape: WindZoneShapeDesc::Box,
            size: [5.0; 3],
            radius: 5.0,
            wind: [0.0, 0.0, -5.0],
            falloff: 1.0,
            additive: false,
        }
    }
}

/// The shape of a [`ReverbZoneDesc`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum ReverbZoneShapeDesc {
    /// A box of [`ReverbZoneDesc::half_extents`], centred on the entity and turned and scaled
    /// with it.
    #[default]
    Box,
    /// A sphere of [`ReverbZoneDesc::radius`], centred on the entity.
    Sphere,
}

/// What a [`ReverbZoneDesc`] sounds like: one of the engine's presets, or its own numbers.
///
/// The presets are `ackee_audio::ReverbPreset`'s, in its order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum ReverbPresetDesc {
    /// A drift or a corridor: close walls, short and dull.
    #[default]
    Tunnel,
    /// A timbered room: a lift station, a landing.
    Station,
    /// A big room of rock: a stope, a hall.
    Stope,
    /// A small stone room with a high roof.
    Chapel,
    /// Far walls and a long, bright tail.
    Cavern,
    /// The zone's own `mix`, `feedback`, `damping` and `pre_delay`.
    Custom,
}

/// A `reverb_zone` entity section: what the world sounds like while the listener (the active
/// camera) is inside it.
///
/// The zones the listener stands in are blended into the reverb of the `sfx` and `ambience`
/// buses; the music is left dry. A zone is at full strength `blend` metres in from its face
/// and fades to nothing at the face, so walking out of a room crossfades into the tunnel
/// outside. Where zones overlap, the higher `priority` takes as much of the blend as its
/// weight gives it and the lower ones share what is left: a station inside a mine-wide
/// tunnel zone is the station in the middle and the tunnel at its doors. Outside every zone
/// there is no reverb. Gameplay can override a bus's reverb outright (`sound_set_reverb`,
/// ABI 1.19) and hand it back to the zones.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct ReverbZoneDesc {
    pub shape: ReverbZoneShapeDesc,
    /// Half-extents in metres, in the entity's local frame (so its scale scales the box). A
    /// sphere ignores it.
    pub half_extents: [f32; 3],
    /// Radius in metres. A box ignores it.
    #[reflect(range(0.0, 500.0), step = 0.5)]
    pub radius: f32,
    pub preset: ReverbPresetDesc,
    /// Dry to wet, 0 to 1 ([`ReverbPresetDesc::Custom`] only).
    #[reflect(range(0.0, 1.0), step = 0.01)]
    pub mix: f32,
    /// The decay: 0.5 is a short corridor, 0.9 a cavern ([`ReverbPresetDesc::Custom`] only).
    #[reflect(range(0.0, 0.98), step = 0.01)]
    pub feedback: f32,
    /// How much faster the highs die, 0 to 1 ([`ReverbPresetDesc::Custom`] only).
    #[reflect(range(0.0, 1.0), step = 0.01)]
    pub damping: f32,
    /// Seconds before the reverb starts ([`ReverbPresetDesc::Custom`] only).
    #[reflect(range(0.0, 0.25), step = 0.001)]
    pub pre_delay: f32,
    /// Metres in from the face over which the zone fades in, in the world whatever the
    /// entity's scale. Zero is a hard edge.
    #[reflect(range(0.0, 50.0), step = 0.25)]
    pub blend: f32,
    /// Where zones overlap, the higher priority wins the middle.
    pub priority: i32,
}

impl Default for ReverbZoneDesc {
    fn default() -> Self {
        Self {
            shape: ReverbZoneShapeDesc::Box,
            half_extents: [5.0, 3.0, 5.0],
            radius: 5.0,
            preset: ReverbPresetDesc::Station,
            mix: 0.3,
            feedback: 0.7,
            damping: 0.5,
            pre_delay: 0.01,
            blend: 1.0,
            priority: 0,
        }
    }
}

/// A `room` entity section: one cell of an interior, for room and portal culling
/// ([ADR 0064](../../../docs/adr/0064-rooms-and-portals.md)).
///
/// A room is a box in the entity's frame, so the entity's rotation turns it and its scale
/// scales it. Rooms are joined by [`PortalDesc`]s; what lies in rooms the camera cannot see
/// through an open portal is left out of the frame, and what lies outside every room -- the
/// street, the buildings' shells -- is always drawn. A room is the space inside the walls:
/// its box stops at their inner faces, so a wall between two rooms belongs to neither and is
/// drawn whenever the outside is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct RoomDesc {
    /// Half-extents in metres, in the entity's frame.
    #[reflect(label = "Half extents")]
    pub half_extents: [f32; 3],
    /// Where the box's centre is, in the entity's frame. A room fitted to a group's children
    /// is rarely centred on the group's origin.
    pub offset: [f32; 3],
}

impl Default for RoomDesc {
    fn default() -> Self {
        Self {
            half_extents: [4.0, 1.5, 4.0],
            offset: [0.0; 3],
        }
    }
}

/// A `portal` entity section: an opening between two rooms, or between a room and the
/// outside -- a doorway, a window, a stair's well ([ADR 0064](../../../docs/adr/0064-rooms-and-portals.md)).
///
/// The opening is a rectangle of `size` in the entity's X and Y, centred on it and facing
/// along its Z, so a portal is placed like a door: in the wall, turned with it. Which rooms
/// it joins is found from where it stands: the room its front (+Z) looks into within a metre,
/// and the room behind it; a side with no room is the outside. A closed portal is a door shut:
/// nothing is seen through it. Gameplay opens and closes it as `Portal.open`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct PortalDesc {
    /// Width and height of the opening in metres, in the entity's frame.
    pub size: [f32; 2],
    /// Whether the room beyond can be seen through it.
    pub open: bool,
}

impl Default for PortalDesc {
    fn default() -> Self {
        Self {
            size: [1.0, 2.1],
            open: true,
        }
    }
}

/// The storm: for now, how often it strikes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct StormDesc {
    /// Lightning strikes a minute, around the camera. Zero is no storm.
    #[reflect(label = "Lightning rate", range(0.0, 120.0), step = 1.0)]
    pub lightning_rate: f32,
}

/// A field of the weather that moves towards a target over a transition, named so that a save
/// can say which one it caught part way.
///
/// Only the continuous fields are here. The clock's own settings -- the time of day, the day
/// length, the latitude and the date -- are not transitioned: a scene does not *ease* into
/// being at a different latitude, it is at one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Reflect)]
pub enum WeatherFieldDesc {
    CloudCover,
    PrecipitationIntensity,
    Wetness,
    SnowCover,
    FogDensity,
    WindDirection,
    WindSpeed,
    WindGustiness,
    LightningRate,
    Temperature,
}

/// One field caught part way through a change, as a save writes it down.
///
/// A save is a scene file, so a storm that was still rolling in when the player saved has to
/// be written somewhere or it would arrive instantly on load. Hand-written scenes never carry
/// these -- a scene starts settled -- which is why the list is skipped when it is empty and
/// hidden from the editor's grid.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WeatherTransitionDesc {
    pub field: WeatherFieldDesc,
    /// Where the move started, which is what the eased curve is measured from.
    pub start: f32,
    pub target: f32,
    /// Seconds of the move already spent.
    pub elapsed: f32,
    /// Seconds the whole move takes.
    pub duration: f32,
}

/// The weather a scene starts in: `environment.weather`.
///
/// Every value here is the state at load, not a target -- a scene opens in its weather rather
/// than easing into it. `preset` is the exception in spirit only: the preset is applied with a
/// transition of zero, so its render overrides are in force on the first frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct WeatherDesc {
    /// Local solar time in hours, 0 at midnight and 12 at solar noon. No time zones: the sun
    /// is overhead at 12 wherever the latitude puts it.
    #[reflect(label = "Time of day", range(0.0, 24.0), step = 0.25)]
    pub time_of_day: f32,
    /// Real seconds one game day takes. Zero freezes the clock, which is what a scene lit for
    /// one hour of the day wants and is the default.
    #[reflect(label = "Day length (s)", range(0.0, 86400.0))]
    pub day_length: f32,
    /// Whether the clock runs at all. Off with a day length set is a clock that is paused
    /// rather than one that was never wound.
    #[reflect(label = "Advance time")]
    pub advance_time: bool,
    /// Degrees north of the equator; negative is south. It decides how high the sun climbs
    /// and how long the day is.
    #[reflect(range(-90.0, 90.0), step = 0.5)]
    pub latitude: f32,
    /// Day of the year, 1 to 366. 80 is the March equinox in the engine's solar model.
    #[reflect(range(1, 366))]
    pub date: u32,
    /// How much of the sky is cloud, 0 to 1.
    #[reflect(label = "Cloud cover", range(0.0, 1.0), step = 0.05)]
    pub cloud_cover: f32,
    pub precipitation: PrecipitationDesc,
    /// How wet surfaces are, 0 to 1. Rain raises it and it dries off; a scene can start in
    /// the puddles an hour of rain left.
    #[reflect(range(0.0, 1.0), step = 0.05)]
    pub wetness: f32,
    /// How deep the snow lies, 0 to 1.
    #[reflect(label = "Snow cover", range(0.0, 1.0), step = 0.05)]
    pub snow_cover: f32,
    /// Fog the weather adds, over whatever the `fog` section and the volumes already say.
    #[reflect(label = "Fog density", range(0.0, 0.5), step = 0.005)]
    pub fog_density: f32,
    pub wind: WindDesc,
    pub storm: StormDesc,
    /// Degrees Celsius. Snow settles below zero and melts above it.
    #[reflect(range(-50.0, 60.0), step = 0.5)]
    pub temperature: f32,
    /// How far above the ground a bolt starts, in metres: the height of the cloud base.
    ///
    /// A scene setting rather than a preset override, even though a real storm's base is
    /// lower than a shower's. A preset is a set of *targets* that the weather walks towards,
    /// and there is nothing to walk here: the number is only read at the instant a bolt is
    /// built, so easing it would be easing a value nobody looks at in between.
    #[reflect(label = "Cloud base (m)", range(100.0, 5000.0), step = 50.0)]
    pub cloud_base: f32,
    /// Fixed ticks a bolt's mesh is drawn for. The roadmap's "a few frames".
    #[reflect(label = "Bolt frames", range(1, 30))]
    pub bolt_frames: u32,
    /// Fixed ticks the flash lasts: the sun boosted from the bolt's direction and the sky
    /// brightened with it. Zero is a bolt with no flash.
    #[reflect(label = "Flash frames", range(0, 30))]
    pub flash_frames: u32,
    /// The sound a strike plays, relative to the asset directory, delayed by how long it takes
    /// to travel from the bolt. `None` is a silent storm, which is what every scene that says
    /// nothing gets.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thunder: Option<String>,
    /// A `*.weather.ron` preset applied at load, by name (`storm`) or by a path relative to
    /// the asset directory. Its targets are snapped rather than eased, and its render
    /// overrides are in force on the first frame.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// Whether the state below is already the preset's, rather than waiting for it.
    ///
    /// A hand-written scene says nothing and gets the preset applied at load: naming one is
    /// how it says what the weather is. A save sets this, because what it wrote down *is* the
    /// preset's weather carried on for however long the game ran, and applying the preset
    /// again would wind it back to the moment it was asked for. The preset's render overrides
    /// are put back either way -- those are a look, not a state.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub preset_applied: bool,
    /// Fields a save caught part way through a change. Empty in every hand-written scene.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<WeatherTransitionDesc>,
    /// How temperature and humidity vary with the clock, the season and the height (Phase 53).
    /// Without it the temperature is the preset's everywhere.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub climate: Option<crate::weather_map::ClimateDesc>,
    /// A `*.forecast.ron` that drives the weather over days (Phase 53), under the asset
    /// directory.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forecast: Option<String>,
    /// Colours and particles that follow the year (Phase 53e). Without it nothing does.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seasons: Option<crate::weather_map::SeasonsDesc>,
    /// Rainbows, cirrus, the horizon band, lens drops, storm towers and varied thunder (Phase
    /// 53g). Without it the sky is the sky it was.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sky_events: Option<crate::weather_map::SkyEventsDesc>,
    /// Mud tracks, snow on meshes, drifts and deep snow (Phase 53f). Without it the surface
    /// state is the one every scene before it had.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surfaces: Option<crate::weather_map::SurfaceFeaturesDesc>,
    /// The deep snow's trenches and berms as a save caught them (Phase 53f).
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deep_snow_save: Option<crate::weather_map::DeepSnowSaveDesc>,
    /// Who presses tracks into snow, mud and puddles (Phase 54a), as a gameplay tag query's
    /// text: `"!Trait.Weightless"` leaves ghosts' feet off the snow, `"Trait.Heavy"` lets only
    /// the heavy leave a mark. Empty (the default), every character and resting body, as
    /// before.
    #[reflect(skip)]
    #[serde(
        with = "ackee_gameplay::tags::query_text",
        skip_serializing_if = "ackee_gameplay::tags::TagQuery::is_empty"
    )]
    pub tracks: ackee_gameplay::tags::TagQuery,
}

impl Default for WeatherDesc {
    /// Noon on the March equinox at 45 degrees north, clear, still and frozen: a sky that
    /// looks like the static one a scene had before there was weather, so adding the section
    /// and changing nothing else changes nothing else.
    fn default() -> Self {
        Self {
            time_of_day: 12.0,
            day_length: 0.0,
            advance_time: false,
            latitude: 45.0,
            date: 80,
            cloud_cover: 0.0,
            precipitation: PrecipitationDesc::default(),
            wetness: 0.0,
            snow_cover: 0.0,
            fog_density: 0.0,
            wind: WindDesc::default(),
            storm: StormDesc::default(),
            temperature: 15.0,
            cloud_base: 1500.0,
            bolt_frames: 3,
            flash_frames: 2,
            thunder: None,
            preset: None,
            preset_applied: false,
            transitions: Vec::new(),
            climate: None,
            forecast: None,
            seasons: None,
            sky_events: None,
            surfaces: None,
            deep_snow_save: None,
            tracks: Default::default(),
        }
    }
}

/// What [`SimulationModeDesc`] was called while it only governed hair.
///
/// Kept because the name is in the engine's and the tools' signatures, and renaming a public
/// type is not worth a breaking change to say a thing the new name already says.
pub type HairModeDesc = SimulationModeDesc;

impl Default for EnvironmentDesc {
    fn default() -> Self {
        Self {
            skybox: None,
            sky_intensity: 1.0,
            image_sky_weight: 0.0,
            star_catalogue: None,
            exposure: 1.0,
            exposure_mode: None,
            bloom_threshold: 1.0,
            bloom_intensity: 0.35,
            gravity: [0.0, -9.81, 0.0],
            tonemapping: true,
            ambient_occlusion: None,
            anti_aliasing: AntiAliasingDesc::None,
            upscaler_quality: UpscalerQualityDesc::Quality,
            sharpness: DEFAULT_SHARPNESS,
            dynamic_gi: false,
            reflections: None,
            virtual_geometry: VirtualGeometryDesc::default(),
            grading: GradingDesc::default(),
            depth_of_field: None,
            motion_blur: None,
            shadows: ShadowsDesc::default(),
            fog: FogDesc::default(),
            toon: None,
            outline: None,
            hair: SimulationModeDesc::default(),
            cloth: SimulationModeDesc::default(),
            wind: None,
            weather: None,
            volumetric_clouds: None,
            parameters: BTreeMap::new(),
            navigation: None,
            floating_origin: None,
            physics_2d: None,
            ambient_2d: None,
            post_effects: Vec::new(),
            rules: None,
            seed: 1,
        }
    }
}

/// A cloud deck overhead ([`EnvironmentDesc::volumetric_clouds`]).
///
/// What the deck is *made of*. How much of it there is at any moment is the weather's
/// `cloud_cover`, which walks between presets; these are the numbers a level designer sets
/// once and a storm does not change. The Full tier ray-marches the deck and the Downlevel tier
/// draws a flat layer out of the same weather map, and both of them throw the same shadow on
/// the ground (see the rendering chapter and `ackee_render::clouds`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct VolumetricCloudsDesc {
    /// The deck's base and top, in metres above the world's origin. The default is a fair-
    /// weather cumulus layer: a base at fifteen hundred metres and two and a half kilometres
    /// of cloud over it.
    #[reflect(range(100.0, 12000.0))]
    pub bottom: f32,
    #[reflect(range(200.0, 16000.0))]
    pub top: f32,
    /// How much of the light a metre of solid cloud takes. Higher is a darker, more opaque
    /// deck; a tenth of the default is high cirrus the sun shows through.
    #[reflect(range(0.001, 0.05))]
    pub density: f32,
    /// How fine the billows are, as a multiple of the default: above one is smaller clouds
    /// with more of them, below one is a softer, larger sky.
    #[reflect(range(0.25, 4.0))]
    pub detail: f32,
    /// How deep the billows cut, 0 to 1: 0 is a smooth deck lit evenly by the sky, 1 one whose
    /// edges are eaten into and whose shape the sun models, over a grey base (the Full tier).
    #[reflect(range(0.0, 1.0))]
    #[serde(skip_serializing_if = "is_zero_f32")]
    pub billow: f32,
    /// How fast the deck is carried by the weather's wind, as a multiple of it. A cloud a
    /// kilometre and a half up does not travel at the speed the grass is bending at.
    #[reflect(range(0.0, 2.0), label = "Wind scale")]
    pub wind_scale: f32,
    /// Whether the deck throws a shadow on the ground. On by default; off is for a scene that
    /// wants the sky without the shading, and it is also what saves the 512-square map.
    pub shadow: bool,
    /// Whether the camera goes up among the clouds: they are then marched against the scene
    /// rather than painted on the sky, so they hide what is behind them, are seen from above
    /// and close round a camera inside them (the Full tier). Costs more; off by default.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub fly_through: bool,
}

impl Default for VolumetricCloudsDesc {
    /// The renderer's own defaults, written out rather than named: this crate knows nothing
    /// about the renderer (`ackee_scene` is below it), and
    /// `crates/ackee_engine/tests/seasons.rs` is where the two are held to each other.
    fn default() -> Self {
        Self {
            bottom: 1500.0,
            top: 4000.0,
            density: 0.012,
            detail: 1.0,
            billow: 0.0,
            wind_scale: 0.35,
            shadow: true,
            fly_through: false,
        }
    }
}

pub(crate) fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EntityDesc {
    /// Stable id that entity references in properties point at (see [`crate::ids`]). Unique
    /// within the scene; the editor assigns one to every entity it creates.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    /// Which of a scene's files a top-level entity is saved to while the editor holds a
    /// persistent scene and its sub-levels together (Phase 43b): 0 the persistent scene, `k`
    /// its `k`th sub-level. Never written to a file: the file an entity is in says it.
    #[serde(skip)]
    pub level: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Prefab file. Like every asset path in scenes and prefabs, relative to the game's
    /// asset directory (the directory of the startup scene).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefab: Option<String>,
    #[serde(skip_serializing_if = "is_default")]
    pub transform: TransformDesc,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh: Option<MeshDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<MaterialDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera: Option<CameraDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directional_light: Option<LightDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub point_light: Option<PointLightDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spot_light: Option<SpotLightDesc>,
    /// A rectangle of light in the entity's local XY plane.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rect_light: Option<RectLightDesc>,
    /// A disc of light facing the entity's forward.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disc_light: Option<DiscLightDesc>,
    /// Baked indirect light for the area around the entity (see `ackee bake`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_probes: Option<LightProbesDesc>,
    /// What smooth surfaces around the entity reflect (see the rendering chapter).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reflection_probe: Option<ReflectionProbeDesc>,
    /// The entity's local XZ plane as a mirror that shows the scene itself (see the rendering
    /// chapter's "Planar reflections").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub planar_reflection: Option<PlanarReflectionDesc>,
    /// Overrides of the scene-wide rendering settings, in force where the camera is inside
    /// the volume (see [`crate::volume`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render_volume: Option<crate::volume::RenderVolumeDesc>,
    /// A physically based sky in place of the cube-map one (see the rendering chapter). One
    /// entity in a scene carries it; the sun is whichever directional light casts the shadows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sky_atmosphere: Option<AtmosphereDesc>,
    /// A box or a sphere of thicker air around the entity (see the rendering chapter).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fog_volume: Option<FogVolumeDesc>,
    /// A cloud of smoke standing on the ground where the entity is: a smoke grenade's, a smoke
    /// pot's. Ray-marched as a volume on the Full tier (see [`SmokeVolumeDesc`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smoke_volume: Option<SmokeVolumeDesc>,
    /// A box that paints the surfaces inside it (see the rendering chapter).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decal: Option<DecalDesc>,
    /// Tiled heightmap ground centered on the entity (see the terrain chapter).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terrain: Option<TerrainDesc>,
    /// Keeps terrain collidable around the entity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streaming_source: Option<StreamingSourceDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rigid_body: Option<RigidBodyDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collider: Option<ColliderDesc>,
    /// Connects this entity's body to another body (or to the world).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub joint: Option<JointDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub character_controller: Option<CharacterControllerDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sprite: Option<SpriteDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera_2d: Option<Camera2dDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub particles: Option<ParticlesDesc>,
    /// An effect (Phase 76): a `*.fx.ron` of emitters built from module stacks, or a
    /// `*.particles.ron` read as the one-emitter effect it converts to. Its first emitter is
    /// this entity's, seeded as `particles` would be; the others are children named
    /// `<entity>/<emitter>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<String>,
    /// A ribbon left behind where the entity has been: a sword's swing, a car's lights
    /// (Phase 41e).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trail: Option<TrailDesc>,
    /// A property clip the entity plays: a door's swing, a light's flicker (Phase 42a).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub property_animation: Option<PropertyAnimationDesc>,
    /// Plays the skeletal animations of a skinned glTF mesh.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub animator: Option<AnimatorDesc>,
    /// The character the entity is: a `*.character.ron` naming its model, materials, ragdoll
    /// and the rest (see [`crate::character`]). An entity with a character and no `mesh`
    /// draws the character's model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub character: Option<CharacterDesc>,
    /// Rides on a joint of the parent entity's skeleton: a weapon in a hand, a hat on a head.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub socket: Option<SocketDesc>,
    /// A groom of strand hair that is not part of a character: a wig on a stand, a horse's
    /// mane (see [`HairDesc`]). A character names its own grooms in its file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hair: Option<HairDesc>,
    /// Cloth that is not part of a character: a flag, a curtain, a banner (see [`ClothDesc`]).
    /// A character names its garments in its `*.cloth.ron` side-cars.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cloth: Option<ClothDesc>,
    /// Physics bodies for the skinned mesh's bones.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ragdoll: Option<RagdollDesc>,
    /// Sent from the server to clients in networked play (see the networking chapter).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replicated: Option<ReplicatedDesc>,
    /// Local wind around the entity: a fan, a vent, the calm behind a wall (see
    /// [`WindZoneDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wind_zone: Option<WindZoneDesc>,
    /// An off-mesh navigation link from the entity to a point in its frame: a jump, a drop,
    /// a ladder, a lift (see [`crate::navigation::NavLinkDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nav_link: Option<crate::navigation::NavLinkDesc>,
    /// A box that paints a navigation area onto the floor inside it (see
    /// [`crate::navigation::NavAreaDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nav_area: Option<crate::navigation::NavAreaDesc>,
    /// A box or a sphere whose reverb the listener hears while inside it (see
    /// [`ReverbZoneDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reverb_zone: Option<ReverbZoneDesc>,
    /// A box that keeps sub-levels in the world while a streaming source is inside it (see
    /// [`StreamingVolumeDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streaming_volume: Option<StreamingVolumeDesc>,
    /// An agent's memory: typed keys (Phase 45, see [`crate::ai::BlackboardDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blackboard: Option<crate::ai::BlackboardDesc>,
    /// The behaviour tree the agent runs (see [`crate::ai::BehaviourDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behaviour: Option<crate::ai::BehaviourDesc>,
    /// What the agent sees, hears and feels (see [`crate::ai::PerceptionDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub perception: Option<crate::ai::PerceptionDesc>,
    /// What agents' sight can find (see [`crate::ai::PerceivableDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub perceivable: Option<crate::ai::PerceivableDesc>,
    /// Wheels, an engine and brakes on a dynamic chassis (see [`crate::vehicle::VehicleDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vehicle: Option<crate::vehicle::VehicleDesc>,
    /// A body of water placed here (see [`crate::water::WaterBodyDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub water_body: Option<crate::water::WaterBodyDesc>,
    /// Floats a dynamic body on the water (see [`crate::water::BuoyancyDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buoyancy: Option<crate::water::BuoyancyDesc>,
    /// Lets a character swim (see [`crate::water::SwimmerDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swimmer: Option<crate::water::SwimmerDesc>,
    /// The weather inside a shape (see [`crate::weather_map::WeatherVolumeDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weather_volume: Option<crate::weather_map::WeatherVolumeDesc>,
    /// A storm cell that starts here and drifts with the wind (see
    /// [`crate::weather_map::StormCellDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storm_cell: Option<crate::weather_map::StormCellDesc>,
    /// A source of wind round the entity (see [`crate::weather_map::WindMotorDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wind_motor: Option<crate::weather_map::WindMotorDesc>,
    /// Gameplay tags the entity carries (Phase 54a): dotted names from the project's
    /// `tags.ron`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    /// Attributes (Phase 54b), by name: their base and bounds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attributes:
        Option<std::collections::BTreeMap<String, ackee_gameplay::attributes::AttributeDesc>>,
    /// Interactions the entity offers agents and the player (Phase 54e).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub smart_object: Option<ackee_gameplay::smart_objects::SmartObjectDesc>,
    /// The state graph the entity runs (Phase 87a, see [`crate::ai::StateMachineDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_machine: Option<crate::ai::StateMachineDesc>,
    /// The `*.ability.ron` files the entity is granted from the start (Phase 87b).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub abilities: Option<Vec<String>>,
    /// A gameplay camera rig (Phase 87c, see [`crate::gameplay::CameraRigDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera_rig: Option<crate::gameplay::CameraRigDesc>,
    /// A cinematic camera rig: a rail, a crane, look-at, focus and a handheld shake (Phase
    /// 81b, see [`ackee_gameplay::cine::CineRigDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cine_camera: Option<ackee_gameplay::cine::CineRigDesc>,
    /// A pawn a player possesses as the scene starts (Phase 87d, see
    /// [`crate::gameplay::PawnDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pawn: Option<crate::gameplay::PawnDesc>,
    /// A cell of an interior, for room and portal culling (see [`RoomDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room: Option<RoomDesc>,
    /// An opening between rooms, or between a room and the outside (see [`PortalDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub portal: Option<PortalDesc>,
    /// A tilemap (Phase 58a): layers of tiles from a tile set, drawn in chunks, its collision
    /// layers made into 2D chains and light occluders.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tilemap: Option<ackee_2d::tilemap::Tilemap>,
    /// 2D physics (Phase 58b): a body, a collider, a joint and a character, in the XY plane.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub physics_2d: Option<ackee_2d::physics::Physics2dDesc>,
    /// A 2D light (Phase 58c).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_2d: Option<ackee_2d::light::Light2dDesc>,
    /// A 2D skeleton from DragonBones JSON (Phase 58d).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skeleton_2d: Option<ackee_2d::skeleton::Skeleton2dDesc>,
    /// A UI canvas on a quad in the scene (Phase 59c): gameplay draws into it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world_canvas: Option<crate::ui::WorldCanvasDesc>,
    /// The body breaks into pieces (see [`crate::destruction::DestructibleDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destructible: Option<crate::destruction::DestructibleDesc>,
    /// The mesh squashes and springs back (see [`crate::destruction::SoftBodyDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soft_body: Option<crate::destruction::SoftBodyDesc>,
    /// The light flares in the camera's lens (see [`crate::render_extras::LensFlareDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lens_flare: Option<crate::render_extras::LensFlareDesc>,
    /// A crowd of a baked mesh (see [`crate::render_extras::VatCrowdDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vat_crowd: Option<crate::render_extras::VatCrowdDesc>,
    /// The model drawn as an impostor in the distance (see
    /// [`crate::render_extras::ImpostorDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub impostor: Option<crate::render_extras::ImpostorDesc>,
    /// A blockout shape the editor builds the mesh and collider from (Phase 78a, see
    /// [`crate::level_design::BlockoutDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blockout: Option<crate::level_design::BlockoutDesc>,
    /// A spline the editor bends a mesh along and places instances on (Phase 78b, see
    /// [`crate::level_design::SplineDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spline: Option<crate::level_design::SplineDesc>,
    /// Vertex colour painted on this instance of its model (Phase 78c, see
    /// [`crate::level_design::VertexPaintDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vertex_paint: Option<crate::level_design::VertexPaintDesc>,
    /// A point graph run inside a box (Phase 79, see [`ProceduralDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub procedural: Option<ProceduralDesc>,
    /// The scene's streaming grid, HLOD, data layers and bookmarks (Phase 77, see
    /// [`crate::far_field::WorldPartitionDesc`]): on one entity of the persistent scene.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world_partition: Option<crate::far_field::WorldPartitionDesc>,
    /// The grid layer a top-level entity streams in (Phase 77c): it is kept in the world only
    /// while its cell is in range. None stays in the persistent scene.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grid_layer: Option<String>,
    /// The data layer the entity belongs to (Phase 77d): it is in the world only while that
    /// layer is on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_layer: Option<String>,
    /// Instanced foliage painted onto surfaces, from a file (Phase 77f, see
    /// [`crate::foliage_paint::PaintedFoliageDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub painted_foliage: Option<crate::foliage_paint::PaintedFoliageDesc>,
    /// A box the editor fills with painted foliage (Phase 77f, see
    /// [`crate::foliage_paint::FoliageVolumeDesc`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foliage_volume: Option<crate::foliage_paint::FoliageVolumeDesc>,
    /// Gameplay (script) components.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<ComponentDesc>,
    /// Child entities. Their transforms are relative to this entity.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<EntityDesc>,
}

impl EntityDesc {
    /// This entity without its children.
    pub fn without_children(&self) -> Self {
        Self {
            children: Vec::new(),
            ..self.clone()
        }
    }

    /// This entity and its descendants, parents first.
    pub fn visit_mut(&mut self, f: &mut impl FnMut(&mut EntityDesc)) {
        f(self);
        for child in &mut self.children {
            child.visit_mut(f);
        }
    }

    /// This entity and its descendants, parents first.
    pub fn visit(&self, f: &mut impl FnMut(&EntityDesc)) {
        f(self);
        for child in &self.children {
            child.visit(f);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransformDesc {
    #[serde(skip_serializing_if = "is_zero")]
    pub translation: [f32; 3],
    /// Euler angles in degrees, applied Y (yaw), then X (pitch), then Z (roll).
    #[serde(skip_serializing_if = "is_zero")]
    pub rotation: [f32; 3],
    #[serde(skip_serializing_if = "is_one")]
    pub scale: [f32; 3],
    /// If set, overrides `rotation` so the entity's forward (-Z) faces this point.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look_at: Option<[f32; 3]>,
}

fn is_zero(v: &[f32; 3]) -> bool {
    *v == [0.0; 3]
}

fn is_one(v: &[f32; 3]) -> bool {
    *v == [1.0; 3]
}

impl Default for TransformDesc {
    fn default() -> Self {
        Self {
            translation: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0; 3],
            look_at: None,
        }
    }
}

impl TransformDesc {
    pub fn to_transform(&self) -> Transform {
        let [yaw, pitch, roll] =
            [self.rotation[1], self.rotation[0], self.rotation[2]].map(f32::to_radians);
        let mut transform = Transform {
            translation: Vec3::from(self.translation),
            rotation: Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll),
            scale: Vec3::from(self.scale),
        };
        if let Some(target) = self.look_at {
            transform = transform.looking_at(Vec3::from(target), Vec3::Y);
        }
        transform
    }

    pub fn from_transform(transform: &Transform) -> Self {
        let (yaw, pitch, roll) = transform.rotation.to_euler(EulerRot::YXZ);
        Self {
            translation: transform.translation.to_array(),
            rotation: [pitch.to_degrees(), yaw.to_degrees(), roll.to_degrees()],
            scale: transform.scale.to_array(),
            look_at: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MeshDesc {
    /// Unit cube (side 1).
    Cube,
    /// Sphere of radius 0.5.
    Sphere,
    /// Square of side 1 in the XZ plane; `uv_repeat` tiles the texture.
    Plane { uv_repeat: f32 },
    /// Capsule along Y.
    Capsule { radius: f32, half_height: f32 },
    /// First primitive of a glTF file, relative to the scene's directory.
    Gltf(String),
    /// A glTF file drawn as virtual geometry: every primitive of it, cut into a cluster DAG at
    /// cook time and streamed a page at a time, so a source mesh of millions of triangles
    /// costs what it covers on the screen rather than what it holds.
    ///
    /// The path is the model's, the same as [`MeshDesc::Gltf`]; what changes is how it is
    /// cooked and drawn. A `<model>.model.ron` beside the file with `virtual: true` does the
    /// same thing for every reference to it at once ([`ModelSettings`]).
    Virtual(String),
}

impl MeshDesc {
    /// The glTF file this mesh comes from, for the two variants that name one.
    ///
    /// [`MeshDesc::Gltf`] and [`MeshDesc::Virtual`] differ in how a model is cooked and drawn
    /// and not in where it is, so everything that only wants the file — the hull cook, the
    /// light bake, the editor's bounds — asks here instead of matching both.
    pub fn model(&self) -> Option<&str> {
        match self {
            Self::Gltf(path) | Self::Virtual(path) => Some(path.as_str()),
            _ => None,
        }
    }

    /// Whether the mesh is drawn as virtual geometry.
    pub fn is_virtual(&self) -> bool {
        matches!(self, Self::Virtual(_))
    }
}

/// One coarser version of a model, and how small on screen the model has to get before it is
/// used instead.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LodDesc {
    /// The glTF file for this level, relative to the asset root. A level with no file is the
    /// model itself, which is what the first entry usually is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The fraction of the screen's height the model's bounding sphere covers, at or above
    /// which this level is used. Levels are written finest first, so this falls down the list.
    pub screen_size: f32,
    /// Written by an import: a level the source carried by name (`_LOD1` onwards), one the
    /// simplifier made, or the entry for the model itself that leads them. A reimport replaces
    /// these and keeps every entry without the flag, which is how a level written by hand
    /// survives it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub imported: bool,
    /// A material file (`*.material.ron`, relative to the asset root) this level's mesh wears
    /// instead of the entity's: an opaque shell standing in for alpha-tested leaves far off,
    /// which then draws through the opaque pipeline. Unset, the level wears what the entity
    /// does, as every level did before levels had materials.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
}

/// `<model>.model.ron`: how a glTF file is cooked, beside the file it is about.
///
/// The only settings a model has so far are about virtual geometry. Naming a model
/// [`MeshDesc::Virtual`] in one scene and `Gltf` in another would have `ackee cook` build both
/// forms of it; a settings file says it once, for every reference there is, which is what a
/// model of two million triangles wants — nothing should be able to put it on the vertex path
/// by accident.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ModelSettings {
    /// Cook the model as virtual geometry, whatever the scenes call it.
    #[serde(rename = "virtual")]
    pub virtual_geometry: bool,
    /// Coarser versions of the model, finest first, each with the size on screen it takes
    /// over at. A model with none of these is drawn at one level however small it gets, which
    /// is what every model in the engine did before this.
    ///
    /// Virtual geometry needs none of this -- its whole point is that the cut through its DAG
    /// is the level of detail -- so a model that is both keeps the DAG and ignores the list.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lods: Vec<LodDesc>,
    /// How wide the crossover between two levels is, as a fraction of the threshold. Inside
    /// it both levels are drawn, dithered, so the change happens over a few frames of walking
    /// rather than in one.
    #[serde(skip_serializing_if = "is_default_fade")]
    pub lod_fade: f32,
    /// Every level is the whole model: each level's glTF carries all of the model's
    /// primitives (a tree's bark and its leaves), and each level draws its own further
    /// primitives, with their own materials, in place of the model's. Off, a model's further
    /// primitives draw at full detail at every distance beside whichever level its first
    /// primitive is at, which is what every model did before levels had parts.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub lod_primitives: bool,
    /// The screen error in pixels this model's clusters are picked at, overriding
    /// `[rendering] virtual_geometry_error`. Below a pixel is finer than the screen can show;
    /// above it trades detail for triangles, which is what a background model wants.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<f32>,
    /// Where the model was imported from and how, for a model `ackee import` or the editor
    /// wrote. Reimporting reads this and nothing else, so the settings file is the whole
    /// recipe: commit it beside the model and anyone can rebuild the model from its source.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import: Option<ImportSettings>,
    /// The collision the model brings with it, for whoever places it: the editor gives an
    /// entity that uses the model one child collider per entry, each at its `translation` and
    /// `rotation`, so a rock dragged into a level is solid without anyone drawing its shape.
    ///
    /// An import writes this list from [`ImportSettings::collider`] and owns it: a reimport
    /// replaces it. The shapes are in the model's own frame, in metres, as the importer
    /// wrote the model: boxes and spheres from the source's `UBX_` and `USP_` meshes (or the
    /// model's bounds), and hulls or triangle meshes naming a glTF beside the model
    /// (`<model>_UCX0.glb`, `<model>_collision.glb`) or the model itself, relative to the
    /// asset root like every other path in a scene. A mesh shape's file holds its triangles
    /// already in the model's frame, so its entry has no offset.
    ///
    /// Nothing at run time reads this: a placed model's collider is a scene's
    /// [`ColliderDesc`] like any other, so a level made before the model gained colliders is
    /// unchanged by it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub colliders: Vec<ModelCollider>,
    /// Attachment points the source named with Unreal's `SOCKET_` prefix, where the model has
    /// no skeleton to carry them (the prefix is dropped: `SOCKET_Muzzle` is `Muzzle`).
    ///
    /// A skinned model keeps a socket node below a bone as a weightless joint of its skeleton,
    /// which is what a socket is to the animation system and what a scene's
    /// [`SocketDesc::joint`] can name. A static model has no skeleton and no animator, so its
    /// sockets are written here instead, in the model's frame, for the editor and for
    /// gameplay that looks them up by name. An import owns this list as it owns `colliders`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sockets: Vec<ModelSocket>,
    /// Smaller vertices (Phase 75e): the cook puts the model's normals and tangents onto
    /// octahedral 16-bit grids, its texture coordinates into half floats and its skin weights
    /// into 16 bits (`ackee_asset::compact_vertex`), the precision of the 28-byte vertex.
    /// Off, the model cooks byte for byte as it always has.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub compact_vertices: bool,
}

/// One collider a model brings with it ([`ModelSettings::colliders`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelCollider {
    pub shape: ShapeDesc,
    /// Where the shape's centre sits in the model's frame, in metres.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub translation: [f32; 3],
    /// How the shape is turned in the model's frame, a quaternion `[x, y, z, w]`.
    #[serde(
        default = "identity_quaternion",
        skip_serializing_if = "is_identity_quaternion"
    )]
    pub rotation: [f32; 4],
}

/// A named attachment point of a static model ([`ModelSettings::sockets`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelSocket {
    /// The node's name without its `SOCKET_` prefix.
    pub name: String,
    /// In the model's frame, in metres.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub translation: [f32; 3],
    /// A quaternion, `[x, y, z, w]`.
    #[serde(
        default = "identity_quaternion",
        skip_serializing_if = "is_identity_quaternion"
    )]
    pub rotation: [f32; 4],
}

fn identity_quaternion() -> [f32; 4] {
    [0.0, 0.0, 0.0, 1.0]
}

fn is_identity_quaternion(rotation: &[f32; 4]) -> bool {
    *rotation == identity_quaternion()
}

/// How a model was brought in from a source file (Phase 24): an FBX, an OBJ, a compressed
/// glTF, or a glTF copied as it was.
///
/// The runtime never reads this. It is for the importer, which writes it beside the plain
/// glTF it produces, and for reimporting when the source changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportSettings {
    /// The source file: relative to the model's own directory with forward slashes where
    /// that reaches it without leaving the project, and absolute otherwise.
    pub source: String,
    /// A hash of the source file's bytes when it was last imported, as sixteen hex digits,
    /// so a changed source is noticed without trusting modification times.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source_hash: String,
    /// The preset the settings came from, if any (`*.importpreset.ron`, by name).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// A multiplier on top of the source's own units, which the importer converts to meters.
    pub scale: f32,
    /// Which way is up in the source. `Auto` trusts the file (FBX records it; glTF is Y-up
    /// by definition; OBJ says nothing and is taken as Y-up).
    #[serde(skip_serializing_if = "is_default")]
    pub up_axis: UpAxis,
    /// Merge every static primitive that shares a material into one.
    #[serde(skip_serializing_if = "is_default")]
    pub merge_meshes: bool,
    /// Keep the source's tangents where it has them, or always rebuild them with MikkTSpace.
    #[serde(skip_serializing_if = "is_default")]
    pub tangents: TangentImport,
    /// Imported material slots, by name, mapped onto existing `*.material.ron` files. A slot
    /// that is not listed keeps the material the source gave it.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub materials: BTreeMap<String, String>,
    /// What becomes the model's collider when it is placed.
    #[serde(skip_serializing_if = "is_default")]
    pub collider: ColliderImport,
    /// Coarser levels generated with the simplifier, written into the settings' `lods`
    /// after any levels written by hand.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lods: Option<AutoLods>,
    /// Maps baked from a high-poly mesh onto the model's UVs as it is imported (Phase 57h),
    /// written beside it with a material that uses them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_maps: Option<MeshMapImport>,
}

/// Maps an import bakes from a high-poly mesh onto the imported model's first UV set (Phase
/// 57h): rays from a cage round the model -- its surface pushed out by `ray_distance`, or a
/// cage mesh -- back into the high-poly mesh.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MeshMapImport {
    /// The high-poly model whose detail is baked, written as `source` is: relative to the
    /// model's directory where that reaches it inside the project, absolute otherwise. Read
    /// with the import's scale and up axis.
    pub high_poly: String,
    /// A cage: the imported model moved out round the high-poly one, with the same vertices
    /// and triangles. Without one, rays start `ray_distance` out along the normals.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cage: Option<String>,
    /// The maps' size in texels, a side.
    pub size: u32,
    /// How far out the cage is, in metres, when there is no cage mesh.
    pub ray_distance: f32,
    /// Rays a texel for ambient occlusion, and how far one may go before it counts as open.
    pub ao_rays: u32,
    pub ao_distance: f32,
    /// Which maps are written: the tangent-space normal, ambient occlusion, thickness,
    /// curvature and position.
    pub normal: bool,
    pub ambient_occlusion: bool,
    pub thickness: bool,
    pub curvature: bool,
    pub position: bool,
}

impl Default for MeshMapImport {
    fn default() -> Self {
        Self {
            high_poly: String::new(),
            cage: None,
            size: 1024,
            ray_distance: 0.05,
            ao_rays: 32,
            ao_distance: 0.5,
            normal: true,
            ambient_occlusion: true,
            thickness: false,
            curvature: false,
            position: false,
        }
    }
}

impl Default for ImportSettings {
    fn default() -> Self {
        Self {
            source: String::new(),
            source_hash: String::new(),
            preset: None,
            scale: 1.0,
            up_axis: UpAxis::Auto,
            merge_meshes: false,
            tangents: TangentImport::Keep,
            materials: BTreeMap::new(),
            collider: ColliderImport::Convention,
            lods: None,
            mesh_maps: None,
        }
    }
}

impl ImportSettings {
    /// Whether the settings change nothing about the source's geometry, so a glTF with
    /// nothing to decode can be copied as it is rather than rewritten.
    pub fn is_identity(&self) -> bool {
        self.scale == 1.0
            && self.up_axis == UpAxis::Auto
            && !self.merge_meshes
            && self.tangents == TangentImport::Keep
            && self.materials.is_empty()
            && self.lods.is_none()
    }
}

/// Which way is up in an imported file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum UpAxis {
    #[default]
    Auto,
    Y,
    Z,
}

/// Whether an import keeps the source's tangents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TangentImport {
    /// Keep them where the source has them and generate them where it does not.
    #[default]
    Keep,
    /// Always generate them.
    Regenerate,
}

/// What an import makes the model's collider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ColliderImport {
    /// No collider.
    None,
    /// Meshes named after Unreal's convention (`UCX_`, `UBX_`, `USP_`) become the collider,
    /// and a model without them gets none.
    #[default]
    Convention,
    /// A box around the model.
    Box,
    /// The convex hull of the model.
    Convex,
    /// The model's own triangles, for static level geometry.
    Mesh,
    /// The model cut into convex pieces (Phase 75f, V-HACD): up to sixteen hulls written
    /// beside it as `<model>_UCX0.glb` onwards, the way Unreal's `UCX_` meshes are. A concave
    /// prop that a dynamic body must be, or one too detailed to collide with as triangles.
    Decompose,
}

/// Levels of detail an import generates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoLods {
    /// How many coarser levels to make.
    pub count: u32,
    /// Each level keeps this fraction of the previous level's triangles.
    pub ratio: f32,
}

impl Default for AutoLods {
    fn default() -> Self {
        Self {
            count: 3,
            ratio: 0.5,
        }
    }
}

/// The suffix of a model settings file.
pub const MODEL_SETTINGS_SUFFIX: &str = ".model.ron";

/// The crossover a model gets when its settings say nothing.
pub const DEFAULT_LOD_FADE: f32 = 0.1;

fn is_default_fade(fade: &f32) -> bool {
    *fade == 0.0 || *fade == DEFAULT_LOD_FADE
}

impl ModelSettings {
    /// The settings file that belongs to a model, whether or not it exists: the model's path
    /// with [`MODEL_SETTINGS_SUFFIX`] appended, so `statue.gltf` is
    /// `statue.gltf.model.ron` and a `.glb` and a `.gltf` of the same name keep their own.
    pub fn path_for(model: &Path) -> std::path::PathBuf {
        let mut name = model.as_os_str().to_owned();
        name.push(MODEL_SETTINGS_SUFFIX);
        name.into()
    }

    /// Loads a model's settings, or the defaults when it has no settings file.
    pub fn load_for(model: &Path) -> Result<Self, SceneError> {
        let path = Self::path_for(model);
        match ackee_vfs::read_to_string(&path) {
            Ok(text) => Self::parse(&text, &path),
            Err(_) => Ok(Self::default()),
        }
    }

    /// [`Self::load_for`], kept in `cache` while the settings file stays the same: a model's
    /// settings are asked for every time an entity with the model spawns.
    pub fn load_for_cached(
        model: &Path,
        cache: &mut ParsedFiles<Self>,
    ) -> Result<Self, SceneError> {
        let path = Self::path_for(model);
        cache.get_or_parse(&path, |path| match ackee_vfs::read_to_string(path) {
            Ok(text) => Self::parse(&text, path),
            Err(_) => Ok(Self::default()),
        })
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        let settings: Self = ron::from_str(text).map_err(|e| SceneError::Parse {
            path: path.into(),
            message: e.to_string(),
        })?;
        if settings
            .error
            .is_some_and(|error| error <= 0.0 || !error.is_finite())
        {
            return Err(SceneError::Parse {
                path: path.into(),
                message: "`error` is a screen error in pixels and must be above zero".into(),
            });
        }
        // Levels are written finest first, and a list that does not fall is one where a level
        // below the first can never be reached.
        let mut previous = f32::INFINITY;
        for level in &settings.lods {
            if !(level.screen_size.is_finite() && level.screen_size >= 0.0) {
                return Err(SceneError::Parse {
                    path: path.into(),
                    message: "a level of detail's `screen_size` is a fraction of the screen".into(),
                });
            }
            if level.screen_size > previous {
                return Err(SceneError::Parse {
                    path: path.into(),
                    message: "levels of detail go finest first, so `screen_size` must fall".into(),
                });
            }
            previous = level.screen_size;
        }
        Ok(settings)
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("model settings always serialize")
    }
}

/// How a material shades and blends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, Reflect)]
pub enum MaterialTemplate {
    /// Opaque, lit by lights and ambient light.
    #[default]
    Lit,
    /// Opaque, base color plus emissive with no lighting.
    Unlit,
    /// Lit, with texels whose alpha is below `alpha_cutoff` cut out (also from shadows).
    Masked,
    /// Lit and alpha-blended, drawn after opaque surfaces from back to front. Casts no
    /// shadows.
    Transparent,
    /// Skin: it scatters, its specular is two lobes rather than one, and it has pores,
    /// wrinkles and peach fuzz. Drawn by the lit pipeline; what changes is the shading.
    Skin,
    /// An eye: one mesh, with the iris seen through a refracting cornea.
    Eye,
    /// Teeth: a short scattering profile, darkening towards the back of the mouth.
    Teeth,
    /// The wet strip where the lid meets the eye: specular only, and alpha blended.
    Tearline,
    /// A transparent shell over the eye that darkens what is behind it, standing in for the
    /// contact shadow the lid casts.
    EyeOcclusion,
}

impl MaterialTemplate {
    /// Whether this template shades a face rather than an ordinary surface.
    ///
    /// The five that do take over three of the texture slots ([`MaterialDesc::region_map`] and
    /// its two neighbours), which is why so much of the validation below turns on this one
    /// question.
    pub fn is_face(self) -> bool {
        !matches!(
            self,
            Self::Lit | Self::Unlit | Self::Masked | Self::Transparent
        )
    }

    /// Whether this template is one of the eye's three primitives, which share their
    /// parameters.
    pub fn is_eye(self) -> bool {
        matches!(self, Self::Eye | Self::Tearline | Self::EyeOcclusion)
    }
}

/// A material: inline in a scene or prefab, or a `*.material.ron` file named by `asset`.
///
/// Entities whose materials are the same (the same file, or equal inline fields, on the same
/// mesh source) share one GPU material.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct MaterialDesc {
    /// A material file (`*.material.ron`, relative to the asset directory) to use instead of
    /// the fields below.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(asset, label = "Material file")]
    pub asset: Option<String>,
    #[serde(skip_serializing_if = "is_default")]
    pub template: MaterialTemplate,
    /// Linear RGBA.
    #[reflect(color, label = "Base color")]
    pub base_color: [f32; 4],
    /// sRGB image file, relative to the scene's directory. Unset uses the glTF texture (if any).
    #[reflect(asset)]
    pub texture: Option<String>,
    #[reflect(range(0.0, 1.0))]
    pub metallic: f32,
    #[reflect(range(0.0, 1.0))]
    pub roughness: f32,
    /// Linear RGB, added on top of lighting.
    #[reflect(color)]
    pub emissive: [f32; 3],
    /// Tangent-space normal map (linear). Unset uses the glTF normal map (if any).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(asset, label = "Normal map")]
    pub normal_map: Option<String>,
    /// Roughness in G and metallic in B (linear); multiplies `metallic` and `roughness`.
    /// Unset uses the glTF map (if any).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(asset, label = "Metallic-roughness map")]
    pub metallic_roughness_map: Option<String>,
    /// Ambient occlusion in R (linear). Unset uses the glTF map (if any).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(asset, label = "Occlusion map")]
    pub occlusion_map: Option<String>,
    /// sRGB; multiplies `emissive`. Unset uses the glTF map (if any).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(asset, label = "Emissive map")]
    pub emissive_map: Option<String>,
    /// Scales the normal map's X and Y.
    #[serde(skip_serializing_if = "is_one_f32")]
    #[reflect(range(0.0, 2.0))]
    pub normal_scale: f32,
    /// Height in R (linear), 0 at the deepest point and 1 at the surface. Parallax walks it
    /// to find where the eye really lands on a bumpy surface, which is the difference between
    /// a normal map and something with depth in it. The Full tier's; Downlevel ignores it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(asset, label = "Height map")]
    pub height_map: Option<String>,
    /// How deep the height map goes, in UV units. A twentieth is a brick course; past a tenth
    /// the silhouette gives the flat surface away.
    #[serde(skip_serializing_if = "is_height_scale")]
    #[reflect(range(0.0, 0.2), step = 0.005)]
    pub height_scale: f32,
    /// Tangent-space normals (linear) tiled over the surface for the grain a base normal map
    /// has no resolution for: pores, concrete, brushed metal. The Full tier's.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(asset, label = "Detail normal map")]
    pub detail_normal_map: Option<String>,
    /// How many times the detail normal tiles across the base UVs.
    #[serde(skip_serializing_if = "is_detail_scale")]
    #[reflect(range(1.0, 64.0), step = 1.0)]
    pub detail_scale: f32,
    /// How strongly it counts. Zero is the detail normal off, which is the default, so a
    /// material that names one still has to say how much of it it wants.
    #[serde(skip_serializing_if = "is_zero_f32")]
    #[reflect(range(0.0, 2.0))]
    pub detail_strength: f32,
    /// 0 ignores the occlusion map, 1 applies it fully.
    #[serde(skip_serializing_if = "is_one_f32")]
    #[reflect(range(0.0, 1.0))]
    pub occlusion_strength: f32,
    /// Masked materials cut out texels whose alpha is below this.
    #[serde(skip_serializing_if = "is_half")]
    #[reflect(range(0.0, 1.0))]
    pub alpha_cutoff: f32,
    /// Draws back faces too (with flipped normals).
    #[serde(skip_serializing_if = "is_default")]
    pub double_sided: bool,
    /// Whether the weather touches this surface: rain wets it and darkens it, water pools in
    /// its hollows and snow settles on its up-facing parts (the surface state, see the
    /// rendering chapter).
    ///
    /// True by default, because most of a scene is outdoors and a scene with no weather has no
    /// surface state for this to read. False is what an interior sets — a floor under a roof
    /// the sky-exposure cook did not see, a prop in a cellar — and it is what every template
    /// but `Lit` gets whatever it says here: skin, an eye, teeth and hair are shaded as what
    /// they are and not as a wet pavement.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub weather: bool,
    /// How much darker this surface goes when it is wet, 0 to 1: the light that gets into the
    /// pores and does not come back out.
    ///
    /// Half — the default — is stone, brick, concrete, soil and cloth. Zero is glass, polished
    /// stone and painted metal, which take the gloss of a wet surface without the darkening,
    /// because the water has nowhere to go. Ignored where `weather` is false.
    #[serde(skip_serializing_if = "is_half")]
    #[reflect(range(0.0, 1.0))]
    pub porosity: f32,
    /// The surface leans along the wind, further the higher it is above its entity's own
    /// origin: flags, banners, bunting, a sapling. Nothing at or below the origin moves, so a
    /// mesh meant to sway is one whose origin sits where it is anchored.
    ///
    /// The vertex stage does it, in the forward, shadow and pre-pass paths alike, so a banner
    /// waves, its shadow waves with it and it leaves a motion vector. How far it leans is the
    /// wind's business (`environment.weather`, or whatever gameplay sets); what a material
    /// says is whether the wind moves it at all. A skinned or morphing mesh does not sway: a
    /// cloak is already being moved by cloth and a skeleton.
    #[serde(skip_serializing_if = "is_default")]
    pub sway: bool,
    /// Whether this surface casts shadows: into the sun's cascades, spot and point light
    /// shadows, the rain occlusion map and the coloured-shadow layer. `None` -- the default --
    /// casts, as every material always has; `Some(false)` is for a surface that is a light
    /// rather than a thing light falls on (a neon tube, a muzzle flash, a lamp's glass) or
    /// that should not throw a shadow for any other reason. `Transparent` materials cast only
    /// into the coloured-shadow layer, and only where it is on.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(label = "Cast shadows")]
    pub cast_shadows: Option<bool>,
    /// A first-person view model: a gun or the hands parented to the camera, drawn in front of
    /// the world so that a wall the player walks into never cuts through them (see the
    /// rendering chapter). It casts no shadow whatever `cast_shadows` says, and takes no
    /// decals and no weather; it is still lit, toon-shaded and outlined where it really is.
    #[serde(skip_serializing_if = "is_default")]
    #[reflect(label = "View model")]
    pub view_model: bool,
    /// Whether the scene's toon shading (`environment.toon`) draws this surface. `None`
    /// follows the scene, `Some(false)` keeps this material physically shaded in a toon scene
    /// -- a screen, a lamp's glass, a character's eyes. Skin, eyes, teeth and hair are always
    /// shaded as what they are.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(label = "Toon shading")]
    pub toon: Option<bool>,
    /// A global material parameter (`environment.parameters`, or set from gameplay) whose
    /// rgba multiplies `base_color`. One value can then tint or darken every material that
    /// names it, in the frame it changes.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(label = "Base color parameter")]
    pub base_color_parameter: Option<String>,
    /// A global material parameter whose x multiplies `roughness`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(label = "Roughness parameter")]
    pub roughness_parameter: Option<String>,
    /// A global material parameter whose rgb multiplies `emissive`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(label = "Emissive parameter")]
    pub emissive_parameter: Option<String>,
    /// The layers over the base slab: clearcoat, sheen, transmission and the rest of the
    /// glTF material extensions. A material without this section is the plain
    /// metallic-roughness material it always was.
    #[serde(skip_serializing_if = "is_default")]
    #[reflect(skip)]
    pub layers: MaterialLayersDesc,
    /// A `*.diffusion.ron` profile, relative to the asset directory: light goes into this
    /// surface and comes out a little way away rather than bouncing off it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(asset, label = "Diffusion profile")]
    pub diffusion: Option<String>,
    /// Skin's own parameters, for a `Skin` material. A material that names none still
    /// scatters and still has two specular lobes, which is most of the difference between
    /// skin and a plastic ball of the same colour.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(skip)]
    pub skin: Option<SkinDesc>,
    /// The eye's, shared by `Eye`, `Tearline` and `EyeOcclusion`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(skip)]
    pub eye: Option<EyeDesc>,
    /// Teeth's.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(skip)]
    pub teeth: Option<TeethDesc>,
    /// The slot the emissive map would have taken. `Skin`: the region mask, one region per
    /// channel. `Eye`: the iris, sampled where the refracted view lands on it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(asset, label = "Region map")]
    pub region_map: Option<String>,
    /// The slot the clearcoat map would have taken. `Skin`: the tiling pore normal, in X and
    /// Y. `Eye`: the vein map, in red.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(asset, label = "Micro map")]
    pub micro_map: Option<String>,
    /// The slot the sheen map would have taken: three wrinkle normal maps stacked in rows,
    /// X and Y of each row its normal and the blue its region. `Skin` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(asset, label = "Wrinkle map")]
    pub wrinkle_map: Option<String>,
    /// A material graph (`*.matgraph.ron`, Phase 74) or another material file
    /// (`*.material.ron`) this material is an instance of. With a parent, the template and
    /// its maps and factors above are not read: the graph says what the surface is, and
    /// `parameters` override its parameters -- and the parent's overrides, through any depth
    /// of parents. The flags above (`double_sided`, `cast_shadows`, `weather`, `porosity`,
    /// `sway`, `view_model`, `toon`) still apply.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(asset, label = "Parent material")]
    pub parent: Option<String>,
    /// Values for the graph's parameters, by name: a scalar, a vector, a texture file or a
    /// static switch. Only read where `parent` is set.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[reflect(skip)]
    pub parameters: BTreeMap<String, GraphParameter>,
}

/// A material instance's value for one of its graph's parameters (Phase 74c).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum GraphParameter {
    /// A scalar parameter's value.
    Scalar(f32),
    /// A vector parameter's (a colour is linear RGBA).
    Vector([f32; 4]),
    /// A texture parameter's file, relative to the asset root.
    Texture(String),
    /// A static switch, which picks a branch when the material is cooked.
    Switch(bool),
}

/// How many wrinkle maps one skin material blends: the rows of a single wrinkle texture.
///
/// The same three the renderer has room for. It is repeated here rather than imported because
/// a scene file is parsed where no renderer exists, and a number a file can be wrong about is
/// a number this crate has to know.
pub const WRINKLE_MAPS: usize = 3;

/// `skin:` -- what a `Skin` material is, beyond its maps.
///
/// The defaults are a bare face with no maps at all, and they are the renderer's own: a
/// material that writes none of these is still skin, and one that writes a few changes only
/// those. Every length is in the units the field's comment gives, and nothing here is a
/// texture: the maps are named on the material itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkinDesc {
    /// The second specular lobe's roughness, as a multiple of `roughness`. Skin's specular is
    /// a thin oil film over a much rougher layer and does not fit one lobe.
    pub lobe_ratio: f32,
    /// How much of the specular is that broad second lobe.
    pub lobe_mix: f32,
    /// How many times the pore normal tiles across the base UVs.
    pub micro_tiling: f32,
    /// How strongly the pore normal counts, 0 to 1.
    pub micro_strength: f32,
    /// How far away, in metres, the pores have faded out entirely. A normal map below a pixel
    /// is noise that crawls, so it is faded rather than filtered.
    pub micro_fade: f32,
    /// How strongly the cavity factor (the occlusion map's green) darkens the specular in the
    /// creases.
    pub cavity_strength: f32,
    /// How strongly occlusion darkens the reflection of the environment, 0 to 1.
    pub specular_occlusion: f32,
    /// Peach fuzz: the weight of the sheen lobe over the skin, and how tightly it hugs the
    /// silhouette.
    pub fuzz: f32,
    pub fuzz_bias: f32,
    /// What each channel of the region mask does to the roughness, as a multiplier: red,
    /// green, blue, alpha.
    pub region_roughness: [f32; 4],
    /// How strongly the wrinkle normals count once their weights have driven them.
    pub wrinkle_strength: f32,
    /// Which morph target drives each row of the wrinkle map. A brow furrows because a brow
    /// shape fired, not because a slider somewhere says "furrow".
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub wrinkles: Vec<WrinkleDesc>,
    /// A `*.diffusion.ron` profile for the scattering, overriding the material's own
    /// `diffusion`. Without either, skin scatters through the renderer's built-in skin
    /// profile rather than through nothing at all, which is the whole point of the template.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl Default for SkinDesc {
    /// The renderer's `SkinParams::default`, field for field.
    fn default() -> Self {
        Self {
            lobe_ratio: 2.5,
            lobe_mix: 0.15,
            micro_tiling: 24.0,
            micro_strength: 0.0,
            micro_fade: 2.0,
            cavity_strength: 1.0,
            specular_occlusion: 1.0,
            fuzz: 0.0,
            fuzz_bias: 3.0,
            region_roughness: [1.0; 4],
            wrinkle_strength: 1.0,
            wrinkles: Vec::new(),
            profile: None,
        }
    }
}

/// One row of the wrinkle map and the shape that drives it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WrinkleDesc {
    /// Which of the [`WRINKLE_MAPS`] rows this drives.
    pub map: usize,
    /// The morph target's name, as the model spells it.
    pub morph: String,
    /// What the weight is multiplied by on its way to the map. A brow that creases before the
    /// shape is halfway takes a gain above one.
    #[serde(default = "one")]
    pub gain: f32,
}

/// `eye:` -- the eye, and the tearline and occlusion shells around it.
///
/// The lengths are in the mesh's UV units rather than in metres, because what the shader
/// offsets is a UV and an eyeball is close enough to a sphere that the two are proportional
/// over the iris.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EyeDesc {
    /// How far behind the cornea the iris plane sits, in UV units.
    pub iris_depth: f32,
    /// The cornea's index of refraction. 1.376 is the measured human value.
    pub cornea_ior: f32,
    /// Where the iris sits in the mesh's UVs, and how big it is.
    pub iris_centre: [f32; 2],
    pub iris_radius: f32,
    /// How wide the dark ring at the iris's edge is, in UV units.
    pub limbus_width: f32,
    /// The pupil radius the iris texture was painted with, as a fraction of `iris_radius`.
    pub texture_pupil: f32,
    /// The narrowest and widest the pupil goes, as fractions of `iris_radius`.
    pub pupil_min: f32,
    pub pupil_max: f32,
    /// A fixed pupil for a shot that wants one; without it the light decides.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pupil_override: Option<f32>,
    /// How brightly the light focused through the cornea falls on the far side of the iris.
    pub caustic: f32,
    /// How strongly the vein map darkens and reddens the sclera.
    pub veins: f32,
    /// `EyeOcclusion` only: how much of what is behind the shell survives at its darkest.
    pub occlusion_strength: f32,
}

impl Default for EyeDesc {
    /// The renderer's `EyeParams::default`, field for field.
    fn default() -> Self {
        Self {
            iris_depth: 0.09,
            cornea_ior: 1.376,
            iris_centre: [0.5, 0.5],
            iris_radius: 0.3,
            limbus_width: 0.04,
            texture_pupil: 0.35,
            pupil_min: 0.17,
            pupil_max: 0.66,
            pupil_override: None,
            caustic: 0.6,
            veins: 0.0,
            occlusion_strength: 0.6,
        }
    }
}

/// `teeth:` -- teeth.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TeethDesc {
    /// How much darker the back of the mouth is than the front, 0 to 1. Without it a molar
    /// behind a closed lip glows, which is the one thing that gives a digital head away in a
    /// wide shot.
    pub back_darkening: f32,
    /// Where along the second UV coordinate the darkening begins and where it is complete.
    pub gradient: [f32; 2],
}

impl Default for TeethDesc {
    /// The renderer's `TeethParams::default`, field for field.
    fn default() -> Self {
        Self {
            back_darkening: 0.75,
            gradient: [0.35, 0.95],
        }
    }
}

fn one() -> f32 {
    1.0
}

/// `*.diffusion.ron`: how light scatters inside a material.
///
/// The same shape HDRP's Diffusion Profiles have, because it is the shape an artist can
/// reason about: how far the light gets, what colour comes back, and how much goes all the
/// way through a thin part.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiffusionProfileDesc {
    /// How far light wanders inside the surface before it comes back out, in millimeters,
    /// per channel. Skin is about (4.8, 1.7, 1.1): red gets much further than blue, which is
    /// why a lit ear is red at its edge.
    pub scattering_distance: [f32; 3],
    /// The colour that survives the trip.
    pub scattering_color: [f32; 3],
    /// What tints light that goes all the way through a thin part.
    pub transmission_tint: [f32; 3],
    /// Multiplies the thickness the material's map gives.
    pub thickness_scale: f32,
}

impl Default for DiffusionProfileDesc {
    /// Skin, which is what a profile that says nothing is.
    fn default() -> Self {
        Self {
            scattering_distance: [4.8, 1.7, 1.1],
            scattering_color: [0.94, 0.62, 0.48],
            transmission_tint: [0.9, 0.3, 0.2],
            thickness_scale: 1.0,
        }
    }
}

/// The suffix of a diffusion profile file.
pub const DIFFUSION_SUFFIX: &str = ".diffusion.ron";

impl DiffusionProfileDesc {
    pub fn load(path: &Path) -> Result<Self, SceneError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| SceneError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        let profile: Self = ron::from_str(text).map_err(|e| SceneError::Parse {
            path: path.into(),
            message: e.to_string(),
        })?;
        if profile.scattering_distance.iter().any(|d| *d < 0.0) {
            return Err(SceneError::Parse {
                path: path.into(),
                message: "a scattering distance is millimeters and cannot be negative".into(),
            });
        }
        Ok(profile)
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("diffusion profiles always serialize")
    }
}

/// The glTF material extensions, as a material file writes them.
///
/// Every field defaults to the value that means "this layer is not there", which is what
/// makes a material without the section identical to one from before there was one.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaterialLayersDesc {
    /// A thin lacquer over the surface, with its own roughness and its own highlight.
    pub clearcoat: f32,
    pub clearcoat_roughness: f32,
    /// The retroreflective glow cloth has at grazing angles. Black is no sheen.
    pub sheen_color: [f32; 3],
    pub sheen_roughness: f32,
    /// How much specular reflection a dielectric has, and what colour.
    pub specular: f32,
    pub specular_color: [f32; 3],
    /// The index of refraction, which decides a dielectric's reflectance. 1.5 is plastic and
    /// glass, and is the 0.04 a metallic-roughness shader hard-codes.
    pub ior: f32,
    /// A multiplier on `emissive`, so a material can emit more than one unit.
    pub emissive_strength: f32,
    /// How stretched the highlight is along the tangent, and which way the tangent is turned.
    pub anisotropy: f32,
    pub anisotropy_rotation: f32,
    /// How much light passes through rather than reflecting. Zero is opaque.
    pub transmission: f32,
    /// How thick the volume behind the surface is, in meters. Zero is a thin surface with no
    /// volume at all -- a window pane rather than a bottle.
    pub thickness: f32,
    /// How far light travels in the volume before it is attenuated to 1/e, and what colour
    /// remains. `None` is no attenuation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attenuation_distance: Option<f32>,
    pub attenuation_color: [f32; 3],
    /// A thin film over the surface, its index of refraction, and how thick it is in
    /// nanometers where its map is black and where it is white.
    pub iridescence: f32,
    pub iridescence_ior: f32,
    pub iridescence_thickness_min: f32,
    pub iridescence_thickness_max: f32,
}

impl Default for MaterialLayersDesc {
    fn default() -> Self {
        Self {
            clearcoat: 0.0,
            clearcoat_roughness: 0.0,
            sheen_color: [0.0; 3],
            sheen_roughness: 0.0,
            specular: 1.0,
            specular_color: [1.0; 3],
            ior: 1.5,
            emissive_strength: 1.0,
            anisotropy: 0.0,
            anisotropy_rotation: 0.0,
            transmission: 0.0,
            thickness: 0.0,
            attenuation_distance: None,
            attenuation_color: [1.0; 3],
            iridescence: 0.0,
            iridescence_ior: 1.3,
            iridescence_thickness_min: 100.0,
            iridescence_thickness_max: 400.0,
        }
    }
}

fn is_one_f32(value: &f32) -> bool {
    *value == 1.0
}

fn is_zero_f32(value: &f32) -> bool {
    *value == 0.0
}

/// The renderer's own default depth, so a material that never mentions parallax does not
/// write a number for it.
fn is_height_scale(value: &f32) -> bool {
    *value == 0.05
}

fn is_detail_scale(value: &f32) -> bool {
    *value == 8.0
}

fn is_half(value: &f32) -> bool {
    *value == 0.5
}

/// The default of a flag that is on unless a material turns it off.
fn yes() -> bool {
    true
}

fn is_yes(value: &bool) -> bool {
    *value
}

impl MaterialDesc {
    /// Loads a material file. Material files can't name another material file.
    pub fn load(path: &Path) -> Result<Self, SceneError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| SceneError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        let material: Self = ron::from_str(text).map_err(|e| SceneError::Parse {
            path: path.into(),
            message: e.to_string(),
        })?;
        if material.asset.is_some() {
            return Err(SceneError::Parse {
                path: path.into(),
                message: "a material file can't use another material file (`asset`)".into(),
            });
        }
        material.validate().map_err(|message| SceneError::Parse {
            path: path.into(),
            message,
        })?;
        Ok(material)
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("materials always serialize")
    }

    /// What can be checked without opening the files the material names.
    ///
    /// The face templates are worth checking hard, because every mistake they invite is silent
    /// at run time: a `skin` block on a `Lit` material would simply never be read, and a
    /// wrinkle drive naming a fourth map would drive nothing. Both are typing errors, and a
    /// typing error that shows as "the face looks slightly wrong" costs an afternoon.
    pub fn validate(&self) -> Result<(), String> {
        let template = self.template;
        let only_on = |section: &str, wanted: &str| {
            format!("`{section}` is for a `{wanted}` material, and this one is `{template:?}`")
        };
        if self.skin.is_some() && template != MaterialTemplate::Skin {
            return Err(only_on("skin", "Skin"));
        }
        if self.eye.is_some() && !template.is_eye() {
            return Err(only_on("eye", "Eye"));
        }
        if self.teeth.is_some() && template != MaterialTemplate::Teeth {
            return Err(only_on("teeth", "Teeth"));
        }
        // The three repurposed slots. Teeth, the tearline and the occlusion shell shade from
        // the first four maps alone, and a standard material has these slots under their own
        // names (`emissive_map`, and the layers' own), so naming one here means the template
        // is not the one that was meant.
        let face_map = |file: &Option<String>, field: &str, kinds: &str, wanted: bool| match file
            .is_some()
            && !wanted
        {
            true => Err(format!(
                "`{field}` is read by a {kinds} material, and this one is `{template:?}`"
            )),
            false => Ok(()),
        };
        face_map(
            &self.region_map,
            "region_map",
            "`Skin` or `Eye`",
            matches!(template, MaterialTemplate::Skin | MaterialTemplate::Eye),
        )?;
        face_map(
            &self.micro_map,
            "micro_map",
            "`Skin` or `Eye`",
            matches!(template, MaterialTemplate::Skin | MaterialTemplate::Eye),
        )?;
        face_map(
            &self.wrinkle_map,
            "wrinkle_map",
            "`Skin`",
            template == MaterialTemplate::Skin,
        )?;
        if let Some(skin) = &self.skin {
            for drive in &skin.wrinkles {
                if drive.map >= WRINKLE_MAPS {
                    return Err(format!(
                        "a wrinkle drive names map {}; a skin material has {WRINKLE_MAPS} of \
                         them, numbered 0 to {}",
                        drive.map,
                        WRINKLE_MAPS - 1
                    ));
                }
                if drive.morph.trim().is_empty() {
                    return Err(format!(
                        "the wrinkle drive on map {} names no morph target",
                        drive.map
                    ));
                }
                if !drive.gain.is_finite() {
                    return Err(format!(
                        "the wrinkle drive for `{}` has a gain of {}",
                        drive.morph, drive.gain
                    ));
                }
            }
            if !skin.wrinkles.is_empty() && self.wrinkle_map.is_none() {
                return Err(
                    "a skin material drives wrinkles but names no `wrinkle_map` to drive".into(),
                );
            }
        }
        Ok(())
    }

    /// The texture files the material names, in this order: base colour, normal,
    /// metallic-roughness, occlusion, emissive, height, detail normal, and then the three a
    /// face takes over -- the region mask or iris, the pores or veins, and the wrinkles.
    pub fn texture_files(&self) -> [Option<&str>; 10] {
        [
            self.texture.as_deref(),
            self.normal_map.as_deref(),
            self.metallic_roughness_map.as_deref(),
            self.occlusion_map.as_deref(),
            self.emissive_map.as_deref(),
            self.height_map.as_deref(),
            self.detail_normal_map.as_deref(),
            self.region_map.as_deref(),
            self.micro_map.as_deref(),
            self.wrinkle_map.as_deref(),
        ]
    }

    /// The `*.diffusion.ron` profiles the material names: its own, and skin's override.
    pub fn diffusion_files(&self) -> [Option<&str>; 2] {
        [
            self.diffusion.as_deref(),
            self.skin.as_ref().and_then(|s| s.profile.as_deref()),
        ]
    }
}

impl Default for MaterialDesc {
    fn default() -> Self {
        Self {
            asset: None,
            template: MaterialTemplate::Lit,
            base_color: [1.0; 4],
            texture: None,
            metallic: 0.0,
            roughness: 0.6,
            emissive: [0.0; 3],
            normal_map: None,
            metallic_roughness_map: None,
            occlusion_map: None,
            emissive_map: None,
            normal_scale: 1.0,
            height_map: None,
            height_scale: 0.05,
            detail_normal_map: None,
            detail_scale: 8.0,
            detail_strength: 0.0,
            occlusion_strength: 1.0,
            alpha_cutoff: 0.5,
            double_sided: false,
            weather: true,
            porosity: 0.5,
            sway: false,
            cast_shadows: None,
            view_model: false,
            toon: None,
            base_color_parameter: None,
            roughness_parameter: None,
            emissive_parameter: None,
            layers: MaterialLayersDesc::default(),
            diffusion: None,
            skin: None,
            eye: None,
            teeth: None,
            region_map: None,
            micro_map: None,
            wrinkle_map: None,
            parent: None,
            parameters: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct CameraDesc {
    /// The vertical field of view. A `physical` section overrides it, because a lens and a
    /// sensor already say what the field of view is.
    #[reflect(label = "Field of view", range(10.0, 120.0))]
    pub fov_degrees: f32,
    #[reflect(step = 0.01)]
    pub near: f32,
    #[reflect(step = 1.0)]
    pub far: f32,
    #[reflect(color, label = "Clear color")]
    pub clear_color: [f32; 4],
    /// A camera set the way a camera is set: aperture, shutter, ISO, focal length and sensor
    /// height, plus where it is focused and how many stops to add. A scene without one has a
    /// field of view and nothing else, exactly as before.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(skip)]
    pub physical: Option<PhysicalCameraDesc>,
    /// The pipeline this camera draws with while it is active (ADR 0069), over the project's
    /// `[render] pipeline` and under the `render_pipeline` graphics setting. Written only when
    /// set.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(skip)]
    pub pipeline: Option<CameraPipeline>,
}

/// The pipeline a camera names (`CameraDesc::pipeline`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CameraPipeline {
    Forward,
    Deferred,
}

impl Default for CameraDesc {
    fn default() -> Self {
        Self {
            fov_degrees: 60.0,
            near: 0.1,
            far: 500.0,
            clear_color: [0.02, 0.025, 0.04, 1.0],
            physical: None,
            pipeline: None,
        }
    }
}

/// A camera's photographic settings.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct PhysicalCameraDesc {
    /// The f-stop.
    #[reflect(step = 0.1, range(0.7, 32.0))]
    pub aperture: f32,
    /// Shutter time in seconds.
    #[reflect(step = 0.0005)]
    pub shutter: f32,
    /// Sensor sensitivity.
    #[reflect(step = 50.0, range(25.0, 25600.0))]
    pub iso: f32,
    /// Lens focal length in millimeters; with `sensor_height`, the field of view.
    #[reflect(label = "Focal length", step = 1.0, range(4.0, 800.0))]
    pub focal_length: f32,
    /// Sensor height in millimeters (24 is full frame).
    #[reflect(label = "Sensor height", step = 0.5, range(1.0, 70.0))]
    pub sensor_height: f32,
    /// Where the lens is focused, in meters.
    #[reflect(label = "Focus distance", step = 0.1)]
    pub focus_distance: f32,
    /// Stops added to whatever the exposure worked out to.
    #[reflect(label = "Exposure compensation", step = 0.1, range(-8.0, 8.0))]
    pub exposure_compensation: f32,
}

impl Default for PhysicalCameraDesc {
    fn default() -> Self {
        Self {
            aperture: 5.6,
            shutter: 1.0 / 125.0,
            iso: 100.0,
            focal_length: 35.0,
            sensor_height: 24.0,
            focus_distance: 10.0,
            exposure_compensation: 0.0,
        }
    }
}

/// A decal: a box that paints whatever surface is inside it.
///
/// The box is the entity's own unit cube scaled by its transform, and the decal projects down
/// the entity's forward (-Z) -- so a decal on a floor is an entity looking down at it. What is
/// painted follows the surface, so a number stencilled across a curved panel bends with it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct DecalDesc {
    /// The image it paints, relative to the asset root. Without one it paints `base_color`
    /// over the whole box, which is what a plain wet patch or scorch mark wants.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(asset)]
    pub image: Option<String>,
    /// A tangent-space normal map beside it, for a decal with relief: a dent, a tyre tread.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(asset, label = "Normal map")]
    pub normal: Option<String>,
    /// Multiplies the image. The fourth component is how opaque the decal is over and above
    /// whatever the image's own alpha says.
    #[reflect(color, label = "Base color")]
    pub base_color: [f32; 4],
    #[reflect(range(0.0, 1.0))]
    pub roughness: f32,
    #[reflect(range(0.0, 1.0))]
    pub metallic: f32,
    /// How strongly the normal map counts, from 0 (flat) to 1.
    #[reflect(range(0.0, 1.0), label = "Normal strength")]
    pub normal_strength: f32,
    /// How much of the surface's own base colour it replaces, and how much of its roughness
    /// and metallic. A puddle changes the roughness and leaves the colour where it was.
    #[reflect(range(0.0, 1.0), label = "Color blend")]
    pub color_blend: f32,
    #[reflect(range(0.0, 1.0), label = "Surface blend")]
    pub surface_blend: f32,
    /// How far from facing the projector a surface may be and still take the decal, in
    /// degrees. Sixty keeps a mark on a floor off the skirting beside it.
    #[reflect(range(0.0, 90.0), label = "Angle fade")]
    pub angle_fade: f32,
    /// How far in from the box's faces the decal fades up, as a fraction of the box. Without
    /// it the decal has a visible edge where the box ends.
    #[reflect(range(0.0, 0.5), label = "Edge fade")]
    pub edge_fade: f32,
}

impl Default for DecalDesc {
    fn default() -> Self {
        Self {
            image: None,
            normal: None,
            base_color: [1.0; 4],
            roughness: 0.5,
            metallic: 0.0,
            normal_strength: 1.0,
            color_blend: 1.0,
            surface_blend: 1.0,
            angle_fade: 60.0,
            edge_fade: 0.1,
        }
    }
}

/// Fog: the air close enough to the camera to see the light scattering in it.
///
/// The atmosphere is the same idea over kilometres; this is the mist in a valley, the smoke in
/// a room and the haze a searchlight cuts through. Density zero is no fog, which is the
/// default and renders exactly the frame a scene without fog always did.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct FogDesc {
    /// How much fog there is per world unit, at `height`. A hundredth is a light haze over a
    /// hundred metres; a tenth is a room you cannot see across.
    #[reflect(range(0.0, 0.5), step = 0.001)]
    pub density: f32,
    /// The height the density is quoted at. Below it the fog does not thicken further, so a
    /// valley floor is as thick as the fog gets.
    #[reflect(range(-100.0, 500.0))]
    pub height: f32,
    /// How fast it thins going up, per world unit.
    #[reflect(range(0.0, 1.0), step = 0.001)]
    pub falloff: f32,
    /// What colour it scatters: white for water vapour, brown for dust, whatever for smoke.
    #[reflect(color)]
    pub albedo: [f32; 3],
    /// How forward it scatters, from 0 to just under 1. Real fog scatters mildly forward,
    /// which is why headlights glare and why the fog around a lamp is brightest behind it.
    #[reflect(range(-0.9, 0.9))]
    pub anisotropy: f32,
}

impl Default for FogDesc {
    fn default() -> Self {
        Self {
            density: 0.0,
            height: 0.0,
            falloff: 0.1,
            albedo: [1.0; 3],
            anisotropy: 0.3,
        }
    }
}

/// Toon (cel) shading ([`EnvironmentDesc::toon`]).
///
/// Every light's direct term -- how squarely it meets the surface, times its shadow -- is cut
/// into `bands` steps with edges `softness` wide, and the unlit side is taken towards
/// `shadow_tint * shadow_floor` of the light rather than to black. The sky and the bounce
/// light stay as they are, a rim of `rim_color` lights the silhouette on the lit side, and
/// the specular is one hard highlight rather than a lobe.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct ToonDesc {
    /// How many steps the light is cut into, from the shadow side to full light. Two is the
    /// classic lit-and-unlit; three adds a half tone.
    #[reflect(range(2, 6))]
    pub bands: u32,
    /// How soft the edge between two bands is, as a fraction of the light: 0 is a hard line,
    /// a twentieth is a painted edge. A shadow's edge follows it: 0 is a hard shadow too.
    #[reflect(range(0.0, 0.3), step = 0.005)]
    pub softness: f32,
    /// The colour a light leaves on the side of a surface turned away from it or in its
    /// shadow, as a multiplier of the light. Cool, for the painted look.
    #[reflect(color)]
    pub shadow_tint: [f32; 3],
    /// How much of the light the darkest band keeps, before the sky's own light is added.
    #[reflect(range(0.0, 1.0))]
    pub shadow_floor: f32,
    /// How bright the rim at the silhouette is, as a fraction of the main light. Zero is none.
    #[reflect(range(0.0, 2.0))]
    pub rim: f32,
    #[reflect(color, label = "Rim colour")]
    pub rim_color: [f32; 3],
    /// How bright the one hard highlight is. It scales with how smooth a surface is, so a
    /// rough one has next to none.
    #[reflect(range(0.0, 2.0))]
    pub specular: f32,
    /// How large the highlight is.
    #[reflect(range(0.0, 1.0), step = 0.005)]
    pub specular_size: f32,
}

impl Default for ToonDesc {
    fn default() -> Self {
        Self {
            bands: 3,
            softness: 0.05,
            shadow_tint: [0.55, 0.6, 0.8],
            shadow_floor: 0.3,
            rim: 0.25,
            rim_color: [1.0, 0.85, 0.7],
            specular: 0.5,
            specular_size: 0.12,
        }
    }
}

/// Ink outlines ([`EnvironmentDesc::outline`]): lines where the depth jumps (silhouettes) or the
/// surface folds (creases), drawn over the lit frame before anti-aliasing.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct OutlineDesc {
    /// How thick the line is, in pixels of a 1080-line frame; other heights scale it.
    #[reflect(range(0.5, 6.0), step = 0.1)]
    pub thickness: f32,
    /// The ink's colour as the screen shows it: sRGB, like a colour picker gives. The exposure
    /// and the tonemapper are undone for it, so it is this colour however bright the scene is.
    #[reflect(color, label = "Colour")]
    pub color: [f32; 3],
    /// How big a jump in depth, relative to the depth, counts as a silhouette. Measured on
    /// the depth's second difference, so a flat floor seen at a grazing angle is not one.
    #[reflect(range(0.01, 1.0), step = 0.005)]
    pub depth_threshold: f32,
    /// How far the surface has to turn, as one minus the cosine of the angle, to count as a
    /// crease. 0.3 is about 45 degrees.
    #[reflect(range(0.01, 1.0), step = 0.005)]
    pub normal_threshold: f32,
    /// Where lines start to fade, in metres from the camera.
    #[reflect(range(0.0, 500.0))]
    pub fade_start: f32,
    /// Where they are gone.
    #[reflect(range(0.0, 1000.0))]
    pub fade_end: f32,
}

impl Default for OutlineDesc {
    fn default() -> Self {
        Self {
            thickness: 1.6,
            color: [0.09, 0.07, 0.08],
            depth_threshold: 0.1,
            normal_threshold: 0.3,
            fade_start: 35.0,
            fade_end: 60.0,
        }
    }
}

/// A box or a sphere of thicker (or differently coloured) air, placed on an entity.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FogVolumeDesc {
    /// Where it applies. A global one is the scene's own fog said twice and is ignored.
    pub shape: crate::volume::VolumeShapeDesc,
    /// How far in from its edge the fog fades up to full, in world units. Without this a
    /// volume has a visible face.
    pub blend: f32,
    /// The fog inside it, added to whatever the scene already has there.
    pub fog: FogDesc,
}

impl Default for FogVolumeDesc {
    fn default() -> Self {
        Self {
            shape: crate::volume::VolumeShapeDesc::default(),
            blend: 1.0,
            fog: FogDesc {
                density: 0.05,
                ..Default::default()
            },
        }
    }
}

/// A cloud of smoke that grows where the entity stands, billows, drifts with the wind and
/// thins away: a smoke grenade's screen. The renderer ray-marches it as a volume of
/// noise-eroded billows lit by the sun and the sky (the Full tier); it hides what is behind
/// it from a thermal imager too when `blocks_thermal` says so.
///
/// Its clock starts when the entity is spawned. Sizes are the grown cloud's, in metres; the
/// entity's position is the middle of its base.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SmokeVolumeDesc {
    /// The grown cloud's radius across the ground, to the tip of its biggest lobe: most of it
    /// is three quarters as wide.
    pub radius: f32,
    /// How tall it may stand, likewise: most of it is five sixths as tall.
    pub height: f32,
    /// How much of the light a metre of its core takes. A few is a core no one sees through;
    /// the billows at its edge are thinner by however much the noise eats them.
    pub density: f32,
    /// How wide one billow is, in metres: the size of the cauliflower its surface is made of.
    pub billow: f32,
    /// How wide the wisps on a billow's edge are, in metres.
    pub detail: f32,
    /// How deep the billows cut into the cloud, 0 to 1: 0 a smooth dome, 1 a heap of separate
    /// puffs.
    pub erosion: f32,
    /// The colour it scatters: white-grey for a screening smoke.
    pub albedo: [f32; 3],
    /// How fast it climbs, in metres a second.
    pub rise: f32,
    /// Seconds from the burst to the grown cloud.
    pub growth: f32,
    /// Seconds from the burst until it is gone.
    pub lifetime: f32,
    /// The last seconds of its life, over which it thins away.
    pub fade: f32,
    /// How much wider it spreads over its life, as a share of its radius.
    pub spread: f32,
    /// How much of the wind's speed carries it, 0 to 1.
    pub wind: f32,
    /// Whether a thermal imager sees a cool, flat mass rather than what is behind it.
    pub blocks_thermal: bool,
    /// How much warmer than the air it is, in kelvin, to a thermal imager.
    pub kelvin: f32,
    /// Whether the entity (and what is under it) is despawned when the cloud is gone.
    pub despawn_when_done: bool,
}

impl Default for SmokeVolumeDesc {
    fn default() -> Self {
        Self {
            radius: 6.5,
            height: 10.5,
            density: 7.5,
            billow: 2.5,
            detail: 0.7,
            erosion: 0.6,
            albedo: [0.9, 0.9, 0.88],
            rise: 0.12,
            growth: 1.8,
            lifetime: 24.0,
            fade: 9.0,
            spread: 0.3,
            wind: 0.7,
            blocks_thermal: true,
            kelvin: 2.0,
            despawn_when_done: true,
        }
    }
}

/// The air a scene is under: a sky computed from what light does in it, rather than an image
/// of one.
///
/// The defaults are Earth's, at the numbers Hillaire's paper uses, so a scene that writes
/// `sky_atmosphere: ()` gets a clear day at sea level. The coefficients are per kilometre and
/// the distances are kilometres, which is how the literature writes them.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct AtmosphereDesc {
    /// How strongly air scatters red, green and blue. This is why the sky is blue: the short
    /// wavelengths are turned aside far more than the long ones.
    pub rayleigh: [f32; 3],
    /// The height the air thins by a factor of e over, in kilometres.
    pub rayleigh_height: f32,
    /// How strongly aerosols scatter, and how much they absorb on top of that. Haze, dust and
    /// smoke: raise it for a humid afternoon or a city, lower it for high desert air.
    pub mie: f32,
    pub mie_absorption: f32,
    /// The height they thin over. They sit far lower than the air itself.
    pub mie_height: f32,
    /// How forward-scattering they are, from 0 to just under 1. This is the white glare
    /// around the sun, and how tight it is.
    pub mie_anisotropy: f32,
    /// How strongly ozone absorbs. It takes out the middle of the spectrum, which is what
    /// keeps a twilight sky blue instead of letting it go grey.
    pub ozone: [f32; 3],
    /// Where the ozone layer sits and how far it reaches either side, in kilometres.
    pub ozone_centre: f32,
    pub ozone_width: f32,
    /// What the ground reflects back into the sky. A snowfield lifts the whole sky; the open
    /// sea barely touches it.
    pub ground_albedo: [f32; 3],
    /// The planet, in kilometres. Earth is 6360 with 100 kilometres of air over it.
    pub planet_radius: f32,
    pub atmosphere_height: f32,
    /// How high the camera is above the ground, in kilometres. A scene in metres near the
    /// origin leaves this at zero and is at sea level.
    pub altitude: f32,
    /// How wide the sun looks, in degrees. The real one is about half a degree.
    pub sun_angular_diameter: f32,
    /// How much darker the sun's rim is than its centre, from 0 to 1: a star is a ball of gas
    /// and its edge is seen through more of itself.
    pub limb_darkening: f32,
    /// How wide the moon looks, in degrees. The second directional light is the moon, and it
    /// gets a flat disc of this size; zero draws none.
    pub moon_angular_diameter: f32,
    /// How bright the Milky Way is drawn at night, 0 for none (Phase 50e). A band along the
    /// galactic plane, turned with the stars by the latitude and the weather's clock.
    #[reflect(range(0.0, 4.0))]
    #[serde(skip_serializing_if = "is_zero_f32")]
    pub milky_way: f32,
    /// Draw the moon as a sphere lit for the weather's date, with its phase and a textured
    /// face, rather than a flat disc (Phase 50e).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub moon_phase: bool,
    /// How bright the moon's dark side is with the Earth's light on it, as a fraction of the
    /// lit side's light, strongest at new moon. About 0.02 on Earth.
    #[reflect(range(0.0, 0.2))]
    #[serde(skip_serializing_if = "is_zero_f32")]
    pub earthshine: f32,
    /// How bright the sky, its haze and its clouds are for their sun. 1 is the sky as it has
    /// always been drawn; 3.14 is as bright against the surfaces under it as a real sky is, and
    /// fills their shadows with its own blue.
    #[reflect(range(0.0, 8.0))]
    #[serde(skip_serializing_if = "is_one_f32")]
    pub brightness: f32,
}

impl Default for AtmosphereDesc {
    fn default() -> Self {
        Self {
            rayleigh: [5.802e-3, 13.558e-3, 33.1e-3],
            rayleigh_height: 8.0,
            mie: 3.996e-3,
            mie_absorption: 4.4e-3,
            mie_height: 1.2,
            mie_anisotropy: 0.8,
            ozone: [0.650e-3, 1.881e-3, 0.085e-3],
            ozone_centre: 25.0,
            ozone_width: 15.0,
            ground_albedo: [0.3; 3],
            planet_radius: 6360.0,
            atmosphere_height: 100.0,
            altitude: 0.0,
            sun_angular_diameter: 0.545,
            limb_darkening: 0.6,
            moon_angular_diameter: 0.52,
            milky_way: 0.0,
            moon_phase: false,
            earthshine: 0.0,
            brightness: 1.0,
        }
    }
}

/// How far the main light's shadows reach, how finely they are sampled and how soft they are.
///
/// `soft` and `contact` are the Full tier's: Downlevel keeps its 3x3 PCF and has no depth copy
/// to march. Both default to off, so a scene written before they existed renders as it did.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct ShadowsDesc {
    /// How far from the camera the main light casts, in metres.
    #[reflect(range(10.0, 2000.0))]
    pub distance: f32,
    /// Cascades across that distance. 0 is the tier's own count, and more than it has is
    /// clamped to that.
    #[reflect(range(0, 4))]
    pub cascades: u32,
    /// Width and height of each cascade's map, rounded to a multiple of 256 and clamped to
    /// 4096.
    #[reflect(range(256, 4096), step = 256)]
    pub resolution: u32,
    /// Percentage-closer soft shadows: a penumbra that widens with the gap between a surface
    /// and what shadows it, from the sun's `angular_diameter` and a local light's `radius`.
    pub soft: bool,
    /// Screen-space contact shadows for the main light: the dark line where an object meets
    /// the floor, which a cascade covering eighty metres cannot resolve.
    pub contact: bool,
}

impl Default for ShadowsDesc {
    fn default() -> Self {
        Self {
            distance: 80.0,
            cascades: 0,
            resolution: 2048,
            soft: false,
            contact: false,
        }
    }
}

/// Depth of field, from the active camera's lens.
///
/// What is in focus comes from the camera's `physical` section -- its aperture, focal length
/// and focus distance -- so this says only how far the blur is allowed to go and how finely it
/// is gathered.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct DepthOfFieldDesc {
    /// The largest circle of confusion, in pixels at the frame's height.
    #[reflect(range(2.0, 64.0))]
    pub max_radius: f32,
    /// Taps in the gather.
    #[reflect(range(4, 64))]
    pub samples: u32,
}

impl Default for DepthOfFieldDesc {
    fn default() -> Self {
        Self {
            max_radius: 24.0,
            samples: 32,
        }
    }
}

/// Motion blur from the frame's motion vectors.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct MotionBlurDesc {
    /// How much of the frame the shutter is open for, 0 to 1. One is a full shutter: a thing
    /// moving a hundred pixels a frame smears a hundred pixels.
    #[reflect(range(0.0, 1.0))]
    pub shutter: f32,
    /// Samples along the smear.
    #[reflect(range(4, 64))]
    pub samples: u32,
    /// The longest smear, in pixels.
    #[reflect(range(8.0, 256.0))]
    pub max_pixels: f32,
}

impl Default for MotionBlurDesc {
    fn default() -> Self {
        Self {
            shutter: 0.5,
            samples: 16,
            max_pixels: 96.0,
        }
    }
}

/// The curve that turns exposed scene light into display values.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum TonemapperDesc {
    /// The ACES filmic fit Ackee has always used.
    #[default]
    Aces,
    /// AgX: desaturates towards white instead of hue-shifting, so a bright blue stays blue.
    AgX,
    /// The Khronos PBR neutral curve: in-gamut colours stay put.
    Neutral,
    /// No curve, just a clamp. The same thing as `tonemapping: false`.
    Clamp,
}

/// Tonemapping, colour grading and the film effects, applied after the exposure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct GradingDesc {
    pub tonemapper: TonemapperDesc,
    /// White balance in Kelvin; 6500 changes nothing. The number is the colour of the light
    /// being corrected for, so above 6500 cools the image.
    #[reflect(range(1667.0, 25000.0))]
    pub temperature: f32,
    /// Green and magenta, the axis a temperature alone cannot reach.
    #[reflect(range(-1.0, 1.0))]
    pub tint: f32,
    /// Added to the shadows.
    #[reflect(color)]
    pub lift: [f32; 3],
    /// A power on the midtones.
    #[reflect(color)]
    pub gamma: [f32; 3],
    /// A multiplier on the highlights.
    #[reflect(color)]
    pub gain: [f32; 3],
    #[reflect(range(0.0, 2.0))]
    pub saturation: f32,
    #[reflect(range(0.0, 2.0))]
    pub contrast: f32,
    /// Tints on the three luminance ranges, as a colourist wheel does it.
    #[reflect(color)]
    pub shadows: [f32; 3],
    #[reflect(color)]
    pub midtones: [f32; 3],
    #[reflect(color)]
    pub highlights: [f32; 3],
    /// How far the corners are darkened, 0 to 1.
    #[reflect(range(0.0, 1.0))]
    pub vignette: f32,
    /// How far apart the channels are pulled at the edge of the frame, in pixels at 1080p.
    #[reflect(range(0.0, 8.0))]
    pub chromatic_aberration: f32,
    /// How much film grain, 0 to 1.
    #[reflect(range(0.0, 1.0))]
    pub grain: f32,
    /// A `.cube` lookup table, relative to the asset directory, applied last.
    #[reflect(asset, label = "Lookup table")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lut: Option<String>,
    /// Triangular dither before quantizing, which turns a banded gradient into a smooth one.
    /// Off by default: it is a step of noise spread where the banding was, and a scene that
    /// is compared byte for byte should not get it without asking.
    pub dither: bool,
}

impl Default for GradingDesc {
    fn default() -> Self {
        Self {
            tonemapper: TonemapperDesc::Aces,
            temperature: 6500.0,
            tint: 0.0,
            lift: [0.0; 3],
            gamma: [1.0; 3],
            gain: [1.0; 3],
            saturation: 1.0,
            contrast: 1.0,
            shadows: [1.0; 3],
            midtones: [1.0; 3],
            highlights: [1.0; 3],
            vignette: 0.0,
            chromatic_aberration: 0.0,
            grain: 0.0,
            lut: None,
            dither: false,
        }
    }
}

/// How much light reaches the image, when it is not the `exposure` multiplier.
///
/// A scene without this section uses `exposure` as a plain multiplier, which is what every
/// scene written before the physical camera does, and renders byte for byte as it did.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ExposureModeDesc {
    /// From the camera's aperture, shutter and ISO. Needs a `physical` camera section to mean
    /// anything other than the defaults.
    Physical,
    /// Metered from the frame, moving towards putting it at middle grey.
    Auto(AutoExposureDesc),
}

/// Auto-exposure: the range it may settle in and how fast it gets there.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoExposureDesc {
    /// The darkest scene the meter will open up for, as EV100.
    pub min_ev: f32,
    /// The brightest it will stop down for.
    pub max_ev: f32,
    /// How fast it adapts to a brighter scene, per second.
    pub speed_up: f32,
    /// How fast it adapts to a darker one, per second.
    pub speed_down: f32,
    /// Stops added to what the meter decided.
    pub compensation: f32,
}

impl Default for AutoExposureDesc {
    fn default() -> Self {
        Self {
            min_ev: -4.0,
            max_ev: 17.0,
            speed_up: 3.0,
            speed_down: 1.0,
            compensation: 0.0,
        }
    }
}

/// The sun: a light shining along the entity's forward (-Z) direction.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct LightDesc {
    #[reflect(color)]
    pub color: [f32; 3],
    /// Illuminance in kilolux (1.0 is an overcast day).
    #[reflect(step = 0.02)]
    pub intensity: f32,
    #[reflect(color)]
    pub ambient: [f32; 3],
    pub shadows: bool,
    /// The colour of the light in Kelvin, multiplying `color`. 6500 is white; the sun is
    /// about 5500 near noon and 2000 at the horizon.
    #[reflect(step = 100.0, range(1667.0, 25000.0))]
    pub temperature: f32,
    /// How wide the sun is in the sky, in degrees. The real one is about half a degree, which
    /// is what makes a shadow soften with distance from what casts it.
    #[reflect(label = "Angular diameter", step = 0.05, range(0.0, 20.0))]
    pub angular_diameter: f32,
    /// This light *is* the sun: the weather turns it to where the time of day, the latitude
    /// and the date put the sun, and fades it out below the horizon. Its colour and its
    /// intensity stay the scene's -- the weather says where the sun is, not how bright the
    /// scene wants it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sun: bool,
    /// This light is the moon, turned the same way from the same clock. Serialized only when
    /// set, so a scene with neither flag writes exactly the bytes it always did.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub moon: bool,
}

impl Default for LightDesc {
    fn default() -> Self {
        Self {
            color: [1.0, 0.97, 0.9],
            intensity: 3.0,
            ambient: [0.08, 0.09, 0.12],
            shadows: true,
            temperature: 6500.0,
            angular_diameter: 0.5,
            sun: false,
            moon: false,
        }
    }
}

/// A reflection probe centered on the entity: smooth surfaces inside its box mirror a cube map
/// traced from the entity's position, wherever a screen-space reflection has nothing to show.
/// The Full tier only, and only while the scene's `dynamic_gi` is on -- the cube map is traced
/// from the voxel clipmap that setting builds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct ReflectionProbeDesc {
    /// Size of the box it answers for, in meters.
    #[reflect(step = 0.5)]
    pub size: [f32; 3],
    /// How far inside the box's edge it fades into whatever is behind it, in meters.
    #[reflect(step = 0.1, range(0.0, 50.0))]
    pub blend: f32,
    /// Where the cube captured from it at bake time is kept, relative to the asset directory
    /// (Phase 50f): `ackee bake --reflections` (or the editor's Capture Reflections) draws the
    /// scene from the probe's centre into it, and the Downlevel tier, which cannot trace
    /// probes, lights a camera inside the box from it. The Full tier traces its own.
    #[reflect(asset)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub captured: Option<String>,
}

impl Default for ReflectionProbeDesc {
    fn default() -> Self {
        Self {
            size: [10.0, 6.0, 10.0],
            blend: 1.0,
            captured: None,
        }
    }
}

/// A planar reflection (ADR 0153): the entity's local XZ plane, facing its local +Y, is a
/// mirror. The renderer draws the scene again from the camera's mirror image in it, and any
/// smooth surface lying in the plane shows that: a lake, a polished floor, a mirror on a wall.
/// One mirror a frame, the nearest in view; the Full tier only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct PlanarReflectionDesc {
    /// Half the mirror's width and depth along the entity's local X and Z, in metres before
    /// its scale. It says when the mirror is in view; the reflection is not cut to it.
    #[reflect(step = 0.5)]
    pub half_size: [f32; 2],
    /// The reflection's size as a share of the frame's: 0.5 is a quarter of the pixels.
    #[reflect(step = 0.05, range(0.1, 1.0))]
    pub resolution: f32,
    /// How far from the plane a surface can be and still take the reflection, in metres.
    #[reflect(step = 0.05, range(0.0, 100.0))]
    pub distance: f32,
    /// How much of the reflection replaces what the surface would otherwise reflect.
    #[reflect(step = 0.05, range(0.0, 1.0))]
    pub strength: f32,
    /// The roughness past which a surface stops taking it.
    #[reflect(label = "Max roughness", step = 0.05, range(0.0, 1.0))]
    pub max_roughness: f32,
}

impl Default for PlanarReflectionDesc {
    fn default() -> Self {
        Self {
            half_size: [5.0, 5.0],
            resolution: 0.5,
            distance: 0.25,
            strength: 1.0,
            max_roughness: 0.35,
        }
    }
}

/// A box of light probes centered on the entity, axis-aligned in world space. `ackee bake` (or
/// the editor's Bake Lighting) traces the scene's light at each probe and writes `file`; the
/// renderer lights surfaces inside the box with it.
///
/// With `times`, the bake writes one file per hour of the day instead and the runtime follows
/// the clock between them (see the rendering chapter's "Baked lighting").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct LightProbesDesc {
    /// Size of the box in meters.
    #[reflect(step = 0.5)]
    pub size: [f32; 3],
    /// Distance between probes in meters (at most 64 probes along each axis).
    #[reflect(step = 0.1, range(0.1, 100.0))]
    pub spacing: f32,
    /// Rays traced from each probe.
    #[reflect(range(16.0, 16384.0))]
    pub samples: u32,
    /// How many times light bounces between surfaces.
    #[reflect(range(0.0, 8.0))]
    pub bounces: u32,
    /// Where the baked probes are stored, relative to the asset directory.
    #[reflect(asset)]
    pub file: String,
    /// Hours of the day to bake a keyframe at, for a scene whose sun moves (`[6.0, 12.0,
    /// 18.0]`). The bake puts the sun where the time of day, the latitude and the date put it
    /// and writes one file per hour beside `file` ([`LightProbesDesc::keyframe_file`]); the
    /// runtime loads them all and follows the clock between them.
    ///
    /// Empty -- the default, and what every scene written before the weather has -- is one
    /// bake into `file` itself with the sun the scene placed by hand, byte for byte as before.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub times: Vec<f32>,
}

impl Default for LightProbesDesc {
    fn default() -> Self {
        Self {
            size: [16.0, 6.0, 16.0],
            spacing: 2.0,
            samples: 256,
            bounces: 2,
            file: "lighting.probes".into(),
            times: Vec::new(),
        }
    }
}

impl LightProbesDesc {
    /// The keyframe hours in the order they are baked and loaded: wrapped into `[0, 24)`,
    /// quantized to [`KEYFRAME_HOUR_STEP`], sorted and deduplicated.
    ///
    /// Sorted because the runtime walks the clock through them and a keyframe out of order is
    /// a night that happens at lunchtime; deduplicated because two hours that quantize to the
    /// same name would be two bakes racing for one file. Empty when [`Self::times`] is.
    pub fn keyframe_hours(&self) -> Vec<f32> {
        let mut hours: Vec<f32> = self.times.iter().copied().map(quantize_hour).collect();
        hours.sort_by(f32::total_cmp);
        hours.dedup();
        hours
    }

    /// Where the keyframe for `hour` is stored, relative to the asset directory: [`Self::file`]
    /// with the hour inserted before its extension, `lighting/yard.probes` at 13.5 becoming
    /// `lighting/yard.13.50.probes`.
    ///
    /// The extension is left last so that everything that dispatches on it -- the cook, which
    /// decides what a file *is* by its extension, and the pack's list of packable types --
    /// sees a keyframe as the `.probes` file it is. See [`format_hour`] for the spelling of
    /// the hour.
    pub fn keyframe_file(&self, hour: f32) -> String {
        let hour = format_hour(hour);
        match self.file.rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() => format!("{stem}.{hour}.{extension}"),
            _ => format!("{}.{hour}", self.file),
        }
    }
}

/// The finest keyframe hour the file name can spell: a hundredth of an hour, 36 seconds.
///
/// A step rather than a free float because the hour is part of a file name, and a name has to
/// come back out of the scene file as the same name every time it is written. Anything finer
/// would be a bake whose file the runtime could fail to find by a rounding bit.
pub const KEYFRAME_HOUR_STEP: f32 = 0.01;

/// A keyframe hour in a file name: two digits, a dot and two more, `06.00`, `12.00`, `13.50`.
///
/// Fixed width so that a directory listing of a day's keyframes is in the day's order, and
/// wrapped into `[0, 24)` so that an hour of 24 or -1 names the same file as 0 or 23.
pub fn format_hour(hour: f32) -> String {
    format!("{:05.2}", quantize_hour(hour))
}

/// Reads back what [`format_hour`] wrote (and any other plain number of hours).
pub fn parse_hour(text: &str) -> Option<f32> {
    text.parse::<f32>().ok().filter(|h| h.is_finite())
}

/// An hour wrapped into `[0, 24)` and snapped to [`KEYFRAME_HOUR_STEP`].
///
/// Scaled by a hundred and divided back rather than multiplied by the step, because the step
/// is not a number `f32` has: `600 * 0.01` is a shade under six and would not compare equal to
/// the six that reading `06.00` back gives, which is the whole point of quantizing.
fn quantize_hour(hour: f32) -> f32 {
    if !hour.is_finite() {
        return 0.0;
    }
    let hour = (hour.rem_euclid(24.0) * 100.0).round() / 100.0;
    // Rounding up from 23.999 lands on a 24 that no file name may spell.
    if hour >= 24.0 { 0.0 } else { hour }
}

/// Terrain ground centered on the entity: the tiles of a `*.terrain.ron` asset spread over
/// `world_size` meters along X, with heights from the entity up to `height_scale` meters.
/// Only the entity's translation applies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct TerrainDesc {
    /// The terrain manifest, relative to the asset directory.
    #[reflect(asset)]
    pub asset: String,
    /// Size along X in meters; the size along Z follows from the tile grid.
    #[reflect(step = 1.0, range(1.0, 100000.0))]
    pub world_size: f32,
    /// Height of the highest possible sample in meters.
    #[reflect(step = 1.0, range(0.01, 10000.0))]
    pub height_scale: f32,
    /// The collision layer of the terrain's height fields.
    pub layer: String,
    #[reflect(step = 0.05, range(0.0, 2.0))]
    pub friction: f32,
    /// Friction per painted layer, in the manifest's layer order: sand grips less than rock,
    /// and a tile takes the friction of whichever layer has the most weight at its centre.
    /// Layers past the end of the list, and an empty list, fall back to `friction`.
    ///
    /// The weather lowers whatever this comes to by the wetness of the ground there, so these
    /// are the frictions of a dry day (see the terrain chapter's "Surface state").
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layer_friction: Vec<f32>,
    /// Around cameras, tiles within this many meters stream in.
    #[reflect(step = 10.0, range(0.0, 100000.0))]
    pub load_radius: f32,
    /// Tiles loaded at once, at most (each about 0.7 MB, up to 64 on the GPU).
    #[reflect(range(1.0, 64.0))]
    pub tile_budget: u32,
    /// The painted trees felled so far, as `ackee_terrain::felled` lists them: a save writes
    /// them, and a load lays them down again.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[reflect(skip)]
    pub felled: Vec<u32>,
}

impl Default for TerrainDesc {
    fn default() -> Self {
        Self {
            asset: "terrain/terrain.terrain.ron".into(),
            world_size: 256.0,
            height_scale: 64.0,
            layer: DEFAULT_LAYER.to_owned(),
            friction: 0.7,
            layer_friction: Vec::new(),
            load_radius: 500.0,
            tile_budget: 36,
            felled: Vec::new(),
        }
    }
}

/// A `streaming_volume` entity section (Phase 43c): a box that keeps scenes in the world
/// while a streaming source -- an entity with a `streaming_source`, or the active camera -- is
/// inside it.
///
/// Its `levels` (scene files, usually sub-levels the scene lists with `loaded: false`) start
/// preloading on the I/O workers once a source comes within `margin` metres of the box, are
/// added when it is inside, and are removed once every source is more than `margin` metres out
/// of every volume naming them, so walking along a face does not load and unload them by turns.
/// An add waits for its preload, so what a frame holds never depends on how fast the disk was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct StreamingVolumeDesc {
    /// Half-extents in metres, in the entity's local frame (so its scale scales the box).
    pub half_extents: [f32; 3],
    /// The scenes it keeps in the world, relative to the asset directory.
    pub levels: Vec<String>,
    /// Metres around the box in which its levels preload, and that a source must leave
    /// before they go.
    #[reflect(range(0.0, 1000.0), step = 1.0)]
    pub margin: f32,
}

impl Default for StreamingVolumeDesc {
    fn default() -> Self {
        Self {
            half_extents: [10.0, 10.0, 10.0],
            levels: Vec::new(),
            margin: 20.0,
        }
    }
}

/// A point graph (Phase 79, `ackee_pcg`) run inside a box: procedural content beyond terrain.
///
/// In the editor the graph's output is written into the scene as this entity's children, one
/// per placed prefab or mesh, each named with the key of the point it stands on
/// (`Tree#00ab...`); a child moved or deleted by hand is remembered in `edits` when the volume
/// is regenerated, so hand edits survive regeneration. Children without a key are the
/// author's own and are kept as they are. With `runtime`, nothing is stored: the game
/// generates the cells around its streaming sources, `budget` cells a frame, the same on every
/// machine for a seed (and so on a server and its clients).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct ProceduralDesc {
    /// The `*.pcg.ron` graph, relative to the asset directory.
    pub graph: String,
    /// The run's seed (the graph's own when `None`).
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<u32>,
    /// Half-extents in metres around the entity (its rotation and scale are not applied).
    pub half_extents: [f32; 3],
    /// The editor regenerates whenever the graph or this section changes.
    pub live: bool,
    /// Generated by the game around streaming sources instead of stored in the scene.
    pub runtime: bool,
    /// Cells a frame the game generates at most (runtime only).
    #[reflect(range(1.0, 64.0), step = 1.0)]
    pub budget: u32,
    /// Metres around a streaming source within which cells are generated (runtime only).
    #[reflect(range(0.0, 4000.0), step = 1.0)]
    pub radius: f32,
    /// Hand edits to the generated output, by the key of the point each names.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<ProceduralEdit>,
}

impl Default for ProceduralDesc {
    fn default() -> Self {
        Self {
            graph: String::new(),
            seed: None,
            half_extents: [32.0, 16.0, 32.0],
            live: true,
            runtime: false,
            budget: 2,
            radius: 128.0,
            edits: Vec::new(),
        }
    }
}

/// A hand edit to one generated instance (Phase 79c): it was deleted, or moved to a transform
/// relative to the volume's entity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ProceduralEdit {
    Removed(u64),
    Moved {
        key: u64,
        translation: [f32; 3],
        /// Euler angles in degrees, as a transform's.
        rotation: [f32; 3],
        scale: [f32; 3],
    },
}

impl ProceduralEdit {
    pub fn key(&self) -> u64 {
        match self {
            Self::Removed(key) | Self::Moved { key, .. } => *key,
        }
    }
}

/// Keeps terrain collidable around the entity: tiles within `collider_radius` meters get
/// colliders. Cameras, character controllers and dynamic bodies are sources without one.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct StreamingSourceDesc {
    #[reflect(label = "Collider radius", step = 1.0, range(0.0, 10000.0))]
    pub collider_radius: f32,
}

impl Default for StreamingSourceDesc {
    fn default() -> Self {
        Self {
            collider_radius: 64.0,
        }
    }
}

/// A light shining in every direction from the entity's position.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct PointLightDesc {
    #[reflect(color)]
    pub color: [f32; 3],
    /// Luminous power in lumens (a 60 W bulb gives about 800).
    #[reflect(step = 10.0)]
    pub intensity: f32,
    /// Distance in meters at which the light has faded to nothing.
    #[reflect(step = 0.1)]
    pub range: f32,
    /// Cast shadows (the nearest few shadowed lights get them).
    #[serde(skip_serializing_if = "is_default")]
    pub shadows: bool,
    /// The colour of the light in Kelvin, multiplying `color`. 6500 is white.
    #[reflect(step = 100.0, range(1667.0, 25000.0))]
    pub temperature: f32,
    /// The radius of the bulb in meters: a point light with one is a sphere light, and its
    /// highlight is a disc rather than a point.
    #[reflect(step = 0.01, range(0.0, 5.0))]
    pub radius: f32,
}

impl Default for PointLightDesc {
    fn default() -> Self {
        Self {
            color: [1.0, 0.9, 0.75],
            intensity: 800.0,
            range: 10.0,
            shadows: false,
            temperature: 6500.0,
            radius: 0.0,
        }
    }
}

/// A cone of light along the entity's forward (-Z) direction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct SpotLightDesc {
    #[reflect(color)]
    pub color: [f32; 3],
    /// Luminous intensity in candela along the axis.
    #[reflect(step = 10.0)]
    pub intensity: f32,
    /// Distance in meters at which the light has faded to nothing.
    #[reflect(step = 0.1)]
    pub range: f32,
    /// Half-angle in degrees inside which the light is at full strength.
    #[reflect(label = "Inner angle", range(0.0, 90.0))]
    pub inner_degrees: f32,
    /// Half-angle in degrees at which the light has faded to nothing.
    #[reflect(label = "Outer angle", range(0.0, 90.0))]
    pub outer_degrees: f32,
    /// Cast shadows (the nearest few shadowed lights get them).
    #[serde(skip_serializing_if = "is_default")]
    pub shadows: bool,
    /// The colour of the light in Kelvin, multiplying `color`. 6500 is white.
    #[reflect(step = 100.0, range(1667.0, 25000.0))]
    pub temperature: f32,
    /// The radius of the lamp in meters, which softens its highlight.
    #[reflect(step = 0.01, range(0.0, 5.0))]
    pub radius: f32,
    /// An `.ies` photometric profile, relative to the asset directory: the shape a real
    /// luminaire throws, instead of a cone with a soft edge.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(asset, label = "Photometric profile")]
    pub profile: Option<String>,
    /// How much of its light the fog scatters, as a multiplier on its shaft: 1 is the air's
    /// own answer, less a subtler shaft. What it lights is lit the same.
    #[serde(skip_serializing_if = "is_one_f32")]
    #[reflect(label = "Fog intensity", step = 0.05, range(0.0, 4.0))]
    pub volumetric: f32,
}

impl Default for SpotLightDesc {
    fn default() -> Self {
        Self {
            color: [1.0, 0.95, 0.85],
            intensity: 400.0,
            range: 15.0,
            inner_degrees: 20.0,
            outer_degrees: 30.0,
            shadows: false,
            temperature: 6500.0,
            radius: 0.0,
            profile: None,
            volumetric: 1.0,
        }
    }
}

/// A rectangle of light in the entity's local XY plane, shining along its forward (-Z): a
/// panel, a window, a softbox.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct RectLightDesc {
    #[reflect(color)]
    pub color: [f32; 3],
    /// Luminous power in lumens over the whole rectangle.
    #[reflect(step = 50.0)]
    pub intensity: f32,
    /// Width and height in meters.
    #[reflect(step = 0.05)]
    pub size: [f32; 2],
    /// Distance in meters at which the light has faded to nothing.
    #[reflect(step = 0.1)]
    pub range: f32,
    /// Light from the back as well as the front.
    #[serde(skip_serializing_if = "is_default")]
    #[reflect(label = "Two sided")]
    pub two_sided: bool,
    /// The colour of the light in Kelvin, multiplying `color`. 6500 is white.
    #[reflect(step = 100.0, range(1667.0, 25000.0))]
    pub temperature: f32,
}

impl Default for RectLightDesc {
    fn default() -> Self {
        Self {
            color: [1.0; 3],
            intensity: 1200.0,
            size: [1.0, 0.5],
            range: 12.0,
            two_sided: false,
            temperature: 6500.0,
        }
    }
}

/// A disc of light, shining along the entity's forward (-Z): a downlight, a ring.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct DiscLightDesc {
    #[reflect(color)]
    pub color: [f32; 3],
    /// Luminous power in lumens over the whole disc.
    #[reflect(step = 50.0)]
    pub intensity: f32,
    /// Radius in meters.
    #[reflect(step = 0.05)]
    pub radius: f32,
    /// Distance in meters at which the light has faded to nothing.
    #[reflect(step = 0.1)]
    pub range: f32,
    #[serde(skip_serializing_if = "is_default")]
    #[reflect(label = "Two sided")]
    pub two_sided: bool,
    /// The colour of the light in Kelvin, multiplying `color`. 6500 is white.
    #[reflect(step = 100.0, range(1667.0, 25000.0))]
    pub temperature: f32,
}

impl Default for DiscLightDesc {
    fn default() -> Self {
        Self {
            color: [1.0; 3],
            intensity: 900.0,
            radius: 0.4,
            range: 10.0,
            two_sided: false,
            temperature: 6500.0,
        }
    }
}

/// A textured quad in the XY plane, for 2D games (or signs and billboards in 3D).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct SpriteDesc {
    /// Image file relative to the asset directory; unset draws a solid quad.
    #[reflect(asset)]
    pub texture: Option<String>,
    /// Linear RGBA tint.
    #[reflect(color)]
    pub color: [f32; 4],
    /// Width and height in world units (multiplied by the transform's scale).
    pub size: [f32; 2],
    /// Pivot within the quad: (0, 0) bottom-left, (0.5, 0.5) center.
    #[reflect(range(0.0, 1.0))]
    pub anchor: [f32; 2],
    /// Draw order; higher layers draw on top. Equal layers draw back to front by Z.
    pub layer: i32,
    pub flip_x: bool,
    pub flip_y: bool,
    /// The texture is a grid of frames: columns and rows.
    pub sheet: [u32; 2],
    /// Frame index, left to right then top to bottom.
    pub frame: u32,
    pub animations: Vec<SpriteAnimationDesc>,
    /// Animation to start with.
    #[reflect(label = "Plays at start")]
    pub play: Option<String>,
    /// A nine-slice (Phase 58d): borders in texels of a frame (left, top, right, bottom) that
    /// keep their size as the sprite stretches.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nine_slice: Option<[f32; 4]>,
    /// A normal map in the texture's layout (green up), relative to the asset directory,
    /// which 2D lights shade the sprite by per pixel (Phase 58c).
    #[reflect(asset)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normal_map: Option<String>,
}

impl Default for SpriteDesc {
    fn default() -> Self {
        Self {
            texture: None,
            color: [1.0; 4],
            size: [1.0, 1.0],
            anchor: [0.5, 0.5],
            layer: 0,
            flip_x: false,
            flip_y: false,
            sheet: [1, 1],
            frame: 0,
            animations: Vec::new(),
            play: None,
            nine_slice: None,
            normal_map: None,
        }
    }
}

/// A named run of sprite sheet frames.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct SpriteAnimationDesc {
    pub name: String,
    pub first: u32,
    pub last: u32,
    pub fps: f32,
    pub looping: bool,
}

impl Default for SpriteAnimationDesc {
    fn default() -> Self {
        Self {
            name: String::new(),
            first: 0,
            last: 0,
            fps: 10.0,
            looping: true,
        }
    }
}

/// An orthographic camera looking down -Z at the XY plane.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Camera2dDesc {
    /// Visible height in world units; the width follows the window's aspect ratio.
    #[reflect(label = "Visible height", step = 0.1)]
    pub height: f32,
    #[reflect(color, label = "Clear color")]
    pub clear_color: [f32; 4],
}

impl Default for Camera2dDesc {
    fn default() -> Self {
        Self {
            height: 10.0,
            clear_color: [0.05, 0.05, 0.08, 1.0],
        }
    }
}

/// A particle emitter: billboards that move, shrink and fade over their lifetime.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct ParticlesDesc {
    /// Particles per second while emitting.
    pub rate: f32,
    /// Particles emitted at once when the emitter starts.
    pub burst: u32,
    pub max_particles: u32,
    /// Minimum and maximum lifetime in seconds.
    pub lifetime: [f32; 2],
    /// Minimum and maximum initial speed.
    pub speed: [f32; 2],
    /// Emission direction in the entity's local space.
    pub direction: [f32; 3],
    /// Particles leave within this angle of `direction` (180 = all directions).
    #[reflect(label = "Spread", range(0.0, 180.0))]
    pub spread_degrees: f32,
    /// Keep particles in the local XY plane (for 2D).
    pub flat: bool,
    /// Half extents of the local box particles are born in (zero: at the entity's origin).
    pub area: [f32; 3],
    /// Acceleration in world units per second squared.
    pub gravity: [f32; 3],
    /// Fraction of velocity lost per second.
    pub drag: f32,
    /// Size at birth and at death.
    pub size: [f32; 2],
    /// Linear RGBA at birth and at death.
    #[reflect(color)]
    pub color_start: [f32; 4],
    #[reflect(color)]
    pub color_end: [f32; 4],
    /// Image file; unset uses a soft round dot.
    #[reflect(asset)]
    pub texture: Option<String>,
    /// Add light instead of blending (sparks, fire, magic).
    pub additive: bool,
    /// Shade the particles with the scene's lights instead of drawing their color as it is
    /// (smoke and dust, rather than sparks).
    #[serde(skip_serializing_if = "is_default")]
    pub lit: bool,
    /// How much of the wind these particles follow, from 0 (nothing; the default, and what
    /// every emitter did before there was weather) to 1 (they drift downwind at the wind's own
    /// speed). Smoke and dust want 1, a spark or a splash of blood wants 0.
    ///
    /// The wind is read when a particle is born and carried for the whole of its life, as a
    /// constant velocity added to the closed form -- so a puff already in the air keeps the
    /// wind it left in, and a gust moves the next puff rather than teleporting this one.
    #[serde(skip_serializing_if = "is_zero_f32")]
    #[reflect(range(0.0, 1.0))]
    pub wind: f32,
    pub emitting: bool,
    /// Stop emitting after this many seconds.
    pub duration: Option<f32>,
    /// Remove the entity once it has stopped emitting and all particles died.
    pub despawn_when_done: bool,
    /// Size over the particle's life (Phase 41a), in place of `size`'s straight line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_curve: Option<CurveDesc>,
    /// Linear RGBA over the particle's life, in place of `color_start` to `color_end`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_gradient: Option<GradientDesc>,
    /// Multiplies the alpha over the particle's life.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alpha_curve: Option<CurveDesc>,
    /// Multiplies the particle's velocity over its life: 1 as it is, 0 stopped. An emitter
    /// with this or `drag_curve` is stepped on the CPU rather than placed in closed form.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed_curve: Option<CurveDesc>,
    /// Multiplies `drag` over the particle's life.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drag_curve: Option<CurveDesc>,
    /// The billboard's turn at birth, drawn between the two, in degrees.
    #[serde(skip_serializing_if = "is_zero_range")]
    pub rotation: [f32; 2],
    /// Degrees added to the turn at birth over the particle's life.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rotation_curve: Option<CurveDesc>,
    /// The texture as a sprite sheet the particle plays through (Phase 41b).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flipbook: Option<FlipbookDesc>,
    /// Metres over which a particle fades out where it meets the scene behind it, so smoke
    /// does not show a hard line on the ground (Phase 41b); 0 for none.
    #[serde(skip_serializing_if = "is_zero_f32")]
    #[reflect(range(0.0, 10.0))]
    pub soft: f32,
    /// What particles do where they meet something (Phase 41c).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collision: Option<ParticleCollisionDesc>,
    /// Other emitters fired by this one's particles' births, deaths and collisions.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sub_emitters: Vec<SubEmitterDesc>,
    /// Each particle drawn as a mesh rather than a billboard (Phase 41d): debris, leaves,
    /// shell casings.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh: Option<ParticleMeshDesc>,
    /// Seconds of its velocity a billboard is stretched along (Phase 41d): its length grows
    /// by its speed times this, trailing behind it, so sparks and rain streak. 0 for none.
    #[serde(skip_serializing_if = "is_zero_f32")]
    #[reflect(range(0.0, 1.0))]
    pub stretch: f32,
    /// A ribbon each particle leaves behind it (Phase 41e).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trail: Option<TrailDesc>,
    /// Draw every particle whatever the `particle_density` graphics setting says: for an
    /// effect the game must show whole (a muzzle flash of one particle, a hit marker), where
    /// a preset that thins smoke and motes would otherwise leave some of them undrawn.
    #[serde(skip_serializing_if = "is_default")]
    pub keep_density: bool,
    /// How many kelvin hotter than the air these particles are, to a thermal imager
    /// (`set_thermal_view`): 900 for a fire, 300 for an exhaust, 1 for dust. Left out, it is the
    /// `Heat` of the entity, and without one told from how brightly they shine.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[reflect(range(-100.0, 1000.0))]
    pub heat: Option<f32>,
    /// Hides what is behind it from a thermal imager as it does from the eye: the smoke of a
    /// grenade made for that. Any other smoke lets most of the warmth through.
    #[serde(skip_serializing_if = "is_default")]
    pub blocks_thermal: bool,
}

/// A trail (Phase 41e): a camera-facing ribbon through the points something has passed,
/// each kept for `lifetime` seconds. Its width and colour run from its head (0, where the
/// thing is now) to its tail (1, the oldest point).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct TrailDesc {
    /// Seconds a point of the trail lasts: how far back in time the tail is.
    #[reflect(range(0.01, 10.0))]
    pub lifetime: f32,
    /// Metres the head moves before it leaves a point behind.
    #[reflect(range(0.001, 2.0))]
    pub min_distance: f32,
    /// The most points a trail keeps; the oldest go first.
    #[reflect(range(2.0, 256.0))]
    pub max_points: u32,
    /// Width in metres at the head and at the tail.
    pub width: [f32; 2],
    /// Width along the trail, replacing `width`'s straight line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width_curve: Option<CurveDesc>,
    #[reflect(color)]
    pub color_start: [f32; 4],
    #[reflect(color)]
    pub color_end: [f32; 4],
    /// Colour along the trail, replacing `color_start` and `color_end`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_gradient: Option<GradientDesc>,
    /// Alpha along the trail, multiplying the colour's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alpha_curve: Option<CurveDesc>,
    /// Stretched along the trail, head to tail, and across it; without one the ribbon is
    /// solid down the middle and soft at its edges.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub texture: Option<String>,
    pub additive: bool,
    /// A particle's trail takes the particle's colour too.
    pub inherit_color: bool,
}

impl Default for TrailDesc {
    fn default() -> Self {
        Self {
            lifetime: 0.5,
            min_distance: 0.05,
            max_points: 64,
            width: [0.1, 0.0],
            width_curve: None,
            color_start: [1.0, 1.0, 1.0, 1.0],
            color_end: [1.0, 1.0, 1.0, 0.0],
            color_gradient: None,
            alpha_curve: None,
            texture: None,
            additive: true,
            inherit_color: true,
        }
    }
}

impl TrailDesc {
    /// The width and colour at `t` along the trail, 0 at its head and 1 at its tail.
    pub fn sample(&self, t: f32) -> (f32, [f32; 4]) {
        let t = t.clamp(0.0, 1.0);
        let width = self
            .width_curve
            .as_ref()
            .map_or(self.width[0] + (self.width[1] - self.width[0]) * t, |c| {
                c.sample(t)
            });
        let mut color = match &self.color_gradient {
            Some(gradient) => gradient.sample(t),
            None => std::array::from_fn(|c| {
                self.color_start[c] + (self.color_end[c] - self.color_start[c]) * t
            }),
        };
        if let Some(alpha) = &self.alpha_curve {
            color[3] *= alpha.sample(t);
        }
        (width.max(0.0), color)
    }
}

/// Particles drawn as meshes (Phase 41d): each live particle an instance of `mesh` in
/// `material`, through the vertex path, scaled by its size, tinted by its colour and faded by
/// its alpha as an appearance override fades a model (ADR 0070).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParticleMeshDesc {
    pub mesh: MeshDesc,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<MaterialDesc>,
    /// How each mesh is turned.
    #[serde(default)]
    pub orient: ParticleOrient,
}

/// How a mesh particle is turned.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParticleOrient {
    /// By its turn ([`ParticlesDesc::rotation`] and its curve), about an axis across the way
    /// it was thrown: a tumble.
    #[default]
    Tumble,
    /// Its +Y along its velocity: arrows, shell casings, streaks.
    Velocity,
}

/// What a particle does where it meets a surface.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum CollisionResponse {
    /// Reflects off it, losing what `bounce` and `friction` say.
    #[default]
    Bounce,
    /// Stays where it hit for the rest of its life.
    Stick,
    /// Dies there.
    Die,
}

/// Collision for an emitter's particles (Phase 41c): against the physics scene, on every tier
/// and with events (`physics`), and against the frame's depth buffer on the Full tier, which
/// changes only what is drawn (`depth`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct ParticleCollisionDesc {
    pub response: CollisionResponse,
    /// How much of the speed into the surface a bounce keeps, 0 to 1.
    #[reflect(range(0.0, 1.0))]
    pub bounce: f32,
    /// How much of the speed along the surface a bounce loses, 0 to 1.
    #[reflect(range(0.0, 1.0))]
    pub friction: f32,
    /// Test against the physics scene's colliders (on the CPU, every tier).
    pub physics: bool,
    /// The collision layers the physics test hits; empty for every layer.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<String>,
    /// Test against the frame's depth on the Full tier: what is drawn only.
    pub depth: bool,
}

impl Default for ParticleCollisionDesc {
    fn default() -> Self {
        Self {
            response: CollisionResponse::Bounce,
            bounce: 0.4,
            friction: 0.2,
            physics: true,
            layers: Vec::new(),
            depth: false,
        }
    }
}

/// What fires a sub-emitter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum SubEmitterEvent {
    Birth,
    #[default]
    Death,
    Collision,
}

/// Another emitter fired at a particle's birth, death or collision (Phase 41c): `count` of its
/// particles where the event was, given `inherit_velocity` of the particle's velocity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct SubEmitterDesc {
    pub on: SubEmitterEvent,
    /// A `*.particles.ron` file holding the sub-emitter's own description, relative to the asset
    /// directory. A file rather than a description inside this one, so effects can share it.
    #[reflect(asset)]
    pub particles: String,
    pub count: u32,
    #[reflect(range(0.0, 1.0))]
    pub inherit_velocity: f32,
}

impl Default for SubEmitterDesc {
    fn default() -> Self {
        Self {
            on: SubEmitterEvent::Death,
            particles: String::new(),
            count: 4,
            inherit_velocity: 0.0,
        }
    }
}

/// A sprite sheet a particle plays through: `columns` by `rows` frames, left to right and top to
/// bottom.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct FlipbookDesc {
    #[reflect(range(1.0, 255.0))]
    pub columns: u32,
    #[reflect(range(1.0, 255.0))]
    pub rows: u32,
    /// Frames used, from the first; 0 for every cell.
    pub frames: u32,
    /// Frames a second, looping; 0 plays the frames once over the particle's life.
    pub fps: f32,
    /// Crossfade from each frame to the next, rather than step.
    pub blend: bool,
}

impl Default for FlipbookDesc {
    fn default() -> Self {
        Self {
            columns: 4,
            rows: 4,
            frames: 0,
            fps: 0.0,
            blend: true,
        }
    }
}

impl FlipbookDesc {
    /// Frames played: `frames`, or every cell, never more than there are cells.
    pub fn frame_count(&self) -> u32 {
        let cells = self.columns.clamp(1, 255) * self.rows.clamp(1, 255);
        match self.frames {
            0 => cells,
            n => n.min(cells),
        }
    }

    /// The frame shown `age` seconds into a life `t` of the way through: its whole part is the
    /// frame, its fraction how far the crossfade to the next has gone (0 without blending).
    pub fn frame(&self, age: f32, t: f32) -> f32 {
        let n = self.frame_count() as f32;
        let frame = if self.fps > 0.0 {
            let x = age * self.fps;
            x - n * (x / n).floor()
        } else {
            (t.clamp(0.0, 1.0) * n).min(n - 1.0)
        };
        if self.blend { frame } else { frame.floor() }
    }

    /// The sheet as instances carry it: columns and rows in one number (`columns * 256 +
    /// rows`), and the frame count, negative when it loops.
    pub fn sheet(&self) -> [f32; 2] {
        let packed = (self.columns.clamp(1, 255) * 256 + self.rows.clamp(1, 255)) as f32;
        let n = self.frame_count() as f32;
        [packed, if self.fps > 0.0 { -n } else { n }]
    }
}

fn is_zero_range(range: &[f32; 2]) -> bool {
    *range == [0.0, 0.0]
}

/// One point of a [`CurveDesc`]: a value at a fraction of a particle's life.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, Reflect)]
pub struct CurveKey {
    /// 0 at birth, 1 at death.
    #[reflect(range(0.0, 1.0))]
    pub t: f32,
    pub value: f32,
}

/// A number over a particle's life (Phase 41a): straight lines between its keys, the first
/// key's value before it and the last's after.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Reflect)]
pub struct CurveDesc {
    pub keys: Vec<CurveKey>,
}

impl CurveDesc {
    /// A curve through `keys` (`(t, value)` pairs).
    pub fn new(keys: &[(f32, f32)]) -> Self {
        Self {
            keys: keys
                .iter()
                .map(|&(t, value)| CurveKey { t, value })
                .collect(),
        }
    }

    /// The value at `t` (keys in any order; sorted by `t` here).
    pub fn sample(&self, t: f32) -> f32 {
        let mut keys: Vec<CurveKey> = self
            .keys
            .iter()
            .copied()
            .filter(|k| k.t.is_finite() && k.value.is_finite())
            .collect();
        keys.sort_by(|a, b| a.t.total_cmp(&b.t));
        sample_keys(&keys, t, |k| k.t, |k| k.value, |a, b, f| a + (b - a) * f).unwrap_or(1.0)
    }
}

/// One point of a [`GradientDesc`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, Reflect)]
pub struct GradientKey {
    #[reflect(range(0.0, 1.0))]
    pub t: f32,
    /// Linear RGBA.
    #[reflect(color)]
    pub color: [f32; 4],
}

/// A colour over a particle's life (Phase 41a), in straight lines between its keys.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Reflect)]
pub struct GradientDesc {
    pub keys: Vec<GradientKey>,
}

impl GradientDesc {
    /// A gradient through `keys` (`(t, rgba)` pairs).
    pub fn new(keys: &[(f32, [f32; 4])]) -> Self {
        Self {
            keys: keys
                .iter()
                .map(|&(t, color)| GradientKey { t, color })
                .collect(),
        }
    }

    /// The colour at `t`.
    pub fn sample(&self, t: f32) -> [f32; 4] {
        let mut keys: Vec<GradientKey> = self
            .keys
            .iter()
            .copied()
            .filter(|k| k.t.is_finite() && k.color.iter().all(|c| c.is_finite()))
            .collect();
        keys.sort_by(|a, b| a.t.total_cmp(&b.t));
        sample_keys(
            &keys,
            t,
            |k| k.t,
            |k| k.color,
            |a, b, f| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * f),
        )
        .unwrap_or([1.0; 4])
    }
}

/// Straight lines between sorted keys; `None` with no keys.
fn sample_keys<K, V: Copy>(
    keys: &[K],
    t: f32,
    at: impl Fn(&K) -> f32,
    value: impl Fn(&K) -> V,
    lerp: impl Fn(V, V, f32) -> V,
) -> Option<V> {
    let first = keys.first()?;
    if t <= at(first) {
        return Some(value(first));
    }
    for pair in keys.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if t <= at(b) {
            let span = at(b) - at(a);
            let f = if span > 0.0 { (t - at(a)) / span } else { 1.0 };
            return Some(lerp(value(a), value(b), f));
        }
    }
    keys.last().map(value)
}

impl Default for ParticlesDesc {
    fn default() -> Self {
        Self {
            rate: 20.0,
            burst: 0,
            max_particles: 256,
            lifetime: [0.8, 1.2],
            speed: [1.0, 2.0],
            direction: [0.0, 1.0, 0.0],
            spread_degrees: 25.0,
            flat: false,
            area: [0.0; 3],
            gravity: [0.0, 0.0, 0.0],
            drag: 0.0,
            size: [0.2, 0.05],
            color_start: [1.0, 1.0, 1.0, 1.0],
            color_end: [1.0, 1.0, 1.0, 0.0],
            texture: None,
            additive: true,
            lit: false,
            wind: 0.0,
            emitting: true,
            duration: None,
            despawn_when_done: false,
            size_curve: None,
            color_gradient: None,
            alpha_curve: None,
            speed_curve: None,
            drag_curve: None,
            rotation: [0.0, 0.0],
            rotation_curve: None,
            flipbook: None,
            soft: 0.0,
            collision: None,
            sub_emitters: Vec::new(),
            mesh: None,
            stretch: 0.0,
            trail: None,
            keep_density: false,
            heat: None,
            blocks_thermal: false,
        }
    }
}

/// What a property clip file is called: `<name>.propclip.ron` (Phase 42a).
pub const PROPERTY_CLIP_SUFFIX: &str = ".propclip.ron";

/// A property clip (Phase 42a): tracks that key reflected fields over time -- a door's hinge
/// turning, a light's intensity flickering, a material-free colour fading -- evaluated on the
/// fixed tick. Engine components are named as ADR 0013 names them (`Transform`, `PointLight`);
/// a gameplay component by its type name, short or qualified.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PropertyClip {
    /// Seconds; 0 for as long as the last key.
    #[serde(skip_serializing_if = "is_zero_f32")]
    pub length: f32,
    pub looping: bool,
    pub tracks: Vec<PropertyTrack>,
}

impl PropertyClip {
    /// How long the clip is: its `length`, or its last key's time.
    pub fn duration(&self) -> f32 {
        if self.length > 0.0 {
            return self.length;
        }
        self.tracks
            .iter()
            .flat_map(|t| t.keys.iter().map(|k| k.time))
            .fold(0.0, f32::max)
    }

    /// Reads a clip file.
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let text =
            ackee_vfs::read_to_string(path).map_err(|e| format!("`{}`: {e}", path.display()))?;
        ron::from_str(&text).map_err(|e| format!("`{}`: {e}", path.display()))
    }
}

/// One keyed field.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PropertyTrack {
    /// Which entity: names of children down from the clip's own entity, joined by `/`
    /// (`"Hinge"`, `"Door/Hinge"`); empty for the entity itself.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub target: String,
    pub component: String,
    pub field: String,
    /// In time order (sorted when the clip is played).
    pub keys: Vec<PropertyKey>,
    /// Where a sub-sequence put the track (Phase 81a): the parent's seconds it writes between,
    /// set only when [`SequenceDesc::flatten`] brings a sub-sequence's tracks in. Never in a
    /// file.
    #[serde(skip)]
    pub window: Option<[f32; 2]>,
}

/// A field's value at a time, and how it eases to the next key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PropertyKey {
    /// Seconds from the start of the clip.
    pub time: f32,
    /// As a scene writes a property ([`PropertyLiteral`]): a number, a list of numbers for a
    /// vector, colour or quaternion, `true`/`false`, a string.
    pub value: PropertyLiteral,
    #[serde(default, skip_serializing_if = "Ease::is_linear")]
    pub ease: Ease,
}

/// How a key eases to the next one. Values that cannot be blended (a bool, a string, an enum,
/// an entity) step whatever this says.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub enum Ease {
    #[default]
    Linear,
    /// Holds the key's value until the next key.
    Step,
    /// Slow out of the key and into the next (smoothstep).
    Smooth,
    /// By a curve from 0 to 1 over the gap: the editor's curve widget (Phase 41f).
    Curve(CurveDesc),
}

impl Ease {
    pub fn is_linear(&self) -> bool {
        matches!(self, Self::Linear)
    }

    /// How far toward the next key a fraction `f` of the gap is.
    pub fn apply(&self, f: f32) -> f32 {
        let f = f.clamp(0.0, 1.0);
        match self {
            Self::Linear => f,
            Self::Step => 0.0,
            Self::Smooth => f * f * (3.0 - 2.0 * f),
            Self::Curve(curve) if curve.keys.is_empty() => f,
            Self::Curve(curve) => curve.sample(f),
        }
    }
}

/// An entity playing a property clip (Phase 42a).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct PropertyAnimationDesc {
    /// The `*.propclip.ron` file, relative to the asset directory.
    #[reflect(asset)]
    pub clip: String,
    /// Whether it plays from the start of the scene.
    pub playing: bool,
    #[reflect(range(0.0, 4.0))]
    pub speed: f32,
}

impl Default for PropertyAnimationDesc {
    fn default() -> Self {
        Self {
            clip: String::new(),
            playing: true,
            speed: 1.0,
        }
    }
}

/// What a sequence file is called: `<name>.sequence.ron` (Phase 42b).
pub const SEQUENCE_SUFFIX: &str = ".sequence.ron";

/// A sequence (Phase 42b): a cutscene, a door opening with its light and its sound, a camera
/// move -- tracks of the scene's entities, named by path from a top-level entity
/// (`"Villa/Front door/Hinge"`), keyed in seconds from the start.
///
/// Every key that is a moment rather than a value (a cut, a clip started, a sound, a burst, an
/// event) happens once, on the fixed tick whose step reaches its time, in the order of the
/// tracks below and then of the keys within a track.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SequenceDesc {
    /// Seconds; 0 for as long as its last key.
    #[serde(skip_serializing_if = "is_zero_f32")]
    pub length: f32,
    /// What its properties, transforms and cameras are left as when it stops, at its end or
    /// part way.
    pub stop: SequenceStop,
    /// Fields keyed over time, transforms among them (`component: "Transform"`), as a
    /// property clip's tracks are; their `target` is a path from the scene's top.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub properties: Vec<PropertyTrack>,
    /// Which camera the frame is drawn from.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub camera: Vec<CameraCut>,
    /// Clips started on characters' animators.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub animation: Vec<AnimationKey>,
    /// Sounds played.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub audio: Vec<SoundKey>,
    /// Emitters burst, started or stopped.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub particles: Vec<ParticleKey>,
    /// Functions of gameplay components -- Rust, C++ or graphs -- called.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<EventKey>,
    /// Captions shown (Phase 59e): who speaks, what, and for how long, as gameplay's
    /// `caption_show` shows them, so a cutscene's lines are captioned with its sounds.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub captions: Vec<CaptionKey>,
    /// Numbers keyed with curves and their tangents (Phase 81a), as a take's controls and a
    /// clip's float curves are: a field, or one number of a vector, a colour or a rotation.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub curves: Vec<CurveTrack>,
    /// Shots (Phase 81a): named stretches of the timeline, each from a camera. A shot cuts to
    /// its camera at its start; a movie render names it in a burn-in and can render it alone.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shots: Vec<ShotDesc>,
    /// Other sequences played inside this one (Phase 81a), each a stretch of the other's
    /// timeline placed on this one's.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subsequences: Vec<SubSequenceKey>,
    /// Fades to and from a colour over the whole frame (Phase 81a).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fades: Vec<FadeKey>,
    /// Takes (Phase 80d's `*.take.ron`) posing characters (Phase 81a).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub takes: Vec<TakeKey>,
}

/// A number keyed with a curve (Phase 81a): the field `component.field` of the entity at
/// `target`, or one number of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CurveTrack {
    /// The entity, by path from the scene's top.
    pub target: String,
    pub component: String,
    pub field: String,
    /// Which number of a vector or a colour the curve keys (0 to 3: x, y, z, w or red, green,
    /// blue, alpha), or of a rotation (0 to 2: its angles about X, Y and Z in degrees, applied
    /// in that order). `None` keys a number field whole.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<u8>,
    /// Seconds from the sequence's start.
    pub curve: ackee_curve::Curve,
    /// Where a sub-sequence put the track (see [`PropertyTrack::window`]). Never in a file.
    #[serde(skip)]
    pub window: Option<[f32; 2]>,
}

/// A shot (Phase 81a).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShotDesc {
    pub name: String,
    pub start: f32,
    pub end: f32,
    /// The camera entity, by path.
    pub camera: String,
}

/// A stretch of another sequence played inside this one (Phase 81a).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubSequenceKey {
    /// When it starts on this sequence's timeline.
    pub time: f32,
    /// The `*.sequence.ron` file, relative to the asset directory.
    pub sequence: String,
    /// Where in the other sequence it starts, seconds.
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub start: f32,
    /// How much of it plays, seconds; 0 plays it to its end.
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub length: f32,
}

/// A fade over the whole frame (Phase 81a): from wherever the fade is at `time` to `to` over
/// `seconds`, 0 clear and 1 all colour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FadeKey {
    pub time: f32,
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub seconds: f32,
    pub to: f32,
    /// Linear RGB; black when left out.
    #[serde(default, skip_serializing_if = "is_black")]
    pub color: [f32; 3],
}

fn is_black(color: &[f32; 3]) -> bool {
    *color == [0.0; 3]
}

/// A take posing a character from `time` (Phase 81a): every joint the take keys, over what the
/// character's animator does, for the take's length or `length`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TakeKey {
    pub time: f32,
    /// The character, by path.
    pub target: String,
    /// The `*.take.ron` file, relative to the asset directory.
    pub take: String,
    /// Seconds; 0 for the take's own length.
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub length: f32,
    /// The parent's second a sub-sequence's stretch ends at, past which the take stops
    /// posing (set by [`SequenceDesc::flatten`]). Never in a file.
    #[serde(skip)]
    pub until: Option<f32>,
}

/// How deep sub-sequences may nest in one another.
pub const SUBSEQUENCE_DEPTH: usize = 8;

/// A caption a sequence shows (Phase 59e).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptionKey {
    pub time: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
    /// A string key in the run's locale, or the line itself.
    pub text: String,
    /// How long it shows.
    pub seconds: f32,
}

impl SequenceDesc {
    /// How long the sequence is: its `length`, or its last key's time.
    pub fn duration(&self) -> f32 {
        if self.length > 0.0 {
            return self.length;
        }
        let keys = self
            .properties
            .iter()
            .flat_map(|t| t.keys.iter().map(|k| k.time))
            .chain(self.camera.iter().map(|k| k.time + k.blend.max(0.0)))
            .chain(self.animation.iter().map(|k| k.time))
            .chain(self.audio.iter().map(|k| k.time))
            .chain(self.particles.iter().map(|k| k.time))
            .chain(self.events.iter().map(|k| k.time))
            .chain(self.captions.iter().map(|k| k.time))
            .chain(
                self.curves
                    .iter()
                    .flat_map(|t| t.curve.keys.iter().map(|k| k.time)),
            )
            .chain(self.shots.iter().map(|s| s.end.max(s.start)))
            .chain(self.subsequences.iter().map(|k| k.time + k.length.max(0.0)))
            .chain(self.fades.iter().map(|k| k.time + k.seconds.max(0.0)))
            .chain(self.takes.iter().map(|k| k.time + k.length.max(0.0)));
        keys.fold(0.0, f32::max)
    }

    /// The sequence with its sub-sequences played into it and its shots made camera cuts:
    /// what plays. `load` reads a sequence file by the path a [`SubSequenceKey`] names.
    ///
    /// A sub-sequence's keys move to where it starts on this timeline and only those inside
    /// the stretch it plays are kept; its property and curve tracks write only inside that
    /// stretch ([`PropertyTrack::window`]); its shots are this sequence's shots too. Its own
    /// sub-sequences are flattened first, at most [`SUBSEQUENCE_DEPTH`] deep, and a sequence
    /// inside itself is an error. Keys of this sequence come before a sub-sequence's on the
    /// same tick, sub-sequences in the order they are listed.
    pub fn flatten(
        &self,
        load: &mut dyn FnMut(&str) -> Result<SequenceDesc, String>,
    ) -> Result<SequenceDesc, String> {
        self.flatten_inside(load, &mut Vec::new())
    }

    fn flatten_inside(
        &self,
        load: &mut dyn FnMut(&str) -> Result<SequenceDesc, String>,
        stack: &mut Vec<String>,
    ) -> Result<SequenceDesc, String> {
        let mut out = self.clone();
        out.subsequences.clear();
        // A shot cuts to its camera at its start, after the cuts the camera track keys there.
        let mut shots: Vec<&ShotDesc> = self.shots.iter().collect();
        shots.sort_by(|a, b| a.start.total_cmp(&b.start));
        out.camera.extend(shots.into_iter().map(|shot| CameraCut {
            time: shot.start,
            camera: shot.camera.clone(),
            blend: 0.0,
        }));
        for key in &self.subsequences {
            if stack.contains(&key.sequence) {
                return Err(format!("`{}` plays inside itself", key.sequence));
            }
            if stack.len() >= SUBSEQUENCE_DEPTH {
                return Err(format!(
                    "sub-sequences nest more than {SUBSEQUENCE_DEPTH} deep at `{}`",
                    key.sequence
                ));
            }
            stack.push(key.sequence.clone());
            let child = load(&key.sequence)?.flatten_inside(load, stack)?;
            stack.pop();
            let from = key.start.max(0.0);
            let length = match key.length > 0.0 {
                true => key.length,
                false => (child.duration() - from).max(0.0),
            };
            let (until, shift) = (from + length, key.time - from);
            let window = [key.time, key.time + length];
            let inside = |t: f32| t >= from && t <= until;
            let narrow = |own: Option<[f32; 2]>| match own {
                Some([a, b]) => Some([(a + shift).max(window[0]), (b + shift).min(window[1])]),
                None => Some(window),
            };
            for track in child.properties {
                let mut track = track;
                for k in &mut track.keys {
                    k.time += shift;
                }
                track.window = narrow(track.window);
                out.properties.push(track);
            }
            for track in child.curves {
                let mut track = track;
                for k in &mut track.curve.keys {
                    k.time += shift;
                }
                track.window = narrow(track.window);
                out.curves.push(track);
            }
            macro_rules! moments {
                ($list:ident) => {
                    out.$list
                        .extend(
                            child
                                .$list
                                .into_iter()
                                .filter(|k| inside(k.time))
                                .map(|mut k| {
                                    k.time += shift;
                                    k
                                }),
                        );
                };
            }
            moments!(camera);
            moments!(animation);
            moments!(audio);
            moments!(particles);
            moments!(events);
            moments!(captions);
            moments!(fades);
            out.takes.extend(
                child
                    .takes
                    .into_iter()
                    .filter(|k| inside(k.time))
                    .map(|mut k| {
                        k.time += shift;
                        // A take runs no further than the stretch it is in.
                        k.until = Some(k.until.map_or(window[1], |u| (u + shift).min(window[1])));
                        k
                    }),
            );
            out.shots
                .extend(child.shots.into_iter().filter_map(|mut shot| {
                    let start = (shot.start + shift).max(window[0]);
                    let end = (shot.end + shift).min(window[1]);
                    (end > start).then(|| {
                        shot.start = start;
                        shot.end = end;
                        shot
                    })
                }));
        }
        Ok(out)
    }

    /// How far the frame is faded at `time`, 0 to 1, and to what colour: each fade key moves
    /// from where the last left the fade to its `to` over its seconds.
    pub fn fade_at(&self, time: f32) -> (f32, [f32; 3]) {
        let mut keys: Vec<&FadeKey> = self.fades.iter().collect();
        keys.sort_by(|a, b| a.time.total_cmp(&b.time));
        let (mut level, mut color) = (0.0f32, [0.0f32; 3]);
        for key in keys {
            if key.time > time {
                break;
            }
            let f = match key.seconds > 0.0 {
                true => ((time - key.time) / key.seconds).clamp(0.0, 1.0),
                false => 1.0,
            };
            // The colour is the key's from its start: fading from black to white goes through
            // white at the level the black had reached.
            color = key.color;
            level += (key.to.clamp(0.0, 1.0) - level) * f;
        }
        (level, color)
    }

    /// The shot at `time`: the last one started by then and not yet ended.
    pub fn shot_at(&self, time: f32) -> Option<&ShotDesc> {
        self.shots
            .iter()
            .filter(|s| s.start <= time && time < s.end)
            .max_by(|a, b| a.start.total_cmp(&b.start))
    }

    /// Reads a sequence file.
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let text =
            ackee_vfs::read_to_string(path).map_err(|e| format!("`{}`: {e}", path.display()))?;
        ron::from_str(&text).map_err(|e| format!("`{}`: {e}", path.display()))
    }
}

/// What a sequence leaves behind when it stops.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SequenceStop {
    /// Everything as the sequence last set it.
    #[default]
    Keep,
    /// Every field and camera it touched as it was before it started.
    Restore,
}

/// A cut to a camera, or a blend to it over `blend` seconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraCut {
    pub time: f32,
    /// The camera entity, by path.
    pub camera: String,
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub blend: f32,
}

/// A clip started on a character.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationKey {
    pub time: f32,
    pub target: String,
    pub clip: String,
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub blend: f32,
    #[serde(default)]
    pub looping: bool,
}

/// A sound played, from the asset directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoundKey {
    pub time: f32,
    pub sound: String,
    #[serde(default = "one_f32")]
    pub volume: f32,
}

fn one_f32() -> f32 {
    1.0
}

/// Something done to an emitter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParticleKey {
    pub time: f32,
    pub target: String,
    pub action: ParticleAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParticleAction {
    Burst(u32),
    Start,
    Stop,
}

/// A function of a gameplay component called: a module's (Rust or C++) or a graph's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventKey {
    pub time: f32,
    pub target: String,
    pub component: String,
    pub function: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<PropertyLiteral>,
}

/// A ragdoll for a skinned glTF mesh: physics bodies for its bones, from a `*.ragdoll.ron`
/// file or generated from the skeleton. Needs an `animator` (every skinned mesh has one).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RagdollDesc {
    /// A ragdoll file relative to the asset directory; unset generates one from the skeleton
    /// and the mesh's skin weights.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    pub mode: RagdollModeDesc,
    /// Motor strength in powered and partial modes, 0 to 1.
    pub strength: f32,
    /// A spring holding the root bone to its animated orientation in powered mode, 0 to 1.
    pub balance: f32,
    /// Kilograms for a generated ragdoll (a file has its own).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_mass: Option<f32>,
    /// The clips a get-up plays when the character lies face down or face up.
    pub get_up_face_down_clip: String,
    pub get_up_face_up_clip: String,
    /// How a replicated entity's ragdoll plays on clients.
    #[serde(skip_serializing_if = "is_default_network")]
    pub network: RagdollNetworkDesc,
}

fn is_default_network(network: &RagdollNetworkDesc) -> bool {
    *network == RagdollNetworkDesc::Cosmetic
}

/// How a ragdoll plays in a networked game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RagdollNetworkDesc {
    /// Clients simulate their own from the server's mode changes, impulses and get-ups.
    #[default]
    Cosmetic,
    /// Clients show the server's pose (for ragdolls gameplay depends on).
    Replicated,
}

impl Default for RagdollDesc {
    fn default() -> Self {
        Self {
            asset: None,
            mode: RagdollModeDesc::Kinematic,
            strength: 1.0,
            balance: 0.0,
            total_mass: None,
            get_up_face_down_clip: "GetUpFront".into(),
            get_up_face_up_clip: "GetUpBack".into(),
            network: RagdollNetworkDesc::Cosmetic,
        }
    }
}

/// How a ragdoll starts.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub enum RagdollModeDesc {
    /// The bodies follow the animation (and can be handed over later).
    #[default]
    Kinematic,
    /// A loose ragdoll.
    Dynamic,
    /// Motors track the animation.
    Powered,
    /// Powered (or loose with strength 0) from `root_bone` down.
    Partial { root_bone: String },
}

/// An entity the server replicates to clients. Scenes cannot name an owner: an entity is the
/// server's until gameplay hands it to a client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct ReplicatedDesc {
    /// Which clients get the entity.
    pub relevancy: RelevancyDesc,
    /// Metres, for `Distance` relevancy.
    #[reflect(range(0.0, 100000.0))]
    pub distance: f32,
    /// Its weight when the snapshot byte budget is shared out; 1 is normal.
    #[reflect(range(0.0, 100.0))]
    pub priority: f32,
    /// Show remote copies interpolated between snapshots.
    pub interpolate: bool,
    /// Whether the owning client simulates it ahead of the server.
    pub predict: PredictDesc,
}

impl Default for ReplicatedDesc {
    fn default() -> Self {
        Self {
            relevancy: RelevancyDesc::Always,
            distance: 100.0,
            priority: 1.0,
            interpolate: true,
            predict: PredictDesc::None,
        }
    }
}

/// Which clients a replicated entity is sent to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Reflect)]
pub enum RelevancyDesc {
    /// Everyone.
    #[default]
    Always,
    /// Clients whose player is within `distance`.
    Distance,
    /// Only its owner.
    OwnerOnly,
}

/// Whether a client simulates a replicated entity ahead of the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Reflect)]
pub enum PredictDesc {
    /// Shown as the server says.
    #[default]
    None,
    /// The owning client predicts it from its own input.
    Owner,
}

/// Skeletal animation playback for a skinned glTF mesh.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct AnimatorDesc {
    /// Clip to play at start (by name); unset plays the first clip.
    pub clip: Option<String>,
    pub speed: f32,
    pub looping: bool,
    pub playing: bool,
    /// An `*.animgraph.ron` to play instead of a clip, overriding the one the entity's
    /// character names. Left out of a written scene when it is unset, so every scene written
    /// before animation graphs existed keeps its bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<String>,
    /// Take the pose of the nearest ancestor's animator instead of playing clips: each joint
    /// the pose of the ancestor's joint with the same name (the pieces of one rig in separate
    /// models: a first-person weapon and the arms and sleeves on it). Left out of a written scene
    /// when false, as `graph` is when unset.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follow: bool,
}

impl Default for AnimatorDesc {
    fn default() -> Self {
        Self {
            clip: None,
            speed: 1.0,
            looping: true,
            playing: true,
            graph: None,
            follow: false,
        }
    }
}

/// The character an entity is: a `*.character.ron` and the outfit it wears.
///
/// The file is the whole person -- model, materials, ragdoll, sockets, starting morph weights
/// -- so a scene names one path instead of repeating all of it on every entity that is this
/// character. Everything else on the entity still wins: an entity that names a `mesh` draws
/// that mesh, and an entity that names a `material` keeps it on the first primitive.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct CharacterDesc {
    /// The character file, relative to the asset directory.
    pub asset: String,
    /// The `KHR_materials_variants` variant worn, overriding the file's own.
    pub variant: Option<String>,
    /// Whether the character's feet follow the ground under them. Off by default and left out
    /// of a written scene while it is off, so every scene written before it existed keeps its
    /// bytes -- and because it costs a ray per foot per fixed step, which a crowd of extras in
    /// the distance should not be paying.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub foot_placement: bool,
}

/// Where a child entity rides on the skeleton of the entity above it.
///
/// The child's local transform is overwritten every frame with the joint's model-space
/// transform and this offset, after the animation and after a ragdoll has been read back --
/// so a torch in a hand follows the hand whether the hand is animated or falling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct SocketDesc {
    /// A joint of the parent's skeleton, or a socket the parent's character names (whose own
    /// offset then applies before this one).
    pub joint: String,
    /// In the joint's space, metres.
    pub translation: [f32; 3],
    /// A quaternion, `[x, y, z, w]`.
    pub rotation: [f32; 4],
}

impl Default for SocketDesc {
    fn default() -> Self {
        Self {
            joint: String::new(),
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
        }
    }
}

/// A groom of strand hair on an entity that is not a character.
///
/// Hair that belongs to a person is named in that person's `*.character.ron`, because it is
/// part of the person. This is for the rest of it: a wig on a shop dummy, a horse's mane, a
/// pelt on a creature whose skeleton is nothing like a human's. The groom is a `.ackhair`
/// file, the same format a character's hair uses, and everything about how it is shaded and
/// how it moves is optional -- a `hair:` block that names a file and nothing else gets the
/// groom's own colours and the physics the renderer and `ackee_anim` agree on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct HairDesc {
    /// The groom, a `.ackhair` relative to the asset directory.
    #[reflect(asset)]
    pub groom: String,
    /// The joint the groom rides on: one of this entity's own skeleton, or of the entity above
    /// it where this one has no skeleton of its own. `None` roots the groom to the entity's
    /// transform, which is what a wig on a stand wants.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub joint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<HairMaterialDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub physics: Option<HairPhysicsDesc>,
    /// Whether the strands move. False holds the groomed shape, which is what brows, lashes
    /// and a wig behind glass want, and costs nothing per tick.
    #[serde(skip_serializing_if = "is_true")]
    pub simulate: bool,
}

impl Default for HairDesc {
    fn default() -> Self {
        Self {
            groom: String::new(),
            joint: None,
            material: None,
            physics: None,
            simulate: true,
        }
    }
}

/// How a groom is shaded: `ackee_render::HairMaterial`, field for field.
///
/// Written out here rather than reached for, because the scene crate sits below the renderer
/// and a scene file has to be readable by the editor and by the cook without either of them
/// opening a device. The defaults are the renderer's own, so a block that sets one number
/// leaves the other thirteen exactly where the shading model wants them; the rendering
/// chapter's hair section is what each one means.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct HairMaterialDesc {
    /// Linear colour at the scalp and at the tip. `None` takes the groom file's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_colour: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tip_colour: Option<[f32; 3]>,
    /// The cuticle tilt in degrees, which separates the two highlights.
    pub cuticle_tilt: f32,
    /// The width of the primary lobe, in degrees.
    pub longitudinal_roughness: f32,
    /// How far round the fibre the secondary highlight is smeared, 0 to 1.
    pub azimuthal_roughness: f32,
    /// The index of refraction of the fibre; keratin's is 1.55.
    pub ior: f32,
    pub specular: f32,
    /// The multiple-scattering term, and how many fibre widths of hair it assumes the light
    /// came through. A blonde groom lives on these; a black one has almost none of them.
    pub scatter: f32,
    pub scatter_depth: f32,
    /// What the strand widths in the file are multiplied by.
    pub width_scale: f32,
    /// How wide a generated card is, against the guides it stands for.
    pub card_width: f32,
    /// How opaque the groom is to the light in its own shadow.
    pub self_shadow: f32,
    /// The sizes on screen, in pixels, between which strands give way to cards.
    pub lod_cards: f32,
    pub lod_strands: f32,
}

impl Default for HairMaterialDesc {
    /// `ackee_render::HairMaterial`'s defaults. The two are checked against each other by a
    /// test in the engine, because a scene that says nothing must render the same as no scene
    /// block at all.
    fn default() -> Self {
        Self {
            root_colour: None,
            tip_colour: None,
            cuticle_tilt: -7.5,
            longitudinal_roughness: 7.5,
            azimuthal_roughness: 0.3,
            ior: 1.55,
            specular: 1.0,
            scatter: 1.0,
            scatter_depth: 1.4,
            width_scale: 1.0,
            card_width: 1.15,
            self_shadow: 1.6,
            lod_cards: 140.0,
            lod_strands: 260.0,
        }
    }
}

/// How a groom's guides move: `ackee_render::HairPhysics`, field for field, which is in turn
/// `ackee_anim::xpbd::StrandSettings`.
///
/// The same numbers drive the compute simulation and the CPU one, because the two are meant to
/// end up in the same place and a difference here would be the first reason they did not.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct HairPhysicsDesc {
    /// How strongly a strand returns to the shape it was groomed in, 0 to 1: what keeps a bob
    /// a bob.
    pub shape: f32,
    /// The fraction of its velocity a point keeps per second in still air.
    pub damping: f32,
    /// Metres per second squared.
    pub gravity: [f32; 3],
    /// How hard the wind pulls a strand towards its own speed.
    pub wind: f32,
    pub substeps: u32,
    pub iterations: u32,
    /// Kept between a point and a capsule's surface, metres.
    pub collision_margin: f32,
    /// How much sliding a point loses where it touches a capsule, 0 to 1.
    pub friction: f32,
}

impl Default for HairPhysicsDesc {
    fn default() -> Self {
        Self {
            shape: 0.15,
            damping: 0.4,
            gravity: [0.0, -9.81, 0.0],
            wind: 1.0,
            substeps: 2,
            iterations: 4,
            collision_margin: 0.004,
            friction: 0.5,
        }
    }
}

/// Cloth on an entity that is not a character: a flag, a curtain, a banner.
///
/// Cloth that belongs to a person is named in that person's `*.cloth.ron` side-cars, because
/// the garment is part of the outfit and the side-car is what the character bake writes. This
/// is for the rest of it, and it names a *primitive* rather than a file: the paint that says
/// which vertices simulate is already in the model, in glTF's `_CLOTH` attribute, so all a
/// scene has left to say is which of the model's meshes is the cloth and how it behaves.
///
/// A `cloth:` block on a mesh with no paint at all does nothing, as a side-car naming an
/// unpainted mesh does: the attribute is what turns simulation on.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct ClothDesc {
    /// Which primitive of the model is the cloth: `None` is the entity's own mesh (the model's
    /// first primitive) and `Some(i)` is the `i`th primitive after it, which is the same index
    /// the renderer's `MeshParts` are in.
    ///
    /// Not reflected, and so not in the editor's inspector: it is a `usize` because that is
    /// what the renderer's `ClothRenderer::part` is, and `ackee_reflect` has no `usize`. An
    /// index into a model's primitives is not a number a person should be typing anyway; the
    /// editor's cloth tool picks the primitive by name.
    #[reflect(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<usize>,
    /// Whole or not at all: the parameters take their defaults from the struct, so a block
    /// that sets one number gets the renderer's own for the other thirteen, but a block that
    /// differs anywhere is written out in full. Thirteen `Option`s would have let the editor
    /// write `stiffness: Some(0.4)` and nothing else, at the cost of thirteen unwraps between
    /// here and the solver and a second spelling of every default.
    #[serde(skip_serializing_if = "is_default")]
    pub params: ClothParamsDesc,
    /// Whether the cloth moves. False draws the garment skinned, which is what a far level of
    /// detail and a paused cut-scene want, and costs nothing per tick.
    #[serde(skip_serializing_if = "is_true")]
    pub simulate: bool,
    /// How much of the simulation is drawn: 0 is the skinned mesh untouched, 1 is the cloth.
    #[reflect(range(0.0, 1.0))]
    #[serde(skip_serializing_if = "is_one_f32")]
    pub blend: f32,
}

impl Default for ClothDesc {
    fn default() -> Self {
        Self {
            part: None,
            params: ClothParamsDesc::default(),
            simulate: true,
            blend: 1.0,
        }
    }
}

/// What a cloth is made of and how it is stepped: `ackee_render::ClothParams`, field for
/// field, which is in turn `ackee_anim::xpbd::ClothSettings` and its `StepSettings`.
///
/// Written out here rather than reached for, because the scene crate sits below the renderer
/// and a scene file has to be readable by the editor and by the cook without either of them
/// opening a device. The same numbers drive the compute simulation and the CPU one, because
/// the two are meant to end up in the same place and a difference here would be the first
/// reason they did not; an engine test holds the defaults to the renderer's own.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct ClothParamsDesc {
    /// How hard the distance constraints hold their rest length: 0 is rubber, 1 is canvas.
    #[reflect(range(0.0, 1.0))]
    pub stiffness: f32,
    /// Resistance to folding, 0 to 1.
    #[reflect(range(0.0, 1.0))]
    pub bending: f32,
    /// A fully painted vertex may move this far from its skinned position, metres.
    pub max_distance: f32,
    /// How strongly the wind pushes, a multiplier.
    pub wind: f32,
    /// What the gust is drawn from, so two runs blow the same way.
    pub seed: u32,
    /// Metres per second squared.
    pub gravity: [f32; 3],
    /// The fraction of its velocity a particle keeps per second in still air.
    #[reflect(range(0.0, 1.0))]
    pub damping: f32,
    pub substeps: u32,
    pub iterations: u32,
    /// Kept between a particle and a capsule's surface, metres.
    pub collision_margin: f32,
    /// How much of its sliding a particle loses where it touches a capsule, 0 to 1.
    #[reflect(range(0.0, 1.0))]
    pub friction: f32,
    /// Whether particles push each other apart. Off by default: it costs about as much again
    /// as the rest of the solve, and a cape over a body rarely needs it -- a skirt with a slit
    /// does.
    pub self_collision: bool,
    /// How far apart self-collision holds two particles, metres.
    pub self_collision_distance: f32,
    /// How far the entity may move between two fixed ticks before the cloth is put back where
    /// skinning has it rather than dragged there. A door-to-door teleport is metres; a sprint
    /// is centimetres a tick.
    pub teleport_distance: f32,
}

impl Default for ClothParamsDesc {
    /// `ackee_render::ClothParams`'s defaults.
    fn default() -> Self {
        Self {
            stiffness: 0.9,
            bending: 0.2,
            max_distance: 0.15,
            wind: 1.0,
            seed: 0,
            gravity: [0.0, -9.81, 0.0],
            damping: 0.6,
            substeps: 2,
            iterations: 4,
            collision_margin: 0.004,
            friction: 0.5,
            self_collision: false,
            self_collision_distance: 0.01,
            teleport_distance: 0.5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Reflect)]
pub enum BodyKind {
    #[default]
    Dynamic,
    Fixed,
    Kinematic,
}

/// A joint on this entity's body, to the body of `other` (by scene id) or to the world.
///
/// The joint's frame sits at `anchor` in this entity's space, with its X axis along `axis`:
/// revolute joints turn about it, prismatic joints slide along it, and spherical joints twist
/// about it. The other side's frame is where that frame is when the joint is created, unless
/// `other_anchor` places it, so a joint starts at position 0 on every axis. Angles are in
/// degrees and distances in meters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JointDesc {
    /// The scene id of the other entity; none joins the body to the world.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other: Option<u64>,
    pub kind: JointKind,
    pub anchor: [f32; 3],
    /// The anchor in the other entity's space (in world space for world joints).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_anchor: Option<[f32; 3]>,
    pub axis: [f32; 3],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub motors: Vec<JointMotorDesc>,
    /// Linear force in newtons above which the joint breaks (impulse joints only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub break_force: Option<f32>,
    #[serde(skip_serializing_if = "is_default")]
    pub solver: JointSolver,
    /// Whether the two joined bodies still collide with each other.
    #[serde(skip_serializing_if = "is_default")]
    pub collide_connected: bool,
}

impl Default for JointDesc {
    fn default() -> Self {
        Self {
            other: None,
            kind: JointKind::Fixed,
            anchor: [0.0; 3],
            other_anchor: None,
            axis: [1.0, 0.0, 0.0],
            motors: Vec::new(),
            break_force: None,
            solver: JointSolver::Impulse,
            collide_connected: false,
        }
    }
}

/// What a joint allows.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum JointKind {
    /// No relative motion.
    Fixed,
    /// A hinge about `axis`, optionally limited to `[min, max]` degrees.
    Revolute { limits: Option<[f32; 2]> },
    /// A slider along `axis`, optionally limited to `[min, max]` meters.
    Prismatic { limits: Option<[f32; 2]> },
    /// The anchors stay between `min` and `max` meters apart; rotation is free.
    Distance { min: f32, max: f32 },
    /// The anchors stay at most `max` meters apart, like a rope.
    Rope { max: f32 },
    /// A ball joint: swinging up to `swing1` degrees about the frame's Y axis and `swing2` about
    /// Z, and twisting within `twist` degrees about `axis`. Unset limits leave that axis free.
    /// (Cone limits are approximated by the two swing limits.)
    Spherical {
        swing1: Option<f32>,
        swing2: Option<f32>,
        twist: Option<[f32; 2]>,
    },
    /// Every axis set on its own: linear X, Y, Z, then angular X, Y, Z of the joint frame.
    Generic { axes: [AxisMode; 6] },
}

/// One axis of a generic joint.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum AxisMode {
    Locked,
    Free,
    /// `[min, max]`, in meters or degrees.
    Limited([f32; 2]),
}

/// An axis of a joint's frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum JointAxisDesc {
    /// Along the joint's `axis`: the axis prismatic joints slide on.
    #[default]
    LinearX,
    LinearY,
    LinearZ,
    /// About the joint's `axis`: the axis revolute joints turn about.
    AngularX,
    AngularY,
    AngularZ,
}

impl JointAxisDesc {
    pub const ALL: [Self; 6] = [
        Self::LinearX,
        Self::LinearY,
        Self::LinearZ,
        Self::AngularX,
        Self::AngularY,
        Self::AngularZ,
    ];

    pub fn is_angular(self) -> bool {
        matches!(self, Self::AngularX | Self::AngularY | Self::AngularZ)
    }
}

/// A motor driving one axis toward a position and velocity, like a spring and damper:
/// `stiffness * (target_position - position) + damping * (target_velocity - velocity)`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JointMotorDesc {
    pub axis: JointAxisDesc,
    /// Meters or degrees.
    pub target_position: f32,
    /// Meters or degrees per second.
    pub target_velocity: f32,
    pub stiffness: f32,
    pub damping: f32,
    /// Newtons (or newton-meters) the motor may apply; none is unlimited.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_force: Option<f32>,
    /// `Acceleration` scales stiffness and damping by the bodies' masses, so the same values
    /// work for light and heavy bodies; `Force` uses them as they are.
    #[serde(skip_serializing_if = "is_default")]
    pub model: MotorModelDesc,
}

impl Default for JointMotorDesc {
    fn default() -> Self {
        Self {
            axis: JointAxisDesc::AngularX,
            target_position: 0.0,
            target_velocity: 0.0,
            stiffness: 0.0,
            damping: 0.0,
            max_force: None,
            model: MotorModelDesc::Acceleration,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MotorModelDesc {
    #[default]
    Acceleration,
    Force,
}

/// How a joint is solved.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum JointSolver {
    /// Constraint forces between the two bodies: flexible, can form loops, can break.
    #[default]
    Impulse,
    /// Reduced coordinates: exact and stiff for chains, but joints must form a tree and can't
    /// break.
    Multibody,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct RigidBodyDesc {
    #[reflect(label = "Type")]
    pub kind: BodyKind,
    /// Overrides the mass computed from collider density.
    pub mass: Option<f32>,
    pub linear_damping: f32,
    pub angular_damping: f32,
    /// Locks all three rotations (see `lock_rotation` for single axes).
    pub lock_rotations: bool,
    #[reflect(label = "Initial velocity")]
    pub linear_velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
    /// Multiplies gravity for this body: 0 floats, 2 falls twice as hard.
    #[serde(skip_serializing_if = "is_one_f32")]
    #[reflect(step = 0.05)]
    pub gravity_scale: f32,
    /// Continuous collision detection: fast bodies can't tunnel through thin geometry.
    #[serde(skip_serializing_if = "is_default")]
    #[reflect(label = "CCD")]
    pub ccd: bool,
    /// Soft CCD: a cheaper prediction that catches most tunnelling within this many meters
    /// of motion per step (0 is off).
    #[serde(skip_serializing_if = "is_default")]
    #[reflect(label = "Soft CCD distance", step = 0.01)]
    pub soft_ccd: f32,
    /// World-space axes the body can't move along.
    #[serde(skip_serializing_if = "is_default")]
    pub lock_translation: AxisLocks,
    /// World-space axes the body can't rotate about.
    #[serde(skip_serializing_if = "is_default")]
    pub lock_rotation: AxisLocks,
    /// Contacts between bodies of different dominance only push the lower one (-127 to 127).
    #[serde(skip_serializing_if = "is_default")]
    #[reflect(range(-127.0, 127.0))]
    pub dominance: i32,
    /// Whether the body may fall asleep when it comes to rest.
    #[serde(skip_serializing_if = "is_true")]
    pub can_sleep: bool,
    /// Start asleep until something touches or pushes it.
    #[serde(skip_serializing_if = "is_default")]
    #[reflect(label = "Start asleep")]
    pub start_asleep: bool,
}

/// One flag per axis.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct AxisLocks {
    pub x: bool,
    pub y: bool,
    pub z: bool,
}

impl AxisLocks {
    pub fn any(self) -> bool {
        self.x || self.y || self.z
    }
}

fn is_true(value: &bool) -> bool {
    *value
}

impl Default for RigidBodyDesc {
    fn default() -> Self {
        Self {
            kind: BodyKind::Dynamic,
            mass: None,
            linear_damping: 0.0,
            angular_damping: 0.05,
            lock_rotations: false,
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            gravity_scale: 1.0,
            ccd: false,
            soft_ccd: 0.0,
            lock_translation: AxisLocks::default(),
            lock_rotation: AxisLocks::default(),
            dominance: 0,
            can_sleep: true,
            start_asleep: false,
        }
    }
}

/// A collision shape, centered on the entity. Primitive sizes are absolute (the transform's
/// scale doesn't change them); mesh shapes use the mesh scaled by the entity's world scale.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ShapeDesc {
    Cuboid {
        half_extents: [f32; 3],
    },
    Ball {
        radius: f32,
    },
    /// Along Y.
    Capsule {
        half_height: f32,
        radius: f32,
    },
    /// Along Y.
    Cylinder {
        half_height: f32,
        radius: f32,
    },
    /// Along Y, with its base at `-half_height` and its tip at `half_height`.
    Cone {
        half_height: f32,
        radius: f32,
    },
    /// A box with rounded edges: `border_radius` is added around `half_extents`.
    RoundCuboid {
        half_extents: [f32; 3],
        border_radius: f32,
    },
    /// The convex hull of a glTF file's first primitive (built when the game is cooked, or at
    /// load time from loose files).
    ConvexHull {
        mesh: String,
    },
    /// The triangles of a glTF file's first primitive. Meant for static level geometry: an
    /// entity without a `rigid_body` is fixed.
    TriMesh {
        mesh: String,
    },
    /// A grid of heights on the XZ plane, centered on the entity: `rows` samples along Z and
    /// `columns` along X (at least 2 each), row by row from -Z, each multiplied by `size[1]`.
    /// `size[0]` and `size[2]` are the grid's extent.
    HeightField {
        size: [f32; 3],
        rows: u32,
        columns: u32,
        heights: Vec<f32>,
    },
}

impl ShapeDesc {
    /// The glTF file a mesh shape is built from.
    pub fn mesh(&self) -> Option<&str> {
        match self {
            Self::ConvexHull { mesh } | Self::TriMesh { mesh } => Some(mesh),
            _ => None,
        }
    }
}

/// How the friction or restitution of two touching colliders combine. When the two differ,
/// the one listed later here wins.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CombineRule {
    #[default]
    Average,
    Min,
    Multiply,
    Max,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColliderDesc {
    pub shape: ShapeDesc,
    /// A physics material file (`*.physmat.ron`, relative to the asset directory) whose
    /// friction, restitution, density and combine rules replace the fields below.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    pub friction: f32,
    pub restitution: f32,
    /// Mass per cubic meter. A body's mass is the sum over its colliders, unless the body sets
    /// `mass`.
    pub density: f32,
    #[serde(skip_serializing_if = "is_default")]
    pub friction_combine: CombineRule,
    #[serde(skip_serializing_if = "is_default")]
    pub restitution_combine: CombineRule,
    /// Sensors detect overlaps but don't collide.
    pub sensor: bool,
    /// The collision layer, by name (see `[physics.layers]` in `ackee.toml`). Which layers
    /// collide with each other, and which layers queries hit, is set per project.
    #[serde(skip_serializing_if = "is_default_layer")]
    pub layer: String,
    /// Report a contact force event whenever this collider is pushed harder than this many
    /// newtons in a step.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub force_event_threshold: Option<f32>,
}

/// The layer every collider is on unless it names another.
pub const DEFAULT_LAYER: &str = "default";

fn is_default_layer(layer: &str) -> bool {
    layer == DEFAULT_LAYER
}

impl Default for ColliderDesc {
    fn default() -> Self {
        Self {
            shape: ShapeDesc::Cuboid {
                half_extents: [0.5; 3],
            },
            material: None,
            friction: 0.7,
            restitution: 0.0,
            density: 1.0,
            friction_combine: CombineRule::Average,
            restitution_combine: CombineRule::Average,
            sensor: false,
            layer: DEFAULT_LAYER.to_owned(),
            force_event_threshold: None,
        }
    }
}

impl ColliderDesc {
    /// Takes friction, restitution, density and combine rules from a physics material.
    pub fn apply_material(&mut self, material: &PhysicsMaterialDesc) {
        self.friction = material.friction;
        self.restitution = material.restitution;
        self.density = material.density;
        self.friction_combine = material.friction_combine;
        self.restitution_combine = material.restitution_combine;
    }
}

/// A physics material file (`*.physmat.ron`): how a surface slides, bounces and weighs. Many
/// colliders can share one by naming it in `material`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhysicsMaterialDesc {
    pub friction: f32,
    pub restitution: f32,
    pub density: f32,
    pub friction_combine: CombineRule,
    pub restitution_combine: CombineRule,
}

impl Default for PhysicsMaterialDesc {
    fn default() -> Self {
        let collider = ColliderDesc::default();
        Self {
            friction: collider.friction,
            restitution: collider.restitution,
            density: collider.density,
            friction_combine: CombineRule::Average,
            restitution_combine: CombineRule::Average,
        }
    }
}

impl PhysicsMaterialDesc {
    pub fn load(path: &Path) -> Result<Self, SceneError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| SceneError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        ron::from_str(text).map_err(|e| SceneError::Parse {
            path: path.into(),
            message: e.to_string(),
        })
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("physics materials always serialize")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct CharacterControllerDesc {
    #[reflect(label = "Max slope", range(0.0, 89.0))]
    pub max_slope_degrees: f32,
    pub step_height: f32,
    pub snap_to_ground: f32,
    /// Impulse scale applied to dynamic bodies the character walks into.
    pub push_strength: f32,
}

impl Default for CharacterControllerDesc {
    fn default() -> Self {
        Self {
            max_slope_degrees: 45.0,
            step_height: 0.3,
            snap_to_ground: 0.2,
            push_strength: 1.0,
        }
    }
}

/// A gameplay component and property overrides.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ComponentDesc {
    /// `Type` (resolved against loaded modules) or `module.Type`.
    #[serde(rename = "type")]
    pub type_name: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, PropertyLiteral>,
}

/// A property value as written in a scene; its exact type comes from the component.
///
/// - Numbers, `true`/`false`, and lists of numbers for vectors, colors and matrices.
/// - Strings for text, asset paths and enum values (by name).
/// - Lists for arrays, and maps of field names for structs.
/// - The [`SceneId`](crate::SceneId) number for entity references (0 for none).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PropertyLiteral {
    Bool(bool),
    Number(f64),
    Text(String),
    Vector(Vec<f64>),
    List(Vec<PropertyLiteral>),
    Map(BTreeMap<String, PropertyLiteral>),
}

impl PropertyLiteral {
    /// Converts to a reflected value of the given type. Entity references other than "none"
    /// can't be resolved this way; see [`PropertyLiteral::to_value_resolving`].
    pub fn to_value(&self, ty: &ackee_reflect::TypeDesc) -> Option<ackee_reflect::PropertyValue> {
        self.to_value_resolving(ty, &|_| None)
    }

    /// Converts to a reflected value, turning scene ids into entity bits with `entity_of`.
    /// `None` if the literal doesn't fit the type or a referenced entity doesn't exist.
    pub fn to_value_resolving(
        &self,
        ty: &ackee_reflect::TypeDesc,
        entity_of: &dyn Fn(u64) -> Option<u64>,
    ) -> Option<ackee_reflect::PropertyValue> {
        use ackee_reflect::{PropertyValue as V, TypeDesc as T};
        let floats = |n: usize| -> Option<Vec<f32>> {
            match self {
                Self::Vector(v) if v.len() == n => Some(v.iter().map(|x| *x as f32).collect()),
                _ => None,
            }
        };
        let items = || -> Option<Vec<Self>> {
            match self {
                Self::Vector(v) => Some(v.iter().map(|x| Self::Number(*x)).collect()),
                Self::List(items) => Some(items.clone()),
                _ => None,
            }
        };
        Some(match (ty, self) {
            (T::Bool, Self::Bool(b)) => V::Bool(*b),
            (T::I32, Self::Number(n)) => V::I32(*n as i32),
            (T::I64, Self::Number(n)) => V::I64(*n as i64),
            (T::U32, Self::Number(n)) if *n >= 0.0 => V::U32(*n as u32),
            (T::U64, Self::Number(n)) if *n >= 0.0 => V::U64(*n as u64),
            (T::F32, Self::Number(n)) => V::F32(*n as f32),
            (T::F64, Self::Number(n)) => V::F64(*n),
            (T::Vec2, _) => V::Vec2(floats(2)?.try_into().ok()?),
            (T::Vec3, _) => V::Vec3(floats(3)?.try_into().ok()?),
            (T::Vec4, _) => V::Vec4(floats(4)?.try_into().ok()?),
            (T::Quat, _) => V::Quat(floats(4)?.try_into().ok()?),
            (T::Color, _) => V::Color(floats(4)?.try_into().ok()?),
            (T::Mat4, _) => V::Mat4(floats(16)?.try_into().ok()?),
            (T::String, Self::Text(s)) => V::String(s.clone()),
            (T::Asset, Self::Text(s)) => V::Asset(s.clone()),
            (T::Enum(desc), Self::Text(name)) => V::Enum(desc.value_of(name)?),
            (T::Entity, Self::Number(n)) if *n == 0.0 => V::Entity(0),
            (T::Entity, Self::Number(n)) if *n > 0.0 && n.fract() == 0.0 => {
                V::Entity(entity_of(*n as u64)?)
            }
            (T::Enum(desc), Self::Number(n)) => {
                let value = *n as i32;
                desc.name_of(value)?;
                V::Enum(value)
            }
            (T::Array(element), _) => V::Array(
                items()?
                    .iter()
                    .map(|item| item.to_value_resolving(element, entity_of))
                    .collect::<Option<_>>()?,
            ),
            (T::FixedArray(element, count), _) => {
                let items = items()?;
                if items.len() != *count {
                    return None;
                }
                V::Array(
                    items
                        .iter()
                        .map(|item| item.to_value_resolving(element, entity_of))
                        .collect::<Option<_>>()?,
                )
            }
            // Fields the struct no longer has are skipped, so scenes survive field removals.
            (T::Struct(desc), Self::Map(entries)) => V::Struct(
                desc.fields
                    .iter()
                    .filter_map(|field| {
                        let literal = entries.get(&field.name)?;
                        Some(
                            literal
                                .to_value_resolving(&field.ty, entity_of)
                                .map(|v| (field.name.clone(), v)),
                        )
                    })
                    .collect::<Option<_>>()?,
            ),
            _ => return None,
        })
    }

    /// The scene form of a value of type `ty`, or `None` for values scenes can't store.
    /// Entity references other than "none" need [`PropertyLiteral::from_value_resolving`].
    pub fn from_value(
        value: &ackee_reflect::PropertyValue,
        ty: &ackee_reflect::TypeDesc,
    ) -> Option<Self> {
        Self::from_value_resolving(value, ty, &|_| None)
    }

    /// The scene form of a value, turning entity bits into scene ids with `id_of`. `None`
    /// if the value can't be stored, including references to entities without an id.
    pub fn from_value_resolving(
        value: &ackee_reflect::PropertyValue,
        ty: &ackee_reflect::TypeDesc,
        id_of: &dyn Fn(u64) -> Option<u64>,
    ) -> Option<Self> {
        use ackee_reflect::{PropertyValue as V, TypeDesc as T};
        let floats = |v: &[f32]| Self::Vector(v.iter().map(|x| f64::from(*x)).collect());
        Some(match (value, ty) {
            (V::Bool(b), _) => Self::Bool(*b),
            (V::I32(v), _) => Self::Number(f64::from(*v)),
            (V::I64(v), _) => Self::Number(*v as f64),
            (V::U32(v), _) => Self::Number(f64::from(*v)),
            (V::U64(v), _) => Self::Number(*v as f64),
            (V::F32(v), _) => Self::Number(f64::from(*v)),
            (V::F64(v), _) => Self::Number(*v),
            (V::Vec2(v), _) => floats(v),
            (V::Vec3(v), _) => floats(v),
            (V::Vec4(v) | V::Quat(v) | V::Color(v), _) => floats(v),
            (V::Mat4(v), _) => floats(v),
            (V::String(s) | V::Asset(s), _) => Self::Text(s.clone()),
            (V::Enum(v), T::Enum(desc)) => Self::Text(desc.name_of(*v)?.to_owned()),
            (V::Enum(v), _) => Self::Number(f64::from(*v)),
            (V::Entity(0), _) => Self::Number(0.0),
            (V::Entity(bits), _) => Self::Number(id_of(*bits)? as f64),
            (V::Array(items), T::Array(element) | T::FixedArray(element, _)) => {
                let literals = items
                    .iter()
                    .map(|item| Self::from_value_resolving(item, element, id_of))
                    .collect::<Option<Vec<_>>>()?;
                if literals.iter().all(|l| matches!(l, Self::Number(_))) && !literals.is_empty() {
                    Self::Vector(
                        literals
                            .iter()
                            .map(|l| match l {
                                Self::Number(n) => *n,
                                _ => unreachable!("checked above"),
                            })
                            .collect(),
                    )
                } else {
                    Self::List(literals)
                }
            }
            (V::Struct(fields), T::Struct(desc)) => Self::Map(
                fields
                    .iter()
                    .filter_map(|(name, v)| {
                        let field = desc.fields.iter().find(|f| &f.name == name)?;
                        Some((
                            name.clone(),
                            Self::from_value_resolving(v, &field.ty, id_of)?,
                        ))
                    })
                    .collect(),
            ),
            (V::Array(_) | V::Struct(_), _) => return None,
        })
    }

    /// Rewrites the scene ids of entity references in a literal of type `ty` (for copies of
    /// entities that refer to each other). "None" (0) stays.
    pub fn map_entity_ids(&mut self, ty: &ackee_reflect::TypeDesc, f: &mut dyn FnMut(u64) -> u64) {
        use ackee_reflect::TypeDesc as T;
        match (ty, self) {
            (T::Entity, Self::Number(n)) => map_id(n, f),
            (T::Array(element) | T::FixedArray(element, _), Self::Vector(items))
                if matches!(**element, T::Entity) =>
            {
                for n in items {
                    map_id(n, f);
                }
            }
            (T::Array(element) | T::FixedArray(element, _), Self::List(items)) => {
                for item in items {
                    item.map_entity_ids(element, f);
                }
            }
            (T::Struct(desc), Self::Map(entries)) => {
                for field in &desc.fields {
                    if let Some(entry) = entries.get_mut(&field.name) {
                        entry.map_entity_ids(&field.ty, f);
                    }
                }
            }
            _ => {}
        }
    }
}

fn map_id(n: &mut f64, f: &mut dyn FnMut(u64) -> u64) {
    if *n > 0.0 && n.fract() == 0.0 {
        *n = f(*n as u64) as f64;
    }
}

#[derive(Debug)]
pub enum SceneError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Parse {
        path: PathBuf,
        message: String,
    },
    Write {
        path: PathBuf,
        message: String,
    },
    PrefabCycle(PathBuf),
}

impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "cannot read `{}`: {source}", path.display()),
            Self::Parse { path, message } => {
                write!(f, "invalid scene file `{}`: {message}", path.display())
            }
            Self::Write { path, message } => {
                write!(f, "cannot write `{}`: {message}", path.display())
            }
            Self::PrefabCycle(path) => write!(f, "prefab `{}` includes itself", path.display()),
        }
    }
}

impl std::error::Error for SceneError {}

impl SceneFile {
    pub fn load(path: &Path) -> Result<Self, SceneError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| SceneError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        ron::from_str(text).map_err(|e| SceneError::Parse {
            path: path.into(),
            message: e.to_string(),
        })
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new()
            .depth_limit(6)
            .struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("scene data always serializes")
    }

    /// Writes the scene, through a temporary file renamed over `path`, so a crash while
    /// writing leaves the old file whole. Save slots go through [`crate::save_slot`], which
    /// adds a backup, a version and a checksum.
    pub fn save(&self, path: &Path) -> Result<(), SceneError> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let error = |e: std::io::Error| SceneError::Write {
            path: path.into(),
            message: e.to_string(),
        };
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(".tmp");
        let temp = path.with_file_name(name);
        {
            use std::io::Write;
            let mut file = std::fs::File::create(&temp).map_err(error)?;
            file.write_all(self.to_ron().as_bytes()).map_err(error)?;
            file.sync_all().map_err(error)?;
        }
        std::fs::rename(&temp, path).map_err(error)
    }

    /// Replaces every `prefab` reference with the merged prefab contents, so the result
    /// needs no further file access.
    pub fn resolve_prefabs(&self, base_dir: &Path) -> Result<Self, SceneError> {
        self.resolve(base_dir, None)
    }

    /// [`Self::resolve_prefabs`], keeping each prefab file it parses in `cache` and parsing it
    /// again only once the file changes: what a game spawning the same prefab hundreds of times
    /// wants, rather than a read and a parse of the file for every one.
    pub fn resolve_prefabs_cached(
        &self,
        base_dir: &Path,
        cache: &mut PrefabCache,
    ) -> Result<Self, SceneError> {
        self.resolve(base_dir, Some(cache))
    }

    fn resolve(
        &self,
        base_dir: &Path,
        mut cache: Option<&mut PrefabCache>,
    ) -> Result<Self, SceneError> {
        let entities = self
            .entities
            .iter()
            .map(|entity| resolve_entity(entity, base_dir, &mut Vec::new(), cache.as_deref_mut()))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            entities,
            added_scenes: self.added_scenes.clone(),
            ..self.clone_settings()
        })
    }

    /// One more than the largest authored id in the scene (1 for a scene without ids).
    pub fn next_authored_id(&self) -> u64 {
        let mut next = 1;
        for entity in &self.entities {
            entity.visit(&mut |e| {
                if let Some(id) = e.id.filter(|&id| id < crate::ids::RUNTIME_IDS_START) {
                    next = next.max(id + 1);
                }
            });
        }
        next
    }

    /// Gives every entity without an id (or with a duplicate one) a fresh authored id.
    /// Returns whether anything changed.
    pub fn assign_missing_ids(&mut self) -> bool {
        let mut next = self.next_authored_id();
        let mut seen = std::collections::HashSet::new();
        let mut changed = false;
        for entity in &mut self.entities {
            entity.visit_mut(&mut |e| {
                if e.id.is_none_or(|id| id == 0 || !seen.insert(id)) {
                    e.id = Some(next);
                    seen.insert(next);
                    next += 1;
                    changed = true;
                }
            });
        }
        changed
    }

    /// The scene without entities: environment and globals.
    pub fn clone_settings(&self) -> Self {
        Self {
            environment: self.environment.clone(),
            globals: self.globals.clone(),
            entities: Vec::new(),
            added_scenes: Vec::new(),
            sub_levels: self.sub_levels.clone(),
            world_origin: self.world_origin,
            resources: self.resources.clone(),
        }
    }
}

/// Files parsed once and kept, each with the [`ackee_vfs::Stamp`] of the file it was parsed
/// from: a file asked for again is parsed again only once its stamp has changed (edited on the
/// disk, or a mount added or taken away), so hot reload still sees every edit. A file with no
/// stamp is parsed every time and not kept.
#[derive(Debug, Clone)]
pub struct ParsedFiles<T> {
    files: std::collections::HashMap<PathBuf, (ackee_vfs::Stamp, T)>,
}

impl<T> Default for ParsedFiles<T> {
    fn default() -> Self {
        Self {
            files: std::collections::HashMap::new(),
        }
    }
}

impl<T: Clone> ParsedFiles<T> {
    /// What `parse` makes of `path`: the kept copy while the file is unchanged, else parsed
    /// now (and kept, if the file has a stamp and parses).
    pub fn get_or_parse<E>(
        &mut self,
        path: &Path,
        parse: impl FnOnce(&Path) -> Result<T, E>,
    ) -> Result<T, E> {
        let Some(stamp) = ackee_vfs::stamp(path) else {
            self.files.remove(path);
            return parse(path);
        };
        if let Some((kept, value)) = self.files.get(path)
            && *kept == stamp
        {
            return Ok(value.clone());
        }
        let value = parse(path)?;
        self.files
            .insert(path.to_path_buf(), (stamp, value.clone()));
        Ok(value)
    }

    /// How many files are kept.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Lets every kept file go.
    pub fn clear(&mut self) {
        self.files.clear();
    }
}

/// Prefab files as parsed, before their own prefab references are resolved (a nested prefab
/// is kept as a file of its own, so an edit to any of them is seen): see
/// [`SceneFile::resolve_prefabs_cached`].
pub type PrefabCache = ParsedFiles<EntityDesc>;

/// Reads and parses the prefab file at `path`.
fn parse_prefab(path: &Path) -> Result<EntityDesc, SceneError> {
    let text = ackee_vfs::read_to_string(path).map_err(|source| SceneError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    ron::from_str(&text).map_err(|e| SceneError::Parse {
        path: path.to_path_buf(),
        message: e.to_string(),
    })
}

fn resolve_entity(
    entity: &EntityDesc,
    base_dir: &Path,
    stack: &mut Vec<PathBuf>,
    mut cache: Option<&mut PrefabCache>,
) -> Result<EntityDesc, SceneError> {
    let mut resolved = match &entity.prefab {
        None => entity.clone(),
        Some(prefab) => {
            let path = base_dir.join(prefab);
            if stack.contains(&path) {
                return Err(SceneError::PrefabCycle(path));
            }
            let template = match cache.as_deref_mut() {
                Some(cache) => cache.get_or_parse(&path, parse_prefab)?,
                None => parse_prefab(&path)?,
            };
            stack.push(path.clone());
            let template = resolve_entity(&template, base_dir, stack, cache.as_deref_mut())?;
            stack.pop();
            merge_prefab(template, entity)
        }
    };
    resolved.children = resolved
        .children
        .iter()
        .map(|child| resolve_entity(child, base_dir, stack, cache.as_deref_mut()))
        .collect::<Result<_, _>>()?;
    Ok(resolved)
}

/// Applies an instance on top of a prefab template.
///
/// - `name` and every optional section (mesh, material, camera, lights, physics, character,
///   socket, ragdoll, replication and the rest): the instance wins when set.
/// - Transform: the instance's placement, with scales multiplied.
/// - Components: the template's, with the instance's property overrides merged by type;
///   component types only on the instance are appended.
/// - Children: the template's, followed by the instance's.
///
/// Ids come from the instance only: a template's ids would repeat in every instance, so
/// template entities get runtime ids when spawned.
pub fn merge_prefab(template: EntityDesc, instance: &EntityDesc) -> EntityDesc {
    let mut merged = template;
    merged.visit_mut(&mut |e| e.id = None);
    merged.id = instance.id;
    merged.prefab = None;
    if instance.name.is_some() {
        merged.name.clone_from(&instance.name);
    }
    let prefab_scale = merged.transform.scale;
    merged.transform = instance.transform;
    merged.transform.scale = std::array::from_fn(|i| instance.transform.scale[i] * prefab_scale[i]);
    // The list below is also a pattern naming every field of `EntityDesc`, so a section added
    // to the format and not to the list fails to compile rather than dropping every instance's
    // override of it (seven sections once were dropped that way).
    macro_rules! take {
        ($($field:ident),*) => {
            let EntityDesc {
                id: _,
                name: _,
                prefab: _,
                transform: _,
                components: _,
                children: _,
                level: _,
                $($field),*
            } = instance;
            $( if $field.is_some() { merged.$field.clone_from($field); } )*
        };
    }
    take!(
        mesh,
        material,
        camera,
        directional_light,
        point_light,
        spot_light,
        rect_light,
        disc_light,
        light_probes,
        reflection_probe,
        planar_reflection,
        render_volume,
        sky_atmosphere,
        fog_volume,
        smoke_volume,
        decal,
        terrain,
        streaming_source,
        rigid_body,
        collider,
        joint,
        character_controller,
        sprite,
        camera_2d,
        particles,
        effect,
        trail,
        property_animation,
        animator,
        character,
        socket,
        hair,
        cloth,
        ragdoll,
        replicated,
        wind_zone,
        nav_link,
        nav_area,
        reverb_zone,
        streaming_volume,
        blackboard,
        behaviour,
        perception,
        perceivable,
        vehicle,
        water_body,
        buoyancy,
        swimmer,
        weather_volume,
        storm_cell,
        wind_motor,
        tags,
        attributes,
        smart_object,
        state_machine,
        abilities,
        camera_rig,
        cine_camera,
        pawn,
        room,
        portal,
        tilemap,
        physics_2d,
        light_2d,
        skeleton_2d,
        world_canvas,
        destructible,
        soft_body,
        lens_flare,
        vat_crowd,
        impostor,
        blockout,
        spline,
        vertex_paint,
        procedural,
        world_partition,
        grid_layer,
        data_layer,
        painted_foliage,
        foliage_volume
    );
    for component in &instance.components {
        match merged
            .components
            .iter_mut()
            .find(|c| c.type_name == component.type_name)
        {
            Some(existing) => existing.properties.extend(component.properties.clone()),
            None => merged.components.push(component.clone()),
        }
    }
    merged.children.extend(instance.children.iter().cloned());
    merged
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_smoke_volume_reads_with_defaults_for_what_it_leaves_out() {
        let entity: super::EntityDesc = ron::from_str(
            "(name: Some(\"smoke\"), smoke_volume: Some((radius: 6.0, blocks_thermal: false)))",
        )
        .unwrap();
        let smoke = entity.smoke_volume.unwrap();
        assert_eq!(smoke.radius, 6.0);
        assert!(!smoke.blocks_thermal);
        let defaults = super::SmokeVolumeDesc::default();
        assert_eq!(
            super::SmokeVolumeDesc {
                radius: 6.0,
                blocks_thermal: false,
                ..defaults
            },
            smoke
        );
        assert!(defaults.lifetime > defaults.fade && defaults.despawn_when_done);
        // An instance's smoke overrides its prefab's.
        let merged = super::merge_prefab(super::EntityDesc::default(), &entity);
        assert_eq!(merged.smoke_volume, Some(smoke));
        // And an entity without one writes nothing for it.
        let text = ron::to_string(&super::EntityDesc::default()).unwrap();
        assert!(!text.contains("smoke_volume"), "{text}");
    }

    #[test]
    fn a_flipbook_plays_its_frames_once_over_life_or_loops_at_its_rate() {
        let once = FlipbookDesc {
            columns: 4,
            rows: 2,
            frames: 6,
            fps: 0.0,
            blend: false,
        };
        assert_eq!(once.frame_count(), 6);
        assert_eq!(once.frame(0.0, 0.0), 0.0);
        assert_eq!(once.frame(0.0, 0.5), 3.0);
        assert_eq!(
            once.frame(0.0, 1.0),
            5.0,
            "the last frame at death, not past it"
        );
        assert_eq!(once.sheet(), [4.0 * 256.0 + 2.0, 6.0]);
        let looping = FlipbookDesc {
            fps: 10.0,
            blend: true,
            frames: 0,
            ..once
        };
        assert_eq!(looping.frame_count(), 8);
        assert!(
            (looping.frame(0.95, 0.0) - 1.5).abs() < 1e-5,
            "9.5 frames in wraps to 1.5"
        );
        assert_eq!(looping.sheet()[1], -8.0, "negative when it loops");
        let too_many = FlipbookDesc { frames: 99, ..once };
        assert_eq!(too_many.frame_count(), 8);
    }
    use super::*;

    /// `follow` is read where it is written and left out where it is false, so scenes written
    /// before it keep their bytes.
    #[test]
    fn an_animator_that_follows_is_written_only_when_it_does() {
        let scene = SceneFile::parse(
            "(entities: [(animator: Some((follow: true))), (animator: Some((clip: Some(\"Idle\"))))])",
            std::path::Path::new("pieces.ron"),
        )
        .unwrap();
        let animators: Vec<&AnimatorDesc> = scene
            .entities
            .iter()
            .filter_map(|e| e.animator.as_ref())
            .collect();
        assert!(animators[0].follow);
        assert!(!animators[1].follow);
        assert_eq!(animators[0].speed, 1.0, "the rest at their defaults");
        let written = scene.to_ron();
        assert_eq!(written.matches("follow").count(), 1, "{written}");
    }

    /// The editor's environment panel is drawn from this description rather than written out
    /// by hand, which is how `tonemapping` and `seed` came to be in the scene format for
    /// years and in the panel never. Anything reflected here is editable there.
    ///
    /// Two fields are deliberately not: `exposure_mode` is an enum carrying a struct and
    /// `parameters` is a map, and the derive reflects neither. The panel draws the first with
    /// its own combo, and volume profiles are where the second is edited. A field added to
    /// `EnvironmentDesc` fails this test, which is the point -- decide which of the two it is.
    #[test]
    fn the_environment_panel_cannot_fall_behind_the_format() {
        use ackee_reflect::{PropertyType, TypeDesc};

        let TypeDesc::Struct(desc) = EnvironmentDesc::type_desc() else {
            panic!("a struct");
        };
        let reflected: Vec<&str> = desc.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            reflected,
            [
                "skybox",
                "sky_intensity",
                "image_sky_weight",
                "star_catalogue",
                "exposure",
                "bloom_threshold",
                "bloom_intensity",
                "gravity",
                "tonemapping",
                "ambient_occlusion",
                "anti_aliasing",
                "upscaler_quality",
                "sharpness",
                "dynamic_gi",
                "reflections",
                "virtual_geometry",
                "grading",
                "depth_of_field",
                "motion_blur",
                "shadows",
                "fog",
                "toon",
                "outline",
                "hair",
                "cloth",
                "wind",
                "weather",
                "volumetric_clouds",
                "seed",
            ],
        );

        // And the metadata the panel draws with, which is on the fields rather than in it.
        let field = |name: &str| {
            desc.fields
                .iter()
                .find(|f| f.name == name)
                .unwrap_or_else(|| panic!("{name}"))
                .clone()
        };
        assert_eq!(field("sky_intensity").meta.range, Some((0.0, 4.0)));
        assert_eq!(
            field("skybox").ty,
            TypeDesc::Asset,
            "an empty path is how the asset widget says none, so the option folds away",
        );
        assert_eq!(
            field("ambient_occlusion").meta.hint.as_deref(),
            Some("optional"),
            "but a section that is there or not keeps its checkbox",
        );
        assert!(
            field("tonemapping").meta.tooltip.is_some(),
            "the doc comment is the tooltip",
        );
        assert_eq!(field("fog").ty.kind(), PropertyType::Struct);
    }

    /// `reflections: true` is what every scene written before Phase 16 says, and it has to go
    /// on meaning what it meant: reflections, at the defaults.
    #[test]
    fn the_old_reflections_flag_still_reads() {
        let on: EnvironmentDesc = ron::from_str("(reflections: true)").unwrap();
        assert_eq!(on.reflections, Some(ReflectionsDesc::default()));
        let off: EnvironmentDesc = ron::from_str("(reflections: false)").unwrap();
        assert_eq!(off.reflections, None, "and `false` still means off");
        let absent: EnvironmentDesc = ron::from_str("()").unwrap();
        assert_eq!(absent.reflections, None);

        let settings: EnvironmentDesc =
            ron::from_str("(reflections: (mode: RayTraced, distance: 80.0))").unwrap();
        let settings = settings.reflections.expect("the field was given");
        assert_eq!(settings.mode, ReflectionModeDesc::RayTraced);
        assert_eq!(settings.distance, 80.0);
        assert_eq!(
            settings.max_roughness,
            ReflectionsDesc::default().max_roughness,
            "what the file leaves out keeps its default"
        );

        // And what the editor writes back — an `Option`, as serde spells one — reads as itself.
        let environment = EnvironmentDesc {
            reflections: Some(settings),
            ..Default::default()
        };
        let written = ron::to_string(&environment).unwrap();
        let again: EnvironmentDesc = ron::from_str(&written).unwrap();
        assert_eq!(again.reflections, Some(settings));
    }

    /// And the sample the phase was written for asks for the traced path by name.
    #[test]
    fn the_showroom_asks_for_reflections() {
        let level = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../samples/showroom_assets/level.ron");
        let text = std::fs::read_to_string(&level).expect("the showroom's level");
        let scene: SceneFile = ron::from_str(&text).expect("the showroom's level parses");
        let reflections = scene
            .environment
            .reflections
            .expect("a showroom without reflections is a room");
        assert_eq!(reflections.mode, ReflectionModeDesc::Auto);
        assert_eq!(reflections.resolution, ReflectionResolutionDesc::Half);
        assert_eq!(reflections.distance, 60.0);
    }

    #[test]
    fn joints_parse_with_defaults() {
        let entity: EntityDesc = ron::from_str(
            r#"(children: [
                (joint: Some((other: Some(7), kind: Revolute(limits: Some((-30.0, 45.0))), axis: (0.0, 0.0, 1.0),
                    motors: [(axis: AngularX, target_velocity: 90.0, damping: 2.0, max_force: Some(50.0))]))),
                (joint: Some((kind: Rope(max: 2.0), anchor: (0.0, 0.5, 0.0), other_anchor: Some((0.0, 4.0, 0.0)), break_force: Some(500.0)))),
                (joint: Some((kind: Spherical(swing1: Some(30.0), swing2: None, twist: Some((-10.0, 10.0))), solver: Multibody))),
                (joint: Some((kind: Generic(axes: (Locked, Limited((-0.5, 0.5)), Locked, Free, Locked, Locked))))),
            ])"#,
        )
        .unwrap();
        let joints: Vec<&JointDesc> = entity
            .children
            .iter()
            .map(|c| c.joint.as_ref().unwrap())
            .collect();
        assert_eq!(joints[0].other, Some(7));
        assert_eq!(joints[0].motors[0].target_velocity, 90.0);
        assert_eq!(joints[0].motors[0].model, MotorModelDesc::Acceleration);
        assert_eq!(joints[1].other, None);
        assert_eq!(joints[1].axis, [1.0, 0.0, 0.0]);
        assert_eq!(joints[2].solver, JointSolver::Multibody);
        assert_eq!(
            joints[3].kind,
            JointKind::Generic {
                axes: [
                    AxisMode::Locked,
                    AxisMode::Limited([-0.5, 0.5]),
                    AxisMode::Locked,
                    AxisMode::Free,
                    AxisMode::Locked,
                    AxisMode::Locked,
                ]
            }
        );
        let text = ron::to_string(&entity).unwrap();
        assert_eq!(ron::from_str::<EntityDesc>(&text).unwrap(), entity);
        assert!(JointAxisDesc::AngularY.is_angular() && !JointAxisDesc::LinearZ.is_angular());
    }

    #[test]
    fn collider_shapes_and_physics_materials_parse() {
        let entity: EntityDesc = ron::from_str(
            r#"(children: [
                (collider: Some((shape: Cylinder(half_height: 1.0, radius: 0.5)))),
                (collider: Some((shape: Cone(half_height: 0.5, radius: 0.25)))),
                (collider: Some((shape: RoundCuboid(half_extents: (1.0, 0.5, 1.0), border_radius: 0.1)))),
                (collider: Some((shape: ConvexHull(mesh: "models/rock.gltf"), material: Some("ice.physmat.ron")))),
                (collider: Some((shape: TriMesh(mesh: "models/level.gltf"), restitution_combine: Max))),
                (collider: Some((shape: HeightField(size: (10.0, 2.0, 10.0), rows: 2, columns: 2, heights: [0.0, 1.0, 0.5, 0.0])))),
            ])"#,
        )
        .unwrap();
        let shapes: Vec<&ShapeDesc> = entity
            .children
            .iter()
            .map(|c| &c.collider.as_ref().unwrap().shape)
            .collect();
        assert_eq!(shapes[3].mesh(), Some("models/rock.gltf"));
        assert_eq!(shapes[4].mesh(), Some("models/level.gltf"));
        assert_eq!(shapes[0].mesh(), None);
        let trimesh = entity.children[4].collider.as_ref().unwrap();
        assert_eq!(trimesh.restitution_combine, CombineRule::Max);
        assert_eq!(trimesh.friction_combine, CombineRule::Average);

        let path = Path::new("ice.physmat.ron");
        let ice =
            PhysicsMaterialDesc::parse("(friction: 0.02, friction_combine: Min)", path).unwrap();
        assert_eq!(ice.friction, 0.02);
        assert_eq!(ice.density, 1.0);
        assert_eq!(
            PhysicsMaterialDesc::parse(&ice.to_ron(), path).unwrap(),
            ice
        );
        let mut collider = ColliderDesc::default();
        collider.apply_material(&ice);
        assert_eq!(
            (collider.friction, collider.friction_combine),
            (0.02, CombineRule::Min)
        );
        assert!(PhysicsMaterialDesc::parse(r#"(friction: "slippery")"#, path).is_err());
    }

    #[test]
    fn material_files_parse_and_save_only_what_differs() {
        let path = Path::new("glass.material.ron");
        let glass = MaterialDesc::parse(
            "(template: Transparent, base_color: (0.6, 0.8, 1.0, 0.3), roughness: 0.05, double_sided: true)",
            path,
        )
        .unwrap();
        assert_eq!(glass.template, MaterialTemplate::Transparent);
        assert!(glass.double_sided);
        assert_eq!((glass.alpha_cutoff, glass.normal_scale), (0.5, 1.0));
        let text = glass.to_ron();
        assert!(
            !text.contains("alpha_cutoff") && !text.contains("asset"),
            "{text}"
        );
        assert_eq!(MaterialDesc::parse(&text, path).unwrap(), glass);

        let error = MaterialDesc::parse("(asset: Some(\"other.material.ron\"))", path).unwrap_err();
        assert!(
            error.to_string().contains("another material file"),
            "{error}"
        );
        let default = MaterialDesc::default().to_ron();
        assert!(!default.contains("template"), "{default}");
    }

    /// A surface with depth in it: the renderer has had a height map slot and a detail normal
    /// slot since 19l, and until a material file could name one, nothing but a test could fill
    /// them. The maps have to reach `texture_files`, because that is the list `ackee package`
    /// walks -- a texture the cooker never hears about is a texture the game ships without.
    #[test]
    fn a_material_can_name_a_height_map_and_a_detail_normal() {
        let path = Path::new("brick.material.ron");
        let brick = MaterialDesc::parse(
            r#"(
                texture: Some("brick/albedo.png"),
                normal_map: Some("brick/normal.png"),
                height_map: Some("brick/height.png"),
                height_scale: 0.04,
                detail_normal_map: Some("brick/grain.png"),
                detail_scale: 16.0,
                detail_strength: 0.6,
            )"#,
            path,
        )
        .unwrap();
        assert_eq!(brick.height_scale, 0.04);
        assert_eq!(
            brick.texture_files()[5..7],
            [Some("brick/height.png"), Some("brick/grain.png")],
        );
        assert_eq!(MaterialDesc::parse(&brick.to_ron(), path).unwrap(), brick);

        // And a material that says nothing about either writes nothing about either, so every
        // material file written before this still round-trips to itself.
        let plain = MaterialDesc::parse("(roughness: 0.9)", path).unwrap();
        let text = plain.to_ron();
        assert!(
            !text.contains("height") && !text.contains("detail"),
            "{text}",
        );
        assert_eq!(plain.texture_files()[5..7], [None, None]);
        assert_eq!(
            (
                plain.height_scale,
                plain.detail_scale,
                plain.detail_strength
            ),
            (0.05, 8.0, 0.0),
            "the renderer's own defaults, and a detail normal off until it is asked for",
        );
    }

    /// A view model and a surface that casts no shadow: both flags read back, survive a trip
    /// to disk, and a material that says neither writes neither -- so every material written
    /// before they existed still round-trips to its own text.
    #[test]
    fn a_material_can_be_a_view_model_and_turn_its_shadow_off() {
        let path = Path::new("gun.material.ron");
        let gun = MaterialDesc::parse(
            "(view_model: true, cast_shadows: Some(false), metallic: 1.0, roughness: 1.0)",
            path,
        )
        .unwrap();
        assert!(gun.view_model);
        assert_eq!(gun.cast_shadows, Some(false));
        let text = gun.to_ron();
        assert!(
            text.contains("view_model: true") && text.contains("cast_shadows: Some(false)"),
            "{text}"
        );
        assert_eq!(MaterialDesc::parse(&text, path).unwrap(), gun);

        let lamp = MaterialDesc::parse("(cast_shadows: Some(true))", path).unwrap();
        assert_eq!(lamp.cast_shadows, Some(true));
        assert!(!lamp.view_model);
        assert_eq!(MaterialDesc::parse(&lamp.to_ron(), path).unwrap(), lamp);

        let plain = MaterialDesc::parse("(roughness: 0.9)", path).unwrap();
        assert_eq!((plain.cast_shadows, plain.view_model), (None, false));
        let text = plain.to_ron();
        assert!(
            !text.contains("view_model") && !text.contains("cast_shadows"),
            "{text}"
        );

        // And inline, on an entity in a scene.
        let scene = SceneFile::parse(
            r#"(entities: [(name: Some("Gun"), material: Some((view_model: true)))])"#,
            Path::new("level.ron"),
        )
        .unwrap();
        let material = scene.entities[0].material.as_ref().expect("a material");
        assert!(material.view_model);
        assert_eq!(material.cast_shadows, None);
        assert_eq!(
            SceneFile::parse(&scene.to_ron(), Path::new("level.ron")).unwrap(),
            scene
        );
    }

    /// A face is five materials, and all five have to survive the trip to disk and back with
    /// every number they were written with.
    #[test]
    fn a_face_material_round_trips_through_its_file() {
        let path = Path::new("face.material.ron");
        let skin = MaterialDesc::parse(
            r#"(
                template: Skin,
                base_color: (0.78, 0.6, 0.52, 1.0),
                roughness: 0.42,
                diffusion: Some("materials/skin.diffusion.ron"),
                skin: Some((
                    micro_strength: 0.6,
                    fuzz: 0.2,
                    region_roughness: (0.75, 1.0, 1.15, 1.0),
                    wrinkles: [
                        (map: 0, morph: "browInnerUp"),
                        (map: 1, morph: "noseSneerLeft", gain: 1.2),
                    ],
                )),
                region_map: Some("face/regions.png"),
                micro_map: Some("face/pores.png"),
                wrinkle_map: Some("face/wrinkles.png"),
            )"#,
            path,
        )
        .unwrap();
        let params = skin.skin.as_ref().unwrap();
        assert_eq!(params.micro_strength, 0.6);
        // Everything the file left out is the renderer's own default, not zero.
        assert_eq!((params.lobe_ratio, params.lobe_mix), (2.5, 0.15));
        assert_eq!(params.micro_tiling, 24.0);
        assert_eq!(params.wrinkle_strength, 1.0);
        // And a drive that says nothing about gain drives at one.
        assert_eq!(params.wrinkles[0].gain, 1.0);
        assert_eq!(params.wrinkles[1].morph, "noseSneerLeft");
        assert_eq!(
            skin.texture_files()[7..],
            [
                Some("face/regions.png"),
                Some("face/pores.png"),
                Some("face/wrinkles.png")
            ]
        );
        assert_eq!(MaterialDesc::parse(&skin.to_ron(), path).unwrap(), skin);

        let eye = MaterialDesc::parse(
            r#"(
                template: Eye,
                texture: Some("face/sclera.png"),
                region_map: Some("face/iris.png"),
                eye: Some((iris_radius: 0.28, veins: 0.4, pupil_override: Some(0.3))),
            )"#,
            path,
        )
        .unwrap();
        let params = eye.eye.as_ref().unwrap();
        assert_eq!((params.iris_radius, params.veins), (0.28, 0.4));
        assert_eq!(params.pupil_override, Some(0.3));
        assert_eq!(params.cornea_ior, 1.376);
        assert_eq!(MaterialDesc::parse(&eye.to_ron(), path).unwrap(), eye);

        let teeth = MaterialDesc::parse(
            r#"(template: Teeth, teeth: Some((back_darkening: 0.8)))"#,
            path,
        )
        .unwrap();
        assert_eq!(teeth.teeth.as_ref().unwrap().gradient, [0.35, 0.95]);
        assert_eq!(MaterialDesc::parse(&teeth.to_ron(), path).unwrap(), teeth);

        // The two shells around an eye share the eye's parameters and add no maps.
        for template in ["Tearline", "EyeOcclusion"] {
            let shell = MaterialDesc::parse(
                &format!("(template: {template}, eye: Some((occlusion_strength: 0.4)))"),
                path,
            )
            .unwrap();
            assert!(shell.template.is_eye() && shell.template.is_face());
            assert_eq!(MaterialDesc::parse(&shell.to_ron(), path).unwrap(), shell);
        }
    }

    /// Every one of these is silent at run time, which is why it is loud at parse time.
    #[test]
    fn a_face_material_that_cannot_mean_what_it_says_is_refused() {
        let path = Path::new("wrong.material.ron");
        let refused = |text: &str, wanted: &str| {
            let error = MaterialDesc::parse(text, path).unwrap_err().to_string();
            assert!(error.contains(wanted), "{error}");
        };
        refused("(skin: Some(()))", "`skin` is for a `Skin` material");
        refused("(template: Skin, eye: Some(()))", "`eye` is for a `Eye`");
        refused(
            "(template: Lit, teeth: Some(()))",
            "`teeth` is for a `Teeth`",
        );
        refused(
            r#"(template: Teeth, wrinkle_map: Some("w.png"))"#,
            "`wrinkle_map` is read by a `Skin` material",
        );
        refused(
            r#"(template: Lit, region_map: Some("r.png"))"#,
            "`region_map` is read by a `Skin` or `Eye` material",
        );
        refused(
            r#"(template: Skin, wrinkle_map: Some("w.png"),
                skin: Some((wrinkles: [(map: 3, morph: "browInnerUp")])))"#,
            "a wrinkle drive names map 3",
        );
        refused(
            r#"(template: Skin, skin: Some((wrinkles: [(map: 0, morph: "browInnerUp")])))"#,
            "names no `wrinkle_map`",
        );
        refused(
            r#"(template: Skin, wrinkle_map: Some("w.png"),
                skin: Some((wrinkles: [(map: 0, morph: "")])))"#,
            "names no morph target",
        );
        // The eye's own shells may carry the eye block, and a plain material carries none.
        assert!(MaterialDesc::parse("(template: Tearline, eye: Some(()))", path).is_ok());
        assert!(MaterialDesc::parse("(roughness: 0.9)", path).is_ok());
    }

    /// A material written before any of this existed writes exactly what it wrote before: the
    /// new sections are all optional and none of them appears until a face asks for one.
    #[test]
    fn a_material_without_a_face_says_nothing_about_faces() {
        let path = Path::new("gold.material.ron");
        let gold = MaterialDesc::parse("(metallic: 1.0, roughness: 0.25)", path).unwrap();
        let text = gold.to_ron();
        for absent in ["skin", "eye", "teeth", "region_map", "micro_map", "wrinkle"] {
            assert!(!text.contains(absent), "`{absent}` in {text}");
        }
        assert_eq!(gold.texture_files()[7..], [None, None, None]);
        assert_eq!(gold.diffusion_files(), [None, None]);
    }

    /// The materials the samples ship are the compatibility test that matters: a face template
    /// nobody asked for must not change a single one of them. Each still parses, and the text
    /// it serializes to is the text it serialized to before -- which is what a round trip
    /// through the editor writes back to disk.
    #[test]
    fn every_material_the_samples_ship_still_parses_and_writes_the_same_text() {
        fn material_files(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
            entries.sort();
            for path in entries {
                if path.is_dir() {
                    material_files(&path, found);
                } else if path.to_string_lossy().ends_with(".material.ron") {
                    found.push(path);
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples");
        let mut files = Vec::new();
        material_files(&root, &mut files);
        assert!(!files.is_empty(), "no sample materials under {root:?}");
        for path in files {
            let text = std::fs::read_to_string(&path).unwrap();
            let material = MaterialDesc::parse(&text, &path).unwrap();
            let written = material.to_ron();
            assert_eq!(
                MaterialDesc::parse(&written, &path).unwrap(),
                material,
                "`{}` does not survive a round trip",
                path.display()
            );
            assert_eq!(
                MaterialDesc::parse(&written, &path).unwrap().to_ron(),
                written,
                "`{}` writes different text the second time",
                path.display()
            );
            // A material that was not authored as a face must not become one, and a face's own
            // blocks belong to a face's template. The samples ship both kinds now that there is
            // a portrait among them, so this is a rule about each file rather than about the
            // list of them.
            assert!(
                material.template.is_face() || material.skin.is_none(),
                "`{}` carries a skin block on a template that is not a face",
                path.display()
            );
        }
    }

    const SCENE: &str = r#"(
        globals: { "score": 0.0 },
        entities: [
            (
                name: Some("Ground"),
                mesh: Some(Plane(uv_repeat: 8.0)),
                material: Some((base_color: (0.4, 0.5, 0.4, 1.0), roughness: 0.9)),
                transform: (scale: (40.0, 1.0, 40.0)),
                rigid_body: Some((kind: Fixed)),
                collider: Some((shape: Cuboid(half_extents: (20.0, 0.1, 20.0)))),
            ),
            (
                name: Some("Pickup"),
                transform: (translation: (1.0, 0.5, -2.0), rotation: (0.0, 45.0, 0.0)),
                collider: Some((shape: Ball(radius: 0.4), sensor: true)),
                components: [(type: "Pickup", properties: { "value": 1, "spin": true, "axis": (0.0, 1.0, 0.0) })],
            ),
        ],
    )"#;

    #[test]
    fn parses_scene_with_defaults() {
        let scene = SceneFile::parse(SCENE, Path::new("level.ron")).unwrap();
        assert_eq!(scene.entities.len(), 2);
        assert_eq!(scene.globals["score"], 0.0);
        let ground = &scene.entities[0];
        assert_eq!(ground.mesh, Some(MeshDesc::Plane { uv_repeat: 8.0 }));
        assert_eq!(
            ground.material.as_ref().unwrap().metallic,
            0.0,
            "unspecified fields use defaults"
        );
        assert_eq!(ground.rigid_body.unwrap().kind, BodyKind::Fixed);
        let pickup = &scene.entities[1];
        assert!(pickup.collider.as_ref().unwrap().sensor);
        let props = &pickup.components[0].properties;
        assert_eq!(props["value"], PropertyLiteral::Number(1.0));
        assert_eq!(props["spin"], PropertyLiteral::Bool(true));
        assert_eq!(props["axis"], PropertyLiteral::Vector(vec![0.0, 1.0, 0.0]));

        let t = pickup.transform.to_transform();
        assert!(
            (t.forward() - Vec3::new(-1.0, 0.0, -1.0).normalize()).length() < 1e-5,
            "yaw 45 degrees"
        );
    }

    #[test]
    fn nested_children_parse_round_trip_and_merge_from_prefabs() {
        let text = r#"(entities: [(
            name: Some("Cart"),
            transform: (translation: (5.0, 0.0, 0.0)),
            children: [
                (name: Some("Wheel"), transform: (translation: (1.0, 0.0, 0.0)),
                 children: [(name: Some("Hubcap"))]),
            ],
        )])"#;
        let scene = SceneFile::parse(text, Path::new("cart.ron")).unwrap();
        let cart = &scene.entities[0];
        assert_eq!(cart.children.len(), 1);
        assert_eq!(cart.children[0].children[0].name.as_deref(), Some("Hubcap"));
        assert!(cart.without_children().children.is_empty());
        let reparsed = SceneFile::parse(&scene.to_ron(), Path::new("again.ron")).unwrap();
        assert_eq!(scene, reparsed);
        assert!(
            !SceneFile::parse(SCENE, Path::new("level.ron"))
                .unwrap()
                .to_ron()
                .contains("children"),
            "flat scenes don't mention children"
        );

        let template = EntityDesc {
            children: vec![EntityDesc {
                name: Some("FromPrefab".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let instance = EntityDesc {
            children: vec![EntityDesc {
                name: Some("FromInstance".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let merged = merge_prefab(template, &instance);
        let names: Vec<_> = merged
            .children
            .iter()
            .map(|c| c.name.clone().unwrap())
            .collect();
        assert_eq!(names, ["FromPrefab", "FromInstance"]);
    }

    #[test]
    fn round_trips_through_ron() {
        let scene = SceneFile::parse(SCENE, Path::new("level.ron")).unwrap();
        let reparsed = SceneFile::parse(&scene.to_ron(), Path::new("again.ron")).unwrap();
        assert_eq!(scene, reparsed);
    }

    #[test]
    fn environments_describe_screen_space_effects() {
        let scene = SceneFile::parse(
            "(environment: (anti_aliasing: Taa, ambient_occlusion: Some((radius: 1.0))))",
            Path::new("level.ron"),
        )
        .unwrap();
        assert_eq!(scene.environment.anti_aliasing, AntiAliasingDesc::Taa);
        assert_eq!(
            scene.environment.ambient_occlusion,
            Some(AmbientOcclusionDesc {
                radius: 1.0,
                intensity: 1.0
            })
        );
        let text = scene.to_ron();
        assert_eq!(
            SceneFile::parse(&text, Path::new("level.ron")).unwrap(),
            scene
        );
        let plain = SceneFile::default().to_ron();
        assert!(!plain.contains("anti_aliasing") && !plain.contains("ambient_occlusion"));
    }

    /// Toon shading and outlines: a scene that names them reads its numbers back with the rest
    /// defaulted, a material can opt out, and a scene that says nothing writes exactly what it
    /// wrote before either existed.
    #[test]
    fn environments_describe_toon_shading_and_outlines() {
        let scene = SceneFile::parse(
            r#"(
    environment: (
        toon: Some((bands: 4, shadow_tint: (0.5, 0.55, 0.9))),
        outline: Some((thickness: 2.0, fade_end: 80.0)),
    ),
    entities: [(material: Some((toon: Some(false))))],
)"#,
            Path::new("level.ron"),
        )
        .unwrap();
        let toon = scene.environment.toon.expect("toon is on");
        assert_eq!(toon.bands, 4);
        assert_eq!(toon.shadow_tint, [0.5, 0.55, 0.9]);
        assert_eq!(
            toon.softness,
            ToonDesc::default().softness,
            "the rest defaulted"
        );
        let outline = scene.environment.outline.expect("outlines are on");
        assert_eq!(outline.thickness, 2.0);
        assert_eq!(outline.fade_end, 80.0);
        assert_eq!(outline.color, OutlineDesc::default().color);
        let material = scene.entities[0].material.as_ref().expect("a material");
        assert_eq!(material.toon, Some(false), "the material opted out");
        let text = scene.to_ron();
        assert_eq!(
            SceneFile::parse(&text, Path::new("level.ron")).unwrap(),
            scene
        );
        let plain = SceneFile::default().to_ron();
        assert!(!plain.contains("toon") && !plain.contains("outline"));
        assert!(
            !MaterialDesc::default().to_ron().contains("toon"),
            "a material that follows the scene says nothing"
        );
    }

    /// The upscalers and their two dials: a scene that names them reads them back, and one that
    /// does not writes exactly what it wrote before they existed.
    #[test]
    fn environments_describe_upscalers() {
        let scene = SceneFile::parse(
            "(environment: (anti_aliasing: Fsr, upscaler_quality: Performance, sharpness: 0.25))",
            Path::new("level.ron"),
        )
        .unwrap();
        assert_eq!(scene.environment.anti_aliasing, AntiAliasingDesc::Fsr);
        assert_eq!(
            scene.environment.upscaler_quality,
            UpscalerQualityDesc::Performance
        );
        assert_eq!(scene.environment.sharpness, 0.25);
        let text = scene.to_ron();
        assert_eq!(
            SceneFile::parse(&text, Path::new("level.ron")).unwrap(),
            scene
        );
        let dlss =
            SceneFile::parse("(environment: (anti_aliasing: Dlss))", Path::new("a.ron")).unwrap();
        assert_eq!(
            dlss.environment.upscaler_quality,
            UpscalerQualityDesc::Quality
        );
        assert_eq!(dlss.environment.sharpness, DEFAULT_SHARPNESS);
        let plain = SceneFile::default().to_ron();
        assert!(!plain.contains("upscaler_quality") && !plain.contains("sharpness"));
    }

    /// Hair on an entity of its own: everything but the file is optional, everything that is
    /// left out is left out of the text as well, and a scene with no hair in it writes exactly
    /// what it wrote before there was any.
    #[test]
    fn a_groom_on_an_entity_reads_and_writes_only_what_it_says() {
        let path = Path::new("level.ron");
        let scene = SceneFile::parse(
            r#"(entities: [
                (name: Some("Wig"), hair: Some((groom: "hair/bob.ackhair"))),
                (name: Some("Mane"),
                 hair: Some((
                    groom: "hair/mane.ackhair",
                    joint: Some("neck"),
                    material: Some((root_colour: Some((0.1, 0.06, 0.03)), scatter: 2.0)),
                    physics: Some((shape: 0.4, substeps: 3)),
                    simulate: false,
                 ))),
            ])"#,
            path,
        )
        .unwrap();
        let wig = scene.entities[0].hair.as_ref().unwrap();
        assert_eq!(
            wig,
            &HairDesc {
                groom: "hair/bob.ackhair".into(),
                ..Default::default()
            }
        );
        assert!(wig.simulate, "a groom swings unless it says not to");
        let mane = scene.entities[1].hair.as_ref().unwrap();
        assert_eq!(mane.joint.as_deref(), Some("neck"));
        assert_eq!(mane.material.unwrap().root_colour, Some([0.1, 0.06, 0.03]));
        assert_eq!(
            mane.material.unwrap().cuticle_tilt,
            -7.5,
            "the rest defaults"
        );
        assert_eq!(mane.physics.unwrap().substeps, 3);
        assert_eq!(mane.physics.unwrap().damping, 0.4, "the rest defaults");
        assert!(!mane.simulate);

        let text = scene.to_ron();
        assert_eq!(SceneFile::parse(&text, path).unwrap(), scene);
        assert!(
            !text.contains("joint: Some") || text.matches("joint: Some").count() == 1,
            "the wig writes no joint it never had:\n{text}"
        );
        let plain = SceneFile::parse("(entities: [(name: Some(\"Box\"))])", path).unwrap();
        assert!(!plain.to_ron().contains("hair"), "{}", plain.to_ron());
        // A misspelt field in a hair block is a mistake, not a field to be ignored.
        assert!(
            SceneFile::parse(
                "(entities: [(hair: Some((groom: \"a.ackhair\", jiont: Some(\"head\"))))])",
                path,
            )
            .is_err()
        );
    }

    /// Every scene and prefab the repository ships still writes the text it parsed from, and a
    /// scene with no hair, no cloth and no wind writes not a word about any of them.
    ///
    /// The fields are all optional and all skipped at their defaults, and the point of this is
    /// that saying so is checked rather than believed: a `hair:` that crept into a written scene
    /// would be a diff in every sample the first time anybody opened the editor. A sample that
    /// really does wear hair says so, which is why the check is on what the scene parsed to
    /// rather than on the sample list.
    #[test]
    fn every_scene_the_samples_ship_writes_the_text_it_parsed_and_invents_no_hair_or_cloth() {
        fn scenes(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
            entries.sort();
            for path in entries {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if path.is_dir() {
                    if name != "replays" {
                        scenes(&path, found);
                    }
                } else if name == "level.ron"
                    || dir.file_name().is_some_and(|d| d == "prefabs") && name.ends_with(".ron")
                {
                    found.push(path);
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples");
        let mut files = Vec::new();
        scenes(&root, &mut files);
        assert!(!files.is_empty(), "no sample scenes under {root:?}");
        for path in files {
            let scene = SceneFile::load(&path).unwrap();
            let written = scene.to_ron();
            assert_eq!(
                SceneFile::parse(&written, &path).unwrap(),
                scene,
                "`{}` does not survive a round trip",
                path.display()
            );
            // The field spellings rather than the bare words, so that a material file called
            // `cloth.material.ron` is not mistaken for a garment.
            for (field, present) in [
                (
                    "hair:",
                    worn(&scene, |e| e.hair.is_some()) || !is_default(&scene.environment.hair),
                ),
                (
                    "cloth:",
                    worn(&scene, |e| e.cloth.is_some()) || !is_default(&scene.environment.cloth),
                ),
                // Three sections spell a field `wind`: the environment's own, a `wind_zone`'s
                // local vector, and the weather's (which is not an `Option`, so a scene with
                // any weather at all writes one). The check is still worth making -- a scene
                // that writes `wind:` with none of the three has invented one -- but it has to
                // ask about all three rather than only the first.
                (
                    "wind:",
                    scene.environment.wind.is_some()
                        || scene.environment.weather.is_some()
                        || worn(&scene, |e| e.wind_zone.is_some()),
                ),
            ] {
                assert_eq!(
                    written.contains(field),
                    present,
                    "`{}` writes `{field}` it has none of, or leaves out one it has",
                    path.display(),
                );
            }
        }
    }

    /// Whether any entity of a scene, at any depth, answers `yes`.
    fn worn(scene: &SceneFile, yes: fn(&EntityDesc) -> bool) -> bool {
        fn any(entity: &EntityDesc, yes: fn(&EntityDesc) -> bool) -> bool {
            yes(entity) || entity.children.iter().any(|child| any(child, yes))
        }
        scene.entities.iter().any(|entity| any(entity, yes))
    }

    /// The scene-wide choice of which simulation moves the hair, and the promise that a scene
    /// that does not choose writes nothing about it.
    #[test]
    fn a_scene_may_ask_for_the_hair_it_can_hash() {
        let path = Path::new("level.ron");
        let scene = SceneFile::parse("(environment: (hair: Cpu))", path).unwrap();
        assert_eq!(scene.environment.hair, HairModeDesc::Cpu);
        assert_eq!(SceneFile::parse(&scene.to_ron(), path).unwrap(), scene);
        assert_eq!(HairModeDesc::default(), HairModeDesc::Auto);
        assert!(!SceneFile::default().to_ron().contains("hair"));
    }

    /// Cloth has a mode of its own beside hair's, and a scene that chose one before there was
    /// cloth still reads as the scene it was: `hair:` alone leaves the cloth on `Auto`.
    #[test]
    fn cloth_chooses_its_simulation_without_disturbing_a_scene_that_only_chose_hairs() {
        let path = Path::new("level.ron");
        let scene = SceneFile::parse("(environment: (hair: Cpu))", path).unwrap();
        assert_eq!(scene.environment.hair, SimulationModeDesc::Cpu);
        assert_eq!(scene.environment.cloth, SimulationModeDesc::Auto);

        let both = SceneFile::parse("(environment: (hair: Gpu, cloth: Cpu))", path).unwrap();
        assert_eq!(both.environment.cloth, SimulationModeDesc::Cpu);
        assert_eq!(SceneFile::parse(&both.to_ron(), path).unwrap(), both);
        assert!(both.to_ron().contains("cloth: Cpu"), "{}", both.to_ron());
        assert!(!SceneFile::default().to_ron().contains("cloth"));
    }

    /// The wind the scene starts the weather at: three numbers, skipped when there is no
    /// weather, and the same three after a round trip.
    #[test]
    fn a_scene_may_start_the_wind_blowing() {
        let path = Path::new("level.ron");
        let scene =
            SceneFile::parse("(environment: (wind: Some((3.0, 0.0, -1.5))))", path).unwrap();
        assert_eq!(scene.environment.wind, Some([3.0, 0.0, -1.5]));
        assert_eq!(SceneFile::parse(&scene.to_ron(), path).unwrap(), scene);
        assert!(!SceneFile::default().to_ron().contains("wind"));
    }

    /// Cloth on an entity of its own: everything but the block itself is optional, everything
    /// left out is left out of the text as well, and a misspelt parameter is a mistake rather
    /// than a field to be quietly ignored.
    #[test]
    fn an_entity_may_wear_cloth_that_belongs_to_no_character() {
        let path = Path::new("level.ron");
        let scene = SceneFile::parse(
            r#"(entities: [
                (name: Some("Flag"), mesh: Some(Gltf("flag.glb")), cloth: Some(())),
                (name: Some("Curtain"), cloth: Some((
                    part: Some(2),
                    simulate: false,
                    blend: 0.5,
                    params: (stiffness: 0.4, self_collision: true),
                ))),
            ])"#,
            path,
        )
        .unwrap();
        let flag = scene.entities[0].cloth.expect("a flag is cloth");
        assert_eq!(flag, ClothDesc::default());
        assert_eq!(flag.blend, 1.0);
        assert!(flag.simulate);
        let curtain = scene.entities[1].cloth.expect("so is a curtain");
        assert_eq!(curtain.part, Some(2));
        assert_eq!(curtain.params.stiffness, 0.4);
        assert!(curtain.params.self_collision);
        // Everything the block did not say is what the renderer would have chosen anyway.
        assert_eq!(curtain.params.bending, ClothParamsDesc::default().bending);

        let written = scene.to_ron();
        assert_eq!(SceneFile::parse(&written, path).unwrap(), scene);
        assert!(
            written.contains("cloth: Some(())"),
            "a cloth that says nothing writes nothing: {written}",
        );
        assert!(
            SceneFile::parse("(entities: [(cloth: Some((prat: Some(1))))])", path).is_err(),
            "a misspelt cloth field is a mistake",
        );
        assert!(
            SceneFile::parse(
                "(entities: [(cloth: Some((params: (stifness: 0.4))))])",
                path
            )
            .is_err(),
            "and so is a misspelt parameter",
        );
    }

    #[test]
    fn serialization_omits_defaults() {
        let scene = SceneFile {
            entities: vec![EntityDesc {
                name: Some("Box".into()),
                mesh: Some(MeshDesc::Cube),
                transform: TransformDesc {
                    translation: [1.0, 0.0, 0.0],
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        };
        let text = scene.to_ron();
        for absent in [
            "prefab",
            "camera",
            "rotation",
            "scale",
            "components",
            "environment",
            "globals",
        ] {
            assert!(!text.contains(absent), "`{absent}` in {text}");
        }
        assert_eq!(SceneFile::parse(&text, Path::new("x.ron")).unwrap(), scene);

        let mut tuned = scene.clone();
        tuned.environment.exposure = 1.5;
        let text = tuned.to_ron();
        assert!(text.contains("exposure: 1.5"), "{text}");
        assert_eq!(SceneFile::parse(&text, Path::new("x.ron")).unwrap(), tuned);
    }

    /// Every scene written before the physical camera says `exposure: 1.0`, and must keep
    /// meaning what it meant; the modes beside it are a section of their own.
    #[test]
    fn exposure_stays_a_number_and_gains_a_mode_beside_it() {
        let plain = SceneFile::parse(
            "(environment: (exposure: 2.5), entities: [])",
            Path::new("x.ron"),
        )
        .expect("parses");
        assert_eq!(plain.environment.exposure, 2.5);
        assert_eq!(plain.environment.exposure_mode, None, "a plain multiplier");

        let metered = SceneFile::parse(
            "(environment: (exposure_mode: Some(Auto((min_ev: 2.0)))), entities: [])",
            Path::new("x.ron"),
        )
        .expect("parses");
        let Some(ExposureModeDesc::Auto(auto)) = metered.environment.exposure_mode else {
            panic!(
                "expected a meter, got {:?}",
                metered.environment.exposure_mode
            );
        };
        assert_eq!(auto.min_ev, 2.0);
        assert_eq!(
            auto.max_ev,
            AutoExposureDesc::default().max_ev,
            "the rest of the meter is defaulted"
        );

        let physical = SceneFile::parse(
            "(environment: (exposure_mode: Some(Physical)), entities: [])",
            Path::new("x.ron"),
        )
        .expect("parses");
        assert_eq!(
            physical.environment.exposure_mode,
            Some(ExposureModeDesc::Physical)
        );

        // And a camera can be set the way a camera is set.
        let camera = SceneFile::parse(
            "(entities: [(camera: Some((physical: Some((focal_length: 85.0)))))])",
            Path::new("x.ron"),
        )
        .expect("parses");
        let physical = camera.entities[0]
            .camera
            .expect("a camera")
            .physical
            .expect("a lens");
        assert_eq!(physical.focal_length, 85.0);
        assert_eq!(physical.aperture, PhysicalCameraDesc::default().aperture);
    }

    #[test]
    fn transform_desc_round_trips() {
        let desc = TransformDesc {
            translation: [1.0, 2.0, 3.0],
            rotation: [10.0, 70.0, -5.0],
            scale: [2.0; 3],
            look_at: None,
        };
        let back = TransformDesc::from_transform(&desc.to_transform());
        for i in 0..3 {
            assert!(
                (back.rotation[i] - desc.rotation[i]).abs() < 1e-3,
                "{back:?}"
            );
        }
    }

    #[test]
    fn property_literals_convert_by_type() {
        use ackee_reflect::{PropertyValue as V, TypeDesc as T};
        assert_eq!(
            PropertyLiteral::Number(3.0).to_value(&T::F32),
            Some(V::F32(3.0))
        );
        assert_eq!(
            PropertyLiteral::Number(3.0).to_value(&T::I32),
            Some(V::I32(3))
        );
        assert_eq!(PropertyLiteral::Number(-1.0).to_value(&T::U32), None);
        assert_eq!(PropertyLiteral::Bool(true).to_value(&T::F32), None);
        assert_eq!(
            PropertyLiteral::Vector(vec![1.0, 2.0, 3.0]).to_value(&T::Vec3),
            Some(V::Vec3([1.0, 2.0, 3.0]))
        );
        assert_eq!(
            PropertyLiteral::Vector(vec![1.0, 2.0]).to_value(&T::Vec3),
            None
        );
        assert_eq!(
            PropertyLiteral::from_value(&V::I32(7), &T::I32),
            Some(PropertyLiteral::Number(7.0))
        );
    }

    #[test]
    fn rich_property_literals_round_trip_through_ron() {
        use std::sync::Arc;

        use ackee_reflect::{EnumDesc, FieldDesc, PropertyValue as V, StructDesc, TypeDesc as T};
        let mood = T::Enum(Arc::new(EnumDesc {
            name: "Mood".into(),
            values: vec![("Calm".into(), 0), ("Angry".into(), 3)],
        }));
        let stats = T::Struct(Arc::new(StructDesc {
            name: "Stats".into(),
            size: 24,
            align: 8,
            fields: vec![
                FieldDesc::new("title", T::String, 0),
                FieldDesc::new("health", T::F32, 16),
                FieldDesc::new("mood", mood.clone(), 20),
            ],
        }));
        let cases = [
            (T::String, V::String("Ackee \"engine\"".into())),
            (T::Asset, V::Asset("textures/a.png".into())),
            (mood.clone(), V::Enum(3)),
            (T::Color, V::Color([1.0, 0.5, 0.25, 1.0])),
            (
                T::Array(Box::new(T::I32)),
                V::Array(vec![V::I32(1), V::I32(2)]),
            ),
            (
                T::Array(Box::new(T::String)),
                V::Array(vec![V::String("a".into())]),
            ),
            (T::Array(Box::new(T::I32)), V::Array(vec![])),
            (
                T::FixedArray(Box::new(mood.clone()), 2),
                V::Array(vec![V::Enum(0), V::Enum(3)]),
            ),
            (
                stats.clone(),
                V::Struct(vec![
                    ("title".into(), V::String("Hero".into())),
                    ("health".into(), V::F32(80.0)),
                    ("mood".into(), V::Enum(0)),
                ]),
            ),
            (
                T::Array(Box::new(stats.clone())),
                V::Array(vec![V::Struct(vec![
                    ("title".into(), V::String("A".into())),
                    ("health".into(), V::F32(1.0)),
                    ("mood".into(), V::Enum(3)),
                ])]),
            ),
        ];
        for (ty, value) in cases {
            let literal = PropertyLiteral::from_value(&value, &ty).unwrap();
            let text = ron::to_string(&literal).unwrap();
            let parsed: PropertyLiteral = ron::from_str(&text).unwrap();
            assert_eq!(parsed.to_value(&ty), Some(value.clone()), "{ty}: {text}");
        }
        assert_eq!(
            PropertyLiteral::Text("Angry".into()).to_value(&mood),
            Some(V::Enum(3))
        );
        assert_eq!(PropertyLiteral::Text("Sad".into()).to_value(&mood), None);
        assert_eq!(PropertyLiteral::from_value(&V::Entity(5), &T::Entity), None);
        // Removed struct fields are skipped rather than failing the whole value.
        let old: PropertyLiteral = ron::from_str(r#"{ "title": "Old", "removed": 1.0 }"#).unwrap();
        assert_eq!(
            old.to_value(&stats),
            Some(V::Struct(vec![("title".into(), V::String("Old".into()))]))
        );
    }

    #[test]
    fn entity_references_are_stored_as_scene_ids() {
        use std::sync::Arc;

        use ackee_reflect::{FieldDesc, PropertyValue as V, StructDesc, TypeDesc as T};
        // Scene id 3 is entity bits 0x1_0000_0009, 4 is 0x2_0000_000A.
        let entity_of = |id: u64| match id {
            3 => Some(0x1_0000_0009),
            4 => Some(0x2_0000_000A),
            _ => None,
        };
        let id_of = |bits: u64| match bits {
            0x1_0000_0009 => Some(3),
            0x2_0000_000A => Some(4),
            _ => None,
        };
        let pair = T::Struct(Arc::new(StructDesc {
            name: "Pair".into(),
            size: 16,
            align: 8,
            fields: vec![
                FieldDesc::new("a", T::Entity, 0),
                FieldDesc::new("b", T::Entity, 8),
            ],
        }));
        let entities = T::Array(Box::new(T::Entity));
        let cases = [
            (T::Entity, V::Entity(0x1_0000_0009)),
            (T::Entity, V::Entity(0)),
            (
                entities.clone(),
                V::Array(vec![
                    V::Entity(0x2_0000_000A),
                    V::Entity(0),
                    V::Entity(0x1_0000_0009),
                ]),
            ),
            (
                pair.clone(),
                V::Struct(vec![
                    ("a".into(), V::Entity(0x2_0000_000A)),
                    ("b".into(), V::Entity(0)),
                ]),
            ),
        ];
        for (ty, value) in cases {
            let mut literal = PropertyLiteral::from_value_resolving(&value, &ty, &id_of).unwrap();
            let text = ron::to_string(&literal).unwrap();
            let parsed: PropertyLiteral = ron::from_str(&text).unwrap();
            assert_eq!(
                parsed.to_value_resolving(&ty, &entity_of),
                Some(value.clone()),
                "{ty}: {text}"
            );
            // Copies of entities that refer to each other get their references moved along.
            literal.map_entity_ids(&ty, &mut |id| id + 10);
            let moved = |id: u64| entity_of(id - 10);
            assert_eq!(
                literal.to_value_resolving(&ty, &moved),
                Some(value),
                "{ty}: {text}"
            );
        }
        assert!(
            pair.contains_entities() && entities.contains_entities() && !T::F32.contains_entities()
        );
        // Unknown ids and entities without ids don't resolve.
        assert_eq!(
            PropertyLiteral::Number(5.0).to_value_resolving(&T::Entity, &entity_of),
            None
        );
        assert_eq!(
            PropertyLiteral::from_value_resolving(&V::Entity(77), &T::Entity, &id_of),
            None
        );
        assert_eq!(PropertyLiteral::Number(3.0).to_value(&T::Entity), None);
        assert_eq!(
            PropertyLiteral::Number(0.0).to_value(&T::Entity),
            Some(V::Entity(0))
        );

        // Ids: missing and duplicate ones are filled in after the largest authored id.
        let mut scene: SceneFile = ron::from_str(
            "(entities: [(id: Some(4), children: [(), (id: Some(4))]), (id: Some(1099511627777))])",
        )
        .unwrap();
        assert_eq!(scene.next_authored_id(), 5);
        assert!(scene.assign_missing_ids());
        let mut ids = Vec::new();
        for entity in &scene.entities {
            entity.visit(&mut |e| ids.push(e.id.unwrap()));
        }
        assert_eq!(ids, [4, 5, 6, 1099511627777]);
        assert!(!scene.assign_missing_ids());
    }

    #[test]
    fn instances_override_ragdoll_and_replication() {
        let template = EntityDesc {
            name: Some("Robot".into()),
            mesh: Some(MeshDesc::Gltf("models/robot.gltf".into())),
            ..Default::default()
        };
        let instance = EntityDesc {
            ragdoll: Some(RagdollDesc {
                mode: RagdollModeDesc::Dynamic,
                network: RagdollNetworkDesc::Replicated,
                ..Default::default()
            }),
            replicated: Some(ReplicatedDesc {
                relevancy: RelevancyDesc::Distance,
                predict: PredictDesc::Owner,
                ..Default::default()
            }),
            ..Default::default()
        };
        let merged = merge_prefab(template.clone(), &instance);
        assert_eq!(
            merged.ragdoll, instance.ragdoll,
            "the instance's ragdoll wins"
        );
        assert_eq!(
            merged.replicated, instance.replicated,
            "the instance's replication wins"
        );
        assert_eq!(
            merged.mesh, template.mesh,
            "untouched sections are inherited"
        );

        // The other direction: an instance that says nothing inherits both sections.
        let inherited = merge_prefab(instance.clone(), &EntityDesc::default());
        assert_eq!(inherited.ragdoll, instance.ragdoll);
        assert_eq!(inherited.replicated, instance.replicated);
    }

    /// A character (and a socket) is a section like any other: written only when set, so
    /// every scene written before they existed round-trips to the bytes it had, and taken
    /// from the instance when a prefab is placed -- which is how one guard prefab becomes a
    /// crowd in different outfits.
    #[test]
    fn characters_and_sockets_round_trip_and_override() {
        let scene = "(entities: [(name: Some(\"Box\"), mesh: Some(Cube))])";
        let file = SceneFile::parse(scene, Path::new("level.ron")).unwrap();
        assert_eq!(file.entities[0].character, None);
        assert_eq!(file.entities[0].socket, None);
        assert!(!file.to_ron().contains("character"));

        let text = "(entities: [(
            name: Some(\"Guard\"),
            character: Some((asset: \"characters/guard.character.ron\")),
            children: [(name: Some(\"Torch\"), socket: Some((joint: \"right_hand\")))],
        )])";
        let file = SceneFile::parse(text, Path::new("level.ron")).unwrap();
        let guard = &file.entities[0];
        assert_eq!(
            guard.character,
            Some(CharacterDesc {
                asset: "characters/guard.character.ron".into(),
                variant: None,
                foot_placement: false,
            })
        );
        assert_eq!(
            guard.children[0].socket.as_ref().unwrap().rotation,
            [0.0, 0.0, 0.0, 1.0]
        );
        let again = SceneFile::parse(&file.to_ron(), Path::new("level.ron")).unwrap();
        assert_eq!(again, file);

        let instance = EntityDesc {
            character: Some(CharacterDesc {
                asset: "characters/guard.character.ron".into(),
                variant: Some("Formal".into()),
                foot_placement: false,
            }),
            ..Default::default()
        };
        let merged = merge_prefab(guard.without_children(), &instance);
        assert_eq!(merged.character, instance.character, "the instance's wins");
        let inherited = merge_prefab(guard.without_children(), &EntityDesc::default());
        assert_eq!(inherited.character, guard.character);
    }

    /// Every optional section an instance sets wins over its prefab's, the sections added
    /// after the first prefabs (area lights, render volumes, the sky, fog, decals, wind zones)
    /// as much as a mesh: the editor stores an instance's change to one as an override, and
    /// an override the merge ignored would be saved and then never seen again.
    #[test]
    fn every_section_of_an_instance_overrides_its_prefab() {
        let template = EntityDesc {
            name: Some("Lamp".into()),
            mesh: Some(MeshDesc::Cube),
            ..Default::default()
        };
        let instance = EntityDesc {
            rect_light: Some(RectLightDesc::default()),
            disc_light: Some(DiscLightDesc::default()),
            render_volume: Some(crate::volume::RenderVolumeDesc::default()),
            planar_reflection: Some(PlanarReflectionDesc::default()),
            sky_atmosphere: Some(AtmosphereDesc::default()),
            fog_volume: Some(FogVolumeDesc::default()),
            decal: Some(DecalDesc::default()),
            wind_zone: Some(WindZoneDesc::default()),
            nav_link: Some(crate::navigation::NavLinkDesc::default()),
            nav_area: Some(crate::navigation::NavAreaDesc::default()),
            reverb_zone: Some(ReverbZoneDesc::default()),
            streaming_volume: Some(StreamingVolumeDesc::default()),
            blackboard: Some(crate::ai::BlackboardDesc::default()),
            behaviour: Some(crate::ai::BehaviourDesc::default()),
            perception: Some(crate::ai::PerceptionDesc::default()),
            perceivable: Some(crate::ai::PerceivableDesc::default()),
            vehicle: Some(crate::vehicle::VehicleDesc::default()),
            water_body: Some(crate::water::WaterBodyDesc::default()),
            buoyancy: Some(crate::water::BuoyancyDesc::default()),
            swimmer: Some(crate::water::SwimmerDesc::default()),
            weather_volume: Some(crate::weather_map::WeatherVolumeDesc::default()),
            storm_cell: Some(crate::weather_map::StormCellDesc::default()),
            wind_motor: Some(crate::weather_map::WindMotorDesc::default()),
            tags: Some(vec!["Status.Burning".into()]),
            attributes: Some(Default::default()),
            smart_object: Some(Default::default()),
            state_machine: Some(Default::default()),
            abilities: Some(vec!["abilities/dash.ability.ron".into()]),
            camera_rig: Some(Default::default()),
            cine_camera: Some(Default::default()),
            pawn: Some(Default::default()),
            room: Some(RoomDesc::default()),
            portal: Some(PortalDesc::default()),
            tilemap: Some(ackee_2d::tilemap::Tilemap::new("tiles.tileset.ron")),
            physics_2d: Some(Default::default()),
            light_2d: Some(Default::default()),
            skeleton_2d: Some(Default::default()),
            world_canvas: Some(Default::default()),
            destructible: Some(Default::default()),
            soft_body: Some(Default::default()),
            lens_flare: Some(Default::default()),
            vat_crowd: Some(Default::default()),
            impostor: Some(Default::default()),
            blockout: Some(Default::default()),
            spline: Some(Default::default()),
            vertex_paint: Some(Default::default()),
            procedural: Some(Default::default()),
            world_partition: Some(Default::default()),
            grid_layer: Some("main".into()),
            data_layer: Some("night".into()),
            painted_foliage: Some(Default::default()),
            foliage_volume: Some(Default::default()),
            ..Default::default()
        };
        let merged = merge_prefab(template, &instance);
        assert_eq!(merged.mesh, Some(MeshDesc::Cube), "inherited");
        let expected = EntityDesc {
            name: merged.name.clone(),
            mesh: merged.mesh.clone(),
            ..instance
        };
        assert_eq!(merged, expected);
    }

    #[test]
    fn prefabs_merge_and_detect_cycles() {
        let dir = std::env::temp_dir().join(format!("ackee-prefab-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("prefabs")).unwrap();
        std::fs::write(
            dir.join("prefabs/crate.ron"),
            r#"(name: Some("Crate"), mesh: Some(Cube), transform: (scale: (2.0, 2.0, 2.0)),
                rigid_body: Some((kind: Dynamic)),
                components: [(type: "Health", properties: { "max": 10.0, "regen": 1.0 })])"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("prefabs/loop.ron"),
            r#"(prefab: Some("prefabs/loop.ron"))"#,
        )
        .unwrap();

        let scene = SceneFile::parse(
            r#"(entities: [(
                prefab: Some("prefabs/crate.ron"),
                name: Some("BigCrate"),
                transform: (translation: (5.0, 0.0, 0.0), scale: (1.5, 1.5, 1.5)),
                components: [(type: "Health", properties: { "max": 50.0 }), (type: "Glow")],
            )])"#,
            Path::new("level.ron"),
        )
        .unwrap();
        let resolved = scene.resolve_prefabs(&dir).unwrap();
        let e = &resolved.entities[0];
        assert_eq!(e.name.as_deref(), Some("BigCrate"));
        assert_eq!(e.prefab, None);
        assert_eq!(e.mesh, Some(MeshDesc::Cube));
        assert_eq!(e.transform.translation, [5.0, 0.0, 0.0]);
        assert_eq!(e.transform.scale, [3.0; 3]);
        assert_eq!(e.components.len(), 2);
        assert_eq!(
            e.components[0].properties["max"],
            PropertyLiteral::Number(50.0)
        );
        assert_eq!(
            e.components[0].properties["regen"],
            PropertyLiteral::Number(1.0)
        );

        let cyclic = SceneFile::parse(
            r#"(entities: [(prefab: Some("prefabs/loop.ron"))])"#,
            Path::new("x.ron"),
        )
        .unwrap();
        assert!(matches!(
            cyclic.resolve_prefabs(&dir),
            Err(SceneError::PrefabCycle(_))
        ));
    }

    #[test]
    fn cached_prefabs_are_kept_until_their_files_change() {
        let dir = std::env::temp_dir().join(format!("ackee-prefab-cache-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("prefabs")).unwrap();
        let ant = dir.join("prefabs/ant.ron");
        let leg = dir.join("prefabs/leg.ron");
        std::fs::write(&leg, r#"(name: Some("Leg"), mesh: Some(Cube))"#).unwrap();
        std::fs::write(
            &ant,
            r#"(name: Some("Ant"), children: [(prefab: Some("prefabs/leg.ron"))])"#,
        )
        .unwrap();
        let scene = SceneFile {
            entities: vec![EntityDesc {
                prefab: Some("prefabs/ant.ron".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut cache = PrefabCache::default();
        let first = scene.resolve_prefabs_cached(&dir, &mut cache).unwrap();
        assert_eq!(first, scene.resolve_prefabs(&dir).unwrap());
        // The ant and the leg it names, each kept as a file of its own.
        assert_eq!(cache.len(), 2);
        assert_eq!(first.entities[0].children[0].name.as_deref(), Some("Leg"));

        // Unchanged: the same result, from what was kept.
        let again = scene.resolve_prefabs_cached(&dir, &mut cache).unwrap();
        assert_eq!(again, first);

        // A nested prefab edited (a different length, so the stamp changes however coarse
        // the disk's clock): seen by the next spawn.
        std::fs::write(&leg, r#"(name: Some("Long leg"), mesh: Some(Cube))"#).unwrap();
        let edited = scene.resolve_prefabs_cached(&dir, &mut cache).unwrap();
        assert_eq!(
            edited.entities[0].children[0].name.as_deref(),
            Some("Long leg")
        );
        assert_eq!(edited, scene.resolve_prefabs(&dir).unwrap());

        // A file gone is an error, as it is uncached, and is no longer kept.
        std::fs::remove_file(&ant).unwrap();
        assert!(matches!(
            scene.resolve_prefabs_cached(&dir, &mut cache),
            Err(SceneError::Io { .. })
        ));
        assert_eq!(cache.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
