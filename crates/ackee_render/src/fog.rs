//! Volumetric fog: the froxel volume, who fills it and what reads it.
//!
//! The model is Wronski's (*Volumetric Fog: Unified Compute Shader Based Solution to Atmospheric
//! Scattering*, 2014) as everyone has since built it: cut the frustum into froxels, work out
//! what scatters in each one, then integrate along the view. The shader is `fog.wgsl` and the
//! comment at its head says how; this owns the textures, the pipelines and the order.
//!
//! The Full tier only. The volume is written by compute shaders into storage textures, which
//! is exactly what the Downlevel tier does not have; there the shading falls back to analytic
//! exponential height fog with a single scattering term for the sun, which is the same fog
//! without the shadows in it -- no god rays, and a lamp lights no cone.
//!
//! Fog volumes are binned into the cluster grid the way point lights are
//! ([`crate::clustered`]): a froxel adds up only the volumes its cluster lists, in the order
//! they came in, which is the same air, byte for byte, as adding up every one of them. A froxel
//! the grid does not cover -- past the camera's far plane, where the fog still reaches -- and
//! every froxel under an orthographic camera add up every volume, as they always did.
//!
//! Three compute passes fill the volume: this frame's scattering, then the resolve that blends
//! it with last frame's -- the history clamped to this frame's neighbourhood, so a light that
//! moves or goes out takes its glow with it instead of leaving a trail -- then the integration
//! along the view. After the surfaces, the shafts of the spot lights are drawn per pixel
//! instead of through the froxels, which are ten pixels across and draw a narrow cone's edge as
//! a staircase: every spot light in the frame whose cone the camera can see and that has fog
//! along it (`select_beams`), binned into 32-pixel screen tiles by a compute pass so that a
//! pixel walks only the beams that reach its tile. `fog.wgsl`'s head says why each pass is
//! there, ADR 0054 why the spot lights went that way and ADR 0061 why there is no count.

use crate::graph::BeginPass as _;
use std::borrow::Cow;

use ackee_core::math::{Mat4, Vec3, Vec4};
use bytemuck::{Pod, Zeroable};

use crate::clustered::{CullLight, CullMargin};

/// The froxel grid. A hundred and sixty by ninety is a quarter of a 640 x 360 image, which is
/// as fine as fog needs to be, and sixty-four slices is one every few metres over its reach.
pub const FROXELS: (u32, u32, u32) = (160, 90, 64);
/// The grid on a phone or a tablet, an eighth of it: lighting the full one took an iPhone 14
/// 102 ms of every frame (docs/perf.md, *Fog on Apple's GPUs*).
pub const COARSE_FROXELS: (u32, u32, u32) = (80, 45, 32);

/// Whether the fog's grid is the coarse one: on a phone or a tablet, unless `ACKEE_COARSE_FOG`
/// says.
pub fn coarse() -> bool {
    use ackee_core::cvar::Switch;
    match ackee_core::cvar::switch("r.coarse_fog") {
        Switch::On => true,
        Switch::Off => false,
        Switch::Auto => cfg!(any(target_os = "ios", target_os = "android")),
    }
}

/// The froxel grid this run's fog has.
pub fn froxels() -> (u32, u32, u32) {
    match coarse() {
        true => COARSE_FROXELS,
        false => FROXELS,
    }
}
/// How far the froxels reach, in world units. Past this a surface takes the last slice, which
/// is fully fogged -- and anything that far off should be.
pub const FOG_DISTANCE: f32 = 200.0;
/// How much of last frame's fog is kept. High, because the jitter that hides the froxel grid
/// is what the history is smoothing away.
const HISTORY_BLEND: f32 = 0.9;
/// Fog volumes a frame can hold.
///
/// Sixteen until Phase 25, when every froxel walked every volume. Now a froxel walks its
/// cluster's list and a volume costs a sphere test per cluster in the culling pass, so the cap
/// is what a large level asks for: the mist in each hollow, the smoke in each room, the steam
/// off each vent, which is tens in a level and a few hundred in an open world, where Unity's
/// HDRP allows up to two hundred and fifty-six local fog volumes on screen. A froxel still adds
/// up at most [`crate::clustered::FULL_FOG_VOLUMES_PER_CLUSTER`] of them, the first in the
/// frame's order. Past this the ones nearest the camera are kept, in the frame's order, and
/// the renderer says so once.
pub const MAX_FOG_VOLUMES: usize = 256;

/// Spot light shafts a frame can draw: every spot light among the frame's lights, which are
/// at most [`crate::clustered::FULL_LIGHTS`] (ADR 0061). Each is binned into the screen tiles
/// its cone can reach, so a pixel pays only for the shafts its tile lists.
///
/// It was eight until ADR 0061, the nearest to the camera, and the rest went through the
/// froxels and drew as rows of squares. The froxels now leave every spot light to the beams.
pub const MAX_FOG_BEAMS: usize = crate::clustered::FULL_LIGHTS;

/// How wide and high a screen tile of the beams' lists is, in pixels.
pub const BEAM_TILE: u32 = 32;

/// The least fog, per metre, a cone has to have along it to draw a shaft: the density below
/// which `fog.wgsl` takes a sample of air as empty.
const BEAM_MIN_DENSITY: f32 = 1e-6;

/// Beams one tile can list on a device whose storage bindings hold `binding` bytes, for a
/// frame of `tiles` tiles: every beam a frame can have where the binding holds them all, and
/// otherwise as many as it does. The lists are one buffer, a count a tile and then each tile's
/// run, so the binding has to hold `tiles * (1 + capacity)` of them.
///
/// Under wgpu's 128 MiB binding that is all 4,096 up to 8,191 tiles -- 3840 x 2160 is 8,160 --
/// and past it fewer: 1,034 at 7680 x 4320.
pub fn beams_per_tile(binding: u64, tiles: u32) -> u32 {
    let words = binding / 4;
    let per_tile = (words / u64::from(tiles.max(1))).saturating_sub(1);
    per_tile.min(MAX_FOG_BEAMS as u64) as u32
}

/// The tiles across and down a frame of `size` pixels is cut into.
pub fn beam_tiles(size: (u32, u32)) -> (u32, u32) {
    (
        size.0.max(1).div_ceil(BEAM_TILE),
        size.1.max(1).div_ceil(BEAM_TILE),
    )
}

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The fog a scene is under, everywhere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FogSettings {
    /// How much of it there is, per world unit, at `height`. Zero is no fog, which is the
    /// default and renders exactly the frame a scene without fog always did.
    pub density: f32,
    /// The height the density is quoted at. Below it the fog does not thicken further.
    pub height: f32,
    /// How fast it thins going up, per world unit. A tenth puts the top of the mist about
    /// twenty metres up.
    pub falloff: f32,
    /// What colour it scatters: white for water vapour, brown for dust, and anything for smoke.
    pub albedo: [f32; 3],
    /// How forward it scatters, from 0 (evenly) to just under 1 (a halo round every light).
    /// Real fog is mildly forward-scattering, which is why headlights glare.
    pub anisotropy: f32,
}

impl Default for FogSettings {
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

impl FogSettings {
    /// Whether there is any fog to draw.
    pub fn any(&self) -> bool {
        self.density > 0.0
    }
}

/// A box or a sphere of thicker air, placed in the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacedFogVolume {
    /// Where it is and how it is turned.
    pub transform: Mat4,
    /// Half extents for a box; the radius is the first component for a sphere.
    pub half_extents: Vec3,
    pub sphere: bool,
    /// How far in from its edge the fog fades up to full, in world units.
    pub blend: f32,
    pub fog: FogSettings,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    inverse_view_proj: [[f32; 4]; 4],
    previous_view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    fog: [f32; 4],
    albedo: [f32; 4],
    jitter: [f32; 4],
    counts: [u32; 4],
    /// The beams' tiles: across, down, and how many beams a tile lists at most.
    beam_tiles: [u32; 4],
}

/// A beam as the binning pass and `fs_beams` read it (`FogBeam` in `fog.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct BeamRecord {
    /// The cone's bounding sphere: centre and radius.
    sphere: [f32; 4],
    /// The cone's apex, and the tangent of its outer half-angle where the cone is narrow enough
    /// for the binning pass to test it as a cone (`NARROW_CONE`), or -1.
    apex: [f32; 4],
    /// Where it points, unit length, and its range.
    axis: [f32; 4],
    light: u32,
    cos_outer: f32,
    /// The multiplier on the shaft, and how far from the lamp it fades in over.
    volumetric: f32,
    fade: f32,
}

/// The widest cone the binning pass tests as a cone, as the cosine of its half-angle: sixty
/// degrees. A wider one is tested by its sphere alone, which is as tight as a cone that wide
/// gets.
const NARROW_CONE: f32 = 0.5;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct VolumeUniform {
    world_to_local: [[f32; 4]; 4],
    shape: [f32; 4],
    fog: [f32; 4],
    albedo: [f32; 4],
}

impl PlacedFogVolume {
    /// The sphere around the air it thickens: its centre, and how far the farthest of it is.
    pub(crate) fn bounds(&self) -> (Vec3, f32) {
        let centre = self.transform.transform_point3(Vec3::ZERO);
        // What `fog.wgsl` tests against, in the volume's own space: a sphere of the first
        // half extent, or a box of all three, never thinner than a millimetre.
        let radius = if self.sphere {
            // A sphere turned by the transform is an ellipsoid whose longest axis is the
            // longest column -- as long as the columns are square to each other. A sheared
            // one (a non-uniform scale under a turned parent) can reach further, and takes the
            // bound that holds for any matrix instead.
            let axes = [
                self.transform.x_axis.truncate(),
                self.transform.y_axis.truncate(),
                self.transform.z_axis.truncate(),
            ];
            let square = |a: Vec3, b: Vec3| a.dot(b).abs() <= 1e-4 * a.length() * b.length();
            let reach =
                if square(axes[0], axes[1]) && square(axes[1], axes[2]) && square(axes[0], axes[2])
                {
                    axes.iter().map(|axis| axis.length()).fold(0.0, f32::max)
                } else {
                    axes.iter()
                        .map(|axis| axis.length_squared())
                        .sum::<f32>()
                        .sqrt()
                };
            self.half_extents.x.max(1e-3) * reach
        } else {
            let half = self.half_extents.max(Vec3::splat(1e-3));
            (0..8u32)
                .map(|corner| {
                    let sign = |bit: u32| if corner & bit == 0 { -1.0 } else { 1.0 };
                    self.transform
                        .transform_vector3(half * Vec3::new(sign(1), sign(2), sign(4)))
                        .length()
                })
                .fold(0.0, f32::max)
        };
        (centre, radius)
    }
}

/// The spheres the culling pass bins `volumes` by, grown by `margin`, in their order.
pub(crate) fn volume_spheres(
    volumes: &[PlacedFogVolume],
    view: &Mat4,
    camera: Vec3,
    margin: &CullMargin,
) -> Vec<CullLight> {
    volumes
        .iter()
        .take(MAX_FOG_VOLUMES)
        .map(|volume| {
            let (centre, radius) = volume.bounds();
            margin.sphere(view, camera, centre, radius)
        })
        .collect()
}

/// What a frame tells the fog.
pub(crate) struct FogFrame<'a> {
    pub settings: FogSettings,
    pub volumes: &'a [PlacedFogVolume],
    /// The view-projection the frame is drawn with, the temporal filter's jitter and all.
    pub view_proj: Mat4,
    /// The same without the jitter, which is what [`FogFrame::previous_view_proj`] is.
    pub camera_view_proj: Mat4,
    /// Last frame's unjittered view-projection, where there was a last frame.
    pub previous_view_proj: Option<Mat4>,
    pub camera: Vec3,
    /// The frame counter, which the jitter is a function of: a replay of the same frames gives
    /// the same fog.
    pub frame: u32,
    /// The spot lights whose shafts are drawn per pixel, brightest first ([`select_beams`]).
    pub beams: &'a [FogBeam],
    /// The size of the frame the beams are drawn over, in pixels.
    pub size: (u32, u32),
}

/// A spot light whose shaft through the fog is worked out per pixel rather than read from the
/// froxels (`fs_beams` in `fog.wgsl`). The froxels skip every spot light while there are beams:
/// the renderer flags each in the light's own uniform, so a shaft is never counted twice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FogBeam {
    /// Its index in the frame's local lights.
    pub light: u32,
    /// The cosine of its cone's outer half-angle, which is where the shaft ends sideways.
    pub cos_outer: f32,
    /// The sphere round its cone, which the binning pass tests against each tile.
    pub sphere: (Vec3, f32),
    /// The cone itself, which it tests too: the apex, where it points, and its range.
    pub apex: Vec3,
    pub axis: Vec3,
    pub range: f32,
    /// The multiplier on its shaft ([`crate::SpotLight::volumetric`]).
    pub volumetric: f32,
    /// How far from the lamp its shaft fades in over ([`near_fade`]).
    pub fade: f32,
}

/// A spot light the frame could draw a shaft for ([`select_beams`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BeamSource {
    /// Its index in the frame's local lights.
    pub light: u32,
    pub apex: Vec3,
    /// Where it points, unit length.
    pub direction: Vec3,
    /// The cosines of its inner and outer half-angles.
    pub cos_inner: f32,
    pub cos_outer: f32,
    pub range: f32,
    /// How bright it is along its axis: candela times the luminance of its colour.
    pub intensity: f32,
    /// The radius of its lamp.
    pub radius: f32,
    /// The multiplier on its shaft ([`crate::SpotLight::volumetric`]).
    pub volumetric: f32,
}

/// What the beams are chosen against: where the camera is, what it sees, and the air.
pub(crate) struct BeamView<'a> {
    pub camera: Vec3,
    /// The camera's view-projection. Only its sides and its near plane cull: a shaft goes on
    /// past the far plane (`fs_beams`).
    pub view_proj: Mat4,
    pub fog: FogSettings,
    pub volumes: &'a [PlacedFogVolume],
}

/// The sphere round a spot light's cone, cut off at its range: the smaller of the two spheres
/// that hold a cone of that angle (Wronski, *Cull that cone*, 2017). A cone wider than a
/// hemisphere takes the range's own sphere.
pub(crate) fn cone_sphere(apex: Vec3, direction: Vec3, cos_outer: f32, range: f32) -> (Vec3, f32) {
    let range = range.max(1e-3);
    if cos_outer <= 0.0 {
        return (apex, range);
    }
    let sin_outer = (1.0 - cos_outer * cos_outer).max(0.0).sqrt();
    if cos_outer < std::f32::consts::FRAC_1_SQRT_2 {
        // Wider than a right angle across: the disc at the far end is the widest part.
        (apex + direction * (range * cos_outer), range * sin_outer)
    } else {
        // Narrower: the sphere through the apex and the far rim.
        let radius = range / (2.0 * cos_outer);
        (apex + direction * radius, radius)
    }
}

/// A light within this far of the camera is one the viewer carries -- a torch, a headlamp --
/// and its shaft comes before every other beam in every tile.
const CARRIED: f32 = 2.0;

/// How far from a carried light its shaft fades in over, in metres.
const CARRIED_FADE: f32 = 2.0;

/// How many of its lamp's radii from a lamp its shaft fades in over.
const LAMP_FADE: f32 = 4.0;

/// How far from its lamp a shaft fades in over: four of the lamp's radii, and two metres for a
/// light the viewer carries.
///
/// The shaft is integrated as though the light came from a point, whose inverse square grows
/// without bound at the lamp; a real lamp's comes from its whole lens, and a few radii from it
/// the air is lit less than the square says. For a torch it is also the air the viewer looks
/// out through, the first metres of it filling the lower middle of the frame: in dense fog those
/// were brighter than anything the torch lit (Fogbound's mine), where an eye -- and every game
/// that draws a flashlight's shaft -- sees the air in front of the lamp as a faint haze.
pub(crate) fn near_fade(radius: f32, carried: bool) -> f32 {
    let lamp = LAMP_FADE * radius.max(0.0);
    if carried {
        lamp.max(CARRIED_FADE)
    } else {
        lamp
    }
}

/// The spot lights whose shafts a frame draws, brightest at the camera first.
///
/// Every source whose cone's sphere is inside the view's sides and in front of its near plane,
/// with fog along it: the height fog at the sphere's lowest point, or a fog volume the sphere
/// touches. A cone with neither would scatter nothing, and one out of view scatters nothing
/// the camera sees. The froxels, which leave every spot light to the beams, would have drawn
/// neither.
///
/// The order is what a tile keeps when its list is full ([`beams_per_tile`]): a light the
/// viewer carries ([`CARRIED`]) first, then the rest by how bright they are at the camera --
/// the lamp itself if the camera is in its cone (intensity times the cone over the square of
/// the distance) plus what its shaft could scatter (intensity times the fog, the cone's solid
/// angle and its length, over the square of the distance to the nearest of it). Ties go to the
/// earlier light, so the order is a function of the frame alone.
pub(crate) fn select_beams(sources: &[BeamSource], view: &BeamView<'_>) -> Vec<FogBeam> {
    let rows = [0, 1, 2, 3].map(|i| view.view_proj.row(i));
    // The four sides and the near plane (clip z >= 0), each facing in.
    let planes = [
        rows[3] + rows[0],
        rows[3] - rows[0],
        rows[3] + rows[1],
        rows[3] - rows[1],
        rows[2],
    ]
    .map(|plane: Vec4| plane / plane.truncate().length().max(1e-12));
    let volumes: Vec<(Vec3, f32, f32)> = view
        .volumes
        .iter()
        .take(MAX_FOG_VOLUMES)
        .filter(|volume| volume.fog.density > 0.0)
        .map(|volume| {
            let (centre, radius) = volume.bounds();
            (centre, radius, volume.fog.density)
        })
        .collect();
    let mut kept: Vec<(bool, f32, FogBeam)> = sources
        .iter()
        .filter_map(|source| {
            // A light whose shaft is turned off draws none.
            if source.volumetric <= 0.0 {
                return None;
            }
            let sphere = cone_sphere(
                source.apex,
                source.direction,
                source.cos_outer,
                source.range,
            );
            let (centre, radius) = sphere;
            if planes
                .iter()
                .any(|plane| plane.truncate().dot(centre) + plane.w < -radius)
            {
                return None;
            }
            // The most fog anywhere in the sphere: the height fog at its lowest point, where
            // it is thickest, and every volume that reaches into it.
            let fog = &view.fog;
            let lowest = centre.y - radius;
            let mut density = fog.density.max(0.0)
                * (-((lowest - fog.height) * fog.falloff.max(0.0)).max(0.0)).exp();
            for &(volume, reach, thickness) in &volumes {
                if volume.distance(centre) < reach + radius {
                    density += thickness;
                }
            }
            if density <= BEAM_MIN_DENSITY {
                return None;
            }
            let carried = source.apex.distance(view.camera) < CARRIED;
            let score = beam_score(source, sphere, view.camera, density) * source.volumetric;
            Some((
                carried,
                score,
                FogBeam {
                    light: source.light,
                    cos_outer: source.cos_outer,
                    sphere,
                    apex: source.apex,
                    axis: source.direction,
                    range: source.range,
                    volumetric: source.volumetric,
                    fade: near_fade(source.radius, carried),
                },
            ))
        })
        .collect();
    kept.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(b.1.total_cmp(&a.1))
            .then(a.2.light.cmp(&b.2.light))
    });
    kept.truncate(MAX_FOG_BEAMS);
    kept.into_iter().map(|(.., beam)| beam).collect()
}

/// How bright a beam is at the camera ([`select_beams`]), in candela per square metre: the
/// lamp seen down its cone, plus the light its shaft can scatter towards the camera through
/// air of `density`.
fn beam_score(source: &BeamSource, sphere: (Vec3, f32), camera: Vec3, density: f32) -> f32 {
    let to_camera = camera - source.apex;
    let distance = to_camera.length().max(1e-3);
    let along = to_camera.dot(source.direction) / distance;
    let cone = ((along - source.cos_outer) / (source.cos_inner - source.cos_outer).max(1e-4))
        .clamp(0.0, 1.0);
    let range = source.range.max(1e-3);
    let window = (1.0 - (distance / range).powi(2)).clamp(0.0, 1.0).powi(2);
    let direct = source.intensity * cone * cone * window / distance.max(0.1).powi(2);
    let solid_angle = std::f32::consts::TAU * (1.0 - source.cos_outer.clamp(-1.0, 1.0));
    let nearest = (sphere.0.distance(camera) - sphere.1).max(0.0);
    let shaft = source.intensity * density * solid_angle * range / (nearest + 1.0).powi(2);
    direct + shaft
}

/// The froxel volumes, the three compute passes that fill them, and the pass that draws the
/// beams.
pub(crate) struct FogGpu {
    params: wgpu::Buffer,
    volumes: wgpu::Buffer,
    integrated: wgpu::TextureView,
    scatter_group: wgpu::BindGroup,
    resolve_groups: [wgpu::BindGroup; 2],
    integrate_groups: [wgpu::BindGroup; 2],
    pipelines: FogPipelines,
    /// Bound as group 0 while the integration runs. The frame group holds the integrated
    /// volume as a texture to read, and a dispatch may not both read a texture and write it;
    /// the integration does not need the frame group anyway, so it is given nothing.
    empty_group: wgpu::BindGroup,
    /// The layouts the pipelines were built against, kept so they can be rebuilt when the tier
    /// or the shader changes without touching the volumes. Rebuilding those would leave every
    /// bind group that holds them -- the frame's, the sky's -- pointing at a texture nothing
    /// writes any more.
    layouts: FogLayouts,
    /// Which of the two the last frame wrote.
    parity: usize,
    /// Whether a history worth reading exists.
    history: bool,
    /// How many beams this frame draws.
    beams: u32,
    /// This frame's beams, brightest first, as the binning pass and `fs_beams` read them.
    beam_records: wgpu::Buffer,
    /// A count for each tile and then each tile's run of beam indices, written by the binning
    /// pass (`cs_bin_beams`): as long as the frame's tiles and its capacity need.
    beam_lists: wgpu::Buffer,
    /// This frame's tiles across and down.
    beam_tiles: (u32, u32),
    /// How many beams a tile lists at most this frame.
    beam_capacity: u32,
    /// A smaller cap on that, for a test of what a full list keeps.
    beam_capacity_cap: Option<u32>,
    /// Whether the scene has any fog at all.
    pub enabled: bool,
    /// Whether a frame has had more than [`MAX_FOG_VOLUMES`], which is said once.
    warned: bool,
}

struct FogLayouts {
    scatter: wgpu::BindGroupLayout,
    resolve: wgpu::BindGroupLayout,
    integrate: wgpu::BindGroupLayout,
    beams: wgpu::BindGroupLayout,
    bin: wgpu::BindGroupLayout,
    empty: wgpu::BindGroupLayout,
}

struct FogPipelines {
    scatter: wgpu::ComputePipeline,
    resolve: wgpu::ComputePipeline,
    integrate: wgpu::ComputePipeline,
    bin: wgpu::ComputePipeline,
    beams: wgpu::RenderPipeline,
}

impl FogPipelines {
    fn new(
        device: &wgpu::Device,
        frame_layout: &wgpu::BindGroupLayout,
        layouts: &FogLayouts,
        shader: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee fog shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(shader)),
        });
        let layout =
            |label: &str, first: &wgpu::BindGroupLayout, second: &wgpu::BindGroupLayout| {
                device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some(label),
                    bind_group_layouts: &[Some(first), Some(second)],
                    immediate_size: 0,
                })
            };
        let compute = |label: &str,
                       first: &wgpu::BindGroupLayout,
                       second: &wgpu::BindGroupLayout,
                       entry_point: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&layout(label, first, second)),
                module: &module,
                entry_point: Some(entry_point),
                compilation_options: match entry_point {
                    "cs_resolve" => crate::shader::unzeroed_workgroup_memory(),
                    // The beams' bins start at nothing.
                    _ => Default::default(),
                },
                cache,
            })
        };
        let beams = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee fog beams"),
            layout: Some(&layout("ackee fog beams", frame_layout, &layouts.beams)),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_beams"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_beams"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::post::HDR_FORMAT,
                    // Added to what the surfaces left: the shaft is light the air sends the
                    // camera on top of whatever is behind it, already dimmed by the air in
                    // front of it.
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache,
        });
        Self {
            scatter: compute(
                "ackee fog scattering",
                frame_layout,
                &layouts.scatter,
                "cs_scatter",
            ),
            resolve: compute(
                "ackee fog resolve",
                frame_layout,
                &layouts.resolve,
                "cs_resolve",
            ),
            integrate: compute(
                "ackee fog integration",
                &layouts.empty,
                &layouts.integrate,
                "cs_integrate",
            ),
            bin: compute(
                "ackee fog beam binning",
                &layouts.empty,
                &layouts.bin,
                "cs_bin_beams",
            ),
            beams,
        }
    }
}

impl FogGpu {
    pub fn new(
        device: &wgpu::Device,
        frame_layout: &wgpu::BindGroupLayout,
        shader: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let volume = |label| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: froxels().0,
                    height: froxels().1,
                    depth_or_array_layers: froxels().2,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: FORMAT,
                usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let view = |texture: &wgpu::Texture| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D3),
                ..Default::default()
            })
        };
        let scatter_textures = [
            volume("ackee fog scattering a"),
            volume("ackee fog scattering b"),
        ];
        let current_texture = volume("ackee fog scattering this frame");
        let integrated_texture = volume("ackee fog integrated");
        let scatter = [view(&scatter_textures[0]), view(&scatter_textures[1])];
        let current = view(&current_texture);
        let integrated = view(&integrated_texture);

        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee fog params"),
            size: size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let volumes = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee fog volumes"),
            size: (size_of::<VolumeUniform>() * MAX_FOG_VOLUMES) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee fog sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let compute = wgpu::ShaderStages::COMPUTE;
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        };
        let storage_texture = wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: FORMAT,
            view_dimension: wgpu::TextureViewDimension::D3,
        };
        let sampled_3d = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D3,
            multisampled: false,
        };
        let uniform = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let storage_buffer = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let scene_depth = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        // A layout per pass, because a pass may not read the volume it is writing: the first
        // writes this frame's scattering, the second reads it and last frame's and writes the
        // blend, the third reads that and writes the integrated volume. The beams read the
        // integrated volume through the frame group, and the scene's depth through their own;
        // the pass that bins them reads the depth too, and writes the tiles' lists they read.
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let layouts = FogLayouts {
            scatter: layout(
                "ackee fog scattering",
                &[
                    entry(0, compute, uniform),
                    entry(1, compute, storage_buffer),
                    entry(7, compute, storage_texture),
                ],
            ),
            resolve: layout(
                "ackee fog resolve",
                &[
                    entry(0, compute, uniform),
                    entry(8, compute, sampled_3d),
                    entry(2, compute, storage_texture),
                    entry(3, compute, sampled_3d),
                    entry(
                        4,
                        compute,
                        wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    ),
                ],
            ),
            integrate: layout(
                "ackee fog integration",
                &[
                    entry(0, compute, uniform),
                    entry(5, compute, storage_texture),
                    entry(6, compute, sampled_3d),
                ],
            ),
            beams: layout(
                "ackee fog beams",
                &[
                    entry(0, fragment, uniform),
                    entry(1, fragment, storage_buffer),
                    entry(9, fragment, scene_depth),
                    entry(10, fragment, storage_buffer),
                    entry(11, fragment, storage_buffer),
                ],
            ),
            bin: layout(
                "ackee fog beam binning",
                &[
                    entry(0, compute, uniform),
                    entry(9, compute, scene_depth),
                    entry(10, compute, storage_buffer),
                    entry(
                        12,
                        compute,
                        wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: false },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                    ),
                ],
            ),
            empty: layout("ackee fog (nothing)", &[]),
        };

        let texture = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let scatter_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee fog scattering"),
            layout: &layouts.scatter,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: volumes.as_entire_binding(),
                },
                texture(7, &current),
            ],
        });
        let resolve_groups = std::array::from_fn(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee fog resolve"),
                layout: &layouts.resolve,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: params.as_entire_binding(),
                    },
                    texture(8, &current),
                    texture(2, &scatter[i]),
                    texture(3, &scatter[1 - i]),
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                ],
            })
        });
        let integrate_groups = std::array::from_fn(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee fog integration"),
                layout: &layouts.integrate,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: params.as_entire_binding(),
                    },
                    texture(5, &integrated),
                    texture(6, &scatter[i]),
                ],
            })
        });
        let empty_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee fog (nothing)"),
            layout: &layouts.empty,
            entries: &[],
        });
        let beam_records = beam_buffer(device, "ackee fog beams", 0, 0);
        let beam_lists = beam_buffer(device, "ackee fog beam tiles", 0, 0);
        Self {
            pipelines: FogPipelines::new(device, frame_layout, &layouts, shader, cache),
            empty_group,
            layouts,
            params,
            volumes,
            integrated,
            scatter_group,
            resolve_groups,
            integrate_groups,
            parity: 0,
            history: false,
            beams: 0,
            beam_records,
            beam_lists,
            beam_tiles: (1, 1),
            beam_capacity: 0,
            beam_capacity_cap: None,
            enabled: false,
            warned: false,
        }
    }

    /// The volumes a frame keeps: all of them up to [`MAX_FOG_VOLUMES`], and past it the ones
    /// nearest the camera, in the frame's order. Says so the first time it happens.
    pub fn select<'a>(
        &mut self,
        volumes: &'a [PlacedFogVolume],
        camera: Vec3,
    ) -> Cow<'a, [PlacedFogVolume]> {
        if volumes.len() > MAX_FOG_VOLUMES && !self.warned {
            self.warned = true;
            ackee_core::log::warn!(
                volumes = volumes.len(),
                limit = MAX_FOG_VOLUMES,
                "more fog volumes than a frame holds; the ones nearest the camera are kept"
            );
        }
        crate::clustered::nearest_kept(volumes, MAX_FOG_VOLUMES, |volume| {
            let (centre, radius) = volume.bounds();
            (centre.distance(camera) - radius).max(0.0)
        })
    }

    /// Rebuilds the pipelines, for a shader reload or a change of tier. The volumes and every
    /// group that holds them are left alone.
    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        frame_layout: &wgpu::BindGroupLayout,
        shader: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        self.pipelines = FogPipelines::new(device, frame_layout, &self.layouts, shader, cache);
        // A change of tier changes what the frame group means, and a history from the other
        // tier is not this one's.
        self.history = false;
    }

    /// The integrated volume the shading reads.
    ///
    /// Always the real one, even with no fog in the scene: whether there is any is a number in
    /// the frame uniform, and a texture that never changes is one fewer reason to rebuild
    /// every bind group that holds it. An unfilled volume is never read, because the number
    /// says not to.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.integrated
    }

    /// How many beams this frame draws.
    pub fn beams(&self) -> u32 {
        self.beams
    }

    /// How many beams a tile lists at most this frame.
    pub fn beam_capacity(&self) -> u32 {
        self.beam_capacity
    }

    /// Caps a tile's list below what the device holds, or lifts the cap: for a test of what a
    /// full list keeps.
    pub fn set_beam_capacity_cap(&mut self, cap: Option<u32>) {
        self.beam_capacity_cap = cap;
    }

    /// Writes this frame's parameters, its volumes and its beams, and picks which volume to
    /// write into.
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, frame: &FogFrame<'_>) {
        self.parity = 1 - self.parity;
        let settings = frame.settings;
        // The beams' tiles, and how long each one's list is: as long as this frame's beams
        // (rounded up to a power of two, so that one more lamp does not reallocate), up to what
        // one storage binding holds for this many tiles (`beams_per_tile`).
        let beams = frame.beams.len().min(MAX_FOG_BEAMS);
        let tiles = beam_tiles(frame.size);
        let binding = device
            .limits()
            .max_storage_buffer_binding_size
            .min(crate::renderer::CLASSIC_STORAGE_BINDING);
        let mut capacity = (beams as u32)
            .next_power_of_two()
            .min(beams_per_tile(binding, tiles.0 * tiles.1));
        if let Some(cap) = self.beam_capacity_cap {
            capacity = capacity.min(cap.max(1));
        }
        if beams > 0 {
            let lists = 4 * u64::from(tiles.0 * tiles.1) * (1 + u64::from(capacity));
            if self.beam_lists.size() < lists {
                self.beam_lists = beam_buffer(device, "ackee fog beam tiles", lists, 1);
            }
            let records: Vec<BeamRecord> = frame.beams[..beams]
                .iter()
                .map(|beam| {
                    let narrow = beam.cos_outer >= NARROW_CONE;
                    let tan = (1.0 - beam.cos_outer * beam.cos_outer).max(0.0).sqrt()
                        / beam.cos_outer.max(1e-6);
                    BeamRecord {
                        sphere: beam.sphere.0.extend(beam.sphere.1).to_array(),
                        apex: beam.apex.extend(if narrow { tan } else { -1.0 }).to_array(),
                        axis: beam.axis.extend(beam.range.max(1e-3)).to_array(),
                        light: beam.light,
                        cos_outer: beam.cos_outer,
                        volumetric: beam.volumetric,
                        fade: beam.fade,
                    }
                })
                .collect();
            let bytes = std::mem::size_of_val(records.as_slice()) as u64;
            if self.beam_records.size() < bytes {
                self.beam_records =
                    beam_buffer(device, "ackee fog beams", bytes, bytes.next_power_of_two());
            }
            queue.write_buffer(&self.beam_records, 0, bytemuck::cast_slice(&records));
        }
        self.beam_tiles = tiles;
        self.beam_capacity = capacity;
        // A Halton pair inside the froxel, so successive frames sample different parts of it
        // and the history blend adds them up. It is a function of the frame counter and
        // nothing else, so a replay repeats.
        let jitter = [
            halton(frame.frame + 1, 2) - 0.5,
            halton(frame.frame + 1, 3) - 0.5,
            halton(frame.frame + 1, 5) - 0.5,
        ];
        let params = Params {
            inverse_view_proj: frame.view_proj.inverse().to_cols_array_2d(),
            previous_view_proj: frame
                .previous_view_proj
                .unwrap_or(frame.view_proj)
                .to_cols_array_2d(),
            camera: frame.camera.extend(FOG_DISTANCE).to_array(),
            fog: [
                settings.density.max(0.0),
                settings.height,
                settings.falloff.max(0.0),
                settings.anisotropy.clamp(-0.9, 0.9),
            ],
            albedo: [
                settings.albedo[0],
                settings.albedo[1],
                settings.albedo[2],
                match self.history {
                    true => HISTORY_BLEND,
                    false => 0.0,
                },
            ],
            // Where this frame's samples along a beam sit in their steps: the pixel moves them
            // about too, and the frame counter moves every pixel's from one frame to the next.
            jitter: [jitter[0], jitter[1], jitter[2], halton(frame.frame + 1, 7)],
            counts: [
                frame.volumes.len().min(MAX_FOG_VOLUMES) as u32,
                u32::from(self.history),
                // A camera that has not moved since last frame: each froxel's history is the
                // texel it already has, read as it is (`fog.wgsl` says why this is not left to
                // the reprojection).
                u32::from(frame.previous_view_proj == Some(frame.camera_view_proj)),
                beams as u32,
            ],
            beam_tiles: [tiles.0, tiles.1, capacity, 0],
        };
        self.beams = params.counts[3];
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));

        // Only the volumes there are: the shader reads no further than the count above, and
        // the clusters list none past it.
        let mut volumes = vec![VolumeUniform::default(); frame.volumes.len().min(MAX_FOG_VOLUMES)];
        for (slot, placed) in frame.volumes.iter().take(MAX_FOG_VOLUMES).enumerate() {
            volumes[slot] = VolumeUniform {
                world_to_local: placed.transform.inverse().to_cols_array_2d(),
                shape: placed
                    .half_extents
                    .extend(f32::from(u8::from(placed.sphere)))
                    .to_array(),
                fog: [
                    placed.fog.density.max(0.0),
                    placed.fog.height,
                    placed.fog.anisotropy.clamp(-0.9, 0.9),
                    placed.blend.max(1e-3),
                ],
                albedo: [
                    placed.fog.albedo[0],
                    placed.fog.albedo[1],
                    placed.fog.albedo[2],
                    0.0,
                ],
            };
        }
        if !volumes.is_empty() {
            queue.write_buffer(&self.volumes, 0, bytemuck::cast_slice(&volumes));
        }
        self.history = true;
    }

    /// Fills the froxels, blends them with last frame's and integrates them.
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder, frame_bind_group: &wgpu::BindGroup) {
        let grid = froxels();
        let groups = (grid.0.div_ceil(8), grid.1.div_ceil(8));
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee fog"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipelines.scatter);
        pass.set_bind_group(0, frame_bind_group, &[]);
        pass.set_bind_group(1, &self.scatter_group, &[]);
        pass.dispatch_workgroups(groups.0, groups.1, 1);
        pass.set_pipeline(&self.pipelines.resolve);
        pass.set_bind_group(1, &self.resolve_groups[self.parity], &[]);
        pass.dispatch_workgroups(groups.0, groups.1, grid.2.div_ceil(4));
        pass.set_pipeline(&self.pipelines.integrate);
        pass.set_bind_group(0, &self.empty_group, &[]);
        pass.set_bind_group(1, &self.integrate_groups[self.parity], &[]);
        pass.dispatch_workgroups(groups.0, groups.1, 1);
    }

    /// Bins the beams into the screen's tiles, then adds their shafts to `target`, in front of
    /// the scene whose depth is `depth`. After [`FogGpu::record`], whose integrated volume they
    /// are dimmed by.
    pub fn record_beams(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame_bind_group: &wgpu::BindGroup,
        target: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) {
        if self.beams == 0 {
            return;
        }
        // The depth target is the frame graph's and can change from one frame to the next, and
        // the lists grow with the frame's beams, so the groups that hold them are made where
        // they are used.
        fn buffer(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            }
        }
        let depth = || wgpu::BindGroupEntry {
            binding: 9,
            resource: wgpu::BindingResource::TextureView(depth),
        };
        let bin_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee fog beam binning"),
            layout: &self.layouts.bin,
            entries: &[
                buffer(0, &self.params),
                depth(),
                buffer(10, &self.beam_records),
                buffer(12, &self.beam_lists),
            ],
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee fog beams"),
            layout: &self.layouts.beams,
            entries: &[
                buffer(0, &self.params),
                buffer(1, &self.volumes),
                depth(),
                buffer(10, &self.beam_records),
                buffer(11, &self.beam_lists),
            ],
        });
        {
            // A workgroup a tile: which beams reach it, in the frame's order.
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee fog beam binning"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipelines.bin);
            pass.set_bind_group(0, &self.empty_group, &[]);
            pass.set_bind_group(1, &bin_group, &[]);
            pass.dispatch_workgroups(self.beam_tiles.0, self.beam_tiles.1, 1);
        }
        let mut pass = encoder.begin_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee fog beams"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipelines.beams);
        pass.set_bind_group(0, frame_bind_group, &[]);
        pass.set_bind_group(1, &group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// A storage buffer for the beams of `bytes`, at least `at_least` long (and never empty).
fn beam_buffer(device: &wgpu::Device, label: &str, bytes: u64, at_least: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: bytes.max(at_least).max(16).next_multiple_of(4),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// The Halton sequence's `index`-th value in `base`.
fn halton(mut index: u32, base: u32) -> f32 {
    let mut result = 0.0;
    let mut fraction = 1.0 / base as f32;
    while index > 0 {
        result += fraction * (index % base) as f32;
        index /= base;
        fraction /= base as f32;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fog_is_off_until_a_scene_asks_for_it() {
        assert!(!FogSettings::default().any());
        assert!(
            FogSettings {
                density: 0.02,
                ..Default::default()
            }
            .any()
        );
    }

    /// A camera at the origin looking down -Z, 90 degrees across, in a light fog.
    fn view(volumes: &[PlacedFogVolume]) -> BeamView<'_> {
        let projection =
            ackee_core::math::camera::rh::proj::directx::perspective(1.2, 1.0, 0.1, 100.0);
        BeamView {
            camera: Vec3::ZERO,
            view_proj: projection,
            fog: FogSettings {
                density: 0.02,
                falloff: 0.0,
                ..Default::default()
            },
            volumes,
        }
    }

    /// A street lamp: 70,000 cd, pointing down, 28/46 degrees, 12 m.
    fn lamp(light: u32, apex: Vec3, intensity: f32) -> BeamSource {
        BeamSource {
            light,
            apex,
            direction: Vec3::NEG_Y,
            cos_inner: 28f32.to_radians().cos(),
            cos_outer: 46f32.to_radians().cos(),
            range: 12.0,
            intensity,
            radius: 0.0,
            volumetric: 1.0,
        }
    }

    fn lights(beams: &[FogBeam]) -> Vec<u32> {
        beams.iter().map(|beam| beam.light).collect()
    }

    #[test]
    fn every_spot_light_in_view_with_fog_along_it_is_a_beam() {
        // A hundred lamps down a street ahead, where eight used to be the most.
        let sources: Vec<BeamSource> = (0..100)
            .map(|i| {
                lamp(
                    i,
                    Vec3::new(
                        if i % 2 == 0 { -4.0 } else { 4.0 },
                        4.6,
                        -3.0 - i as f32 * 2.0,
                    ),
                    70000.0,
                )
            })
            .collect();
        let beams = select_beams(&sources, &view(&[]));
        assert_eq!(beams.len(), 100);
        // One behind the camera, one far off to the side, and one in air with no fog in it.
        let behind = lamp(100, Vec3::new(0.0, 4.6, 40.0), 70000.0);
        let aside = lamp(101, Vec3::new(200.0, 4.6, -10.0), 70000.0);
        let high = lamp(102, Vec3::new(0.0, 150.0, -300.0), 70000.0);
        let mut clear = view(&[]);
        clear.fog.falloff = 0.5;
        clear.fog.height = 0.0;
        assert!(select_beams(&[behind, aside], &view(&[])).is_empty());
        assert!(select_beams(&[high], &clear).is_empty());
        // A fog volume round it brings the high one back.
        let volume = PlacedFogVolume {
            transform: Mat4::from_translation(Vec3::new(0.0, 145.0, -300.0)),
            half_extents: Vec3::splat(4.0),
            sphere: true,
            blend: 1.0,
            fog: FogSettings {
                density: 0.05,
                ..Default::default()
            },
        };
        let volumes = [volume];
        let mut foggy = view(&volumes);
        foggy.fog = clear.fog;
        assert_eq!(lights(&select_beams(&[high], &foggy)), [102]);
    }

    #[test]
    fn the_brightest_at_the_camera_come_first() {
        let sources = [
            lamp(0, Vec3::new(0.0, 4.6, -30.0), 70000.0),
            lamp(1, Vec3::new(0.0, 4.6, -10.0), 70000.0),
            lamp(2, Vec3::new(0.0, 4.6, -30.0), 700000.0),
            lamp(3, Vec3::new(3.0, 4.6, -10.0), 70000.0),
            lamp(4, Vec3::new(-3.0, 4.6, -10.0), 70000.0),
        ];
        // Nearer first at the same intensity, brighter first at the same distance, and a tie
        // (3 and 4 are each other's mirror image) to the earlier light. A lamp ten times as
        // bright three times as far off still comes after the near ones: its shaft is further
        // away, and the fog term falls with the square of that.
        assert_eq!(lights(&select_beams(&sources, &view(&[]))), [1, 3, 4, 2, 0]);
        // Repeatable: the same frame gives the same order.
        assert_eq!(
            select_beams(&sources, &view(&[])),
            select_beams(&sources, &view(&[]))
        );
    }

    #[test]
    fn the_flashlight_and_the_lighthouse_lead_every_list() {
        // Forty street lamps near the camera, a lighthouse's 110-million-candela beam turning
        // 200 m off, and a dim torch the camera carries.
        let mut sources: Vec<BeamSource> = (0..40)
            .map(|i| {
                lamp(
                    i,
                    Vec3::new((i % 5) as f32 * 3.0 - 6.0, 4.6, -4.0 - (i / 5) as f32 * 3.0),
                    70000.0,
                )
            })
            .collect();
        sources.push(BeamSource {
            light: 40,
            apex: Vec3::new(-50.0, 36.0, -200.0),
            direction: Vec3::new(1.0, -0.05, 0.3).normalize(),
            cos_inner: 1.6f32.to_radians().cos(),
            cos_outer: 4.5f32.to_radians().cos(),
            range: 400.0,
            intensity: 1.1e8,
            radius: 0.5,
            volumetric: 1.0,
        });
        sources.push(BeamSource {
            light: 41,
            apex: Vec3::new(0.25, -0.3, 0.0),
            direction: Vec3::NEG_Z,
            cos_inner: 14f32.to_radians().cos(),
            cos_outer: 28f32.to_radians().cos(),
            range: 30.0,
            intensity: 2000.0,
            radius: 0.03,
            volumetric: 0.3,
        });
        let beams = select_beams(&sources, &view(&[]));
        assert_eq!(beams.len(), 42);
        // The torch leads even with its shaft turned down to 0.3.
        assert_eq!(lights(&beams[..2]), [41, 40], "{:?}", lights(&beams));
        // Its shaft fades in over the two metres in front of the viewer, the lighthouse's over
        // four of its lamp's radii, and a street lamp's with no radius not at all.
        assert_eq!(beams[0].fade, 2.0);
        assert_eq!(beams[1].fade, 2.0);
        assert_eq!(beams[2].fade, 0.0);
        // Turned off, the torch has no shaft.
        sources[41].volumetric = 0.0;
        assert_eq!(lights(&select_beams(&sources, &view(&[]))[..1]), [40]);
        assert_eq!(select_beams(&sources, &view(&[])).len(), 41);
    }

    #[test]
    fn a_tile_holds_every_beam_under_a_128_mib_binding_up_to_4k() {
        let binding = 128 << 20;
        let tiles = |size| {
            let (x, y) = beam_tiles(size);
            x * y
        };
        assert_eq!(beams_per_tile(binding, tiles((1600, 900))), 4096);
        assert_eq!(beams_per_tile(binding, tiles((3840, 2160))), 4096);
        assert_eq!(beams_per_tile(binding, tiles((7680, 4320))), 1034);
    }

    #[test]
    fn a_cone_sphere_holds_its_cone() {
        for degrees in [2.0f32, 20.0, 44.0, 46.0, 70.0, 89.0, 120.0] {
            let cos = degrees.to_radians().cos();
            let (centre, radius) = cone_sphere(Vec3::ZERO, Vec3::NEG_Y, cos, 10.0);
            // The apex, the tip of the cap and the rim of the cap.
            let sin = degrees.to_radians().sin().max(0.0);
            let rim = Vec3::new(sin * 10.0, -cos.max(-1.0) * 10.0, 0.0);
            for point in [Vec3::ZERO, Vec3::NEG_Y * 10.0, rim] {
                assert!(
                    centre.distance(point) <= radius * 1.0001 + 1e-4,
                    "{degrees} degrees: {point} is outside the sphere {centre} {radius}"
                );
            }
        }
    }

    #[test]
    fn the_jitter_repeats_for_the_same_frame_and_moves_between_frames() {
        let at = |frame: u32| halton(frame + 1, 2);
        assert_eq!(at(7), at(7));
        assert_ne!(at(7), at(8));
        for frame in 0..64 {
            assert!((0.0..1.0).contains(&at(frame)));
        }
    }
}
