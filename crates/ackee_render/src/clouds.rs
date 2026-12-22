//! Volumetric clouds: the deck overhead, the shadow it throws on the ground, and the noise
//! both are cut out of.
//!
//! One [`CloudsFrame`] a frame ([`Renderer::set_clouds`](crate::Renderer::set_clouds)) says how
//! much of the sky is covered, what wind is carrying it and whether a bolt is lighting it from
//! inside; the renderer does the rest. `None` -- or a coverage of zero, or a scene with no
//! procedural sky for the deck to hang in -- is the feature switched off entirely: no passes,
//! no target, no cloud term in any shader, so a scene without clouds draws the frame it drew
//! before there were any, byte for byte.
//!
//! **Three things make a cloud here, and they are separate on purpose.**
//!
//! 1. The **weather map** ([`shaders/common/clouds.wgsl`](../src/shaders/common/clouds.wgsl)):
//!    how much of the sky is cloud over each point of ground, as three octaves of Perlin
//!    gradient noise, thresholded by the weather's `cloud_cover` and scrolled by its wind. It
//!    is a *function*,
//!    evaluated by five shaders, and it holds no texture at all -- which is what lets the
//!    forward pass on a tier with no binding to spare ask the same question the ray march asks
//!    and get the same answer.
//! 2. The **shape and detail volumes** ([`shaders/cloud_noise.wgsl`](../src/shaders/cloud_noise.wgsl)):
//!    Perlin-Worley and Worley, generated once at startup by a fragment pass a slice at a
//!    time. They carve the billows out of a column the weather map has already called cloudy.
//! 3. The **slab**: a flat layer between [`CloudSettings::bottom`] and [`CloudSettings::top`].
//!    Not a shell around the planet -- a shell is right at the horizon and wrong everywhere a
//!    game is played, and the atmosphere's own tables put the air's curve back in behind the
//!    deck.
//!
//! **Per tier** (ADR 0015, `docs/adr/0015-render-graph-and-tiers.md`):
//!
//! - **Full:** a ray march at quarter resolution ([`MARCH_SCALE`]) with temporal reprojection,
//!   forty steps through the slab with double-length strides through clear air, lit by the
//!   sun through a six-step light ray with a four-octave multiple-scattering approximation,
//!   ambient from the sky-view table, and a lightning flash lighting the deck from inside. The
//!   shape volume is [`SHAPE_SIZE_FULL`]³ and there is a [`DETAIL_SIZE`]³ detail volume over it.
//! - **Downlevel:** one crossing of the slab's middle at the same quarter resolution, shaded
//!   from the same weather map and the same shape volume (at [`SHAPE_SIZE_DOWNLEVEL`]³, and no
//!   detail volume) with a lit-and-shadowed gradient taken from the map a step towards the
//!   sun. No march, no history, no compute pass anywhere -- the volumes are fragment passes
//!   precisely so that this tier can have them.
//! - **Both:** the same [`SHADOW_SIZE`]² cloud shadow map, rendered by the same shader from
//!   the same field, so the two tiers' maps agree by construction rather than by luck. The
//!   Full tier binds it in the frame group and samples it; the Downlevel tier has no sampled
//!   texture left to bind it with (`tests/binding_budget.rs`) and evaluates the same function
//!   per pixel instead.
//!
//! **Repeating.** The volumes are a function of their texels and nothing else, the scroll is
//! `seconds * wind`, and the march's jitter is hashed from the tick -- so the same tick draws
//! the same deck. The one thing that is not a function of the tick is the history buffer, and
//! this module answers that by not marching at all when neither the tick nor the camera has
//! moved: the target from last time is already the right answer for this frame, which is both
//! exactly repeatable and free.

use crate::graph::BeginPass as _;
use std::borrow::Cow;

use ackee_core::math::{Mat4, Vec3};
use bytemuck::{Pod, Zeroable};

use crate::caps::{RenderCaps, Tier};

/// The shape volume's size on the Full tier, in texels a side. Four megabytes of `Rgba8Unorm`,
/// which is a texture, not a budget.
pub const SHAPE_SIZE_FULL: u32 = 128;
/// And on the Downlevel tier, which draws a flat layer out of it and has no march to feed.
/// Eight times fewer texels, which matters most where it is generated: a WebGL2-class device
/// is often a software rasterizer in CI, and two million fragments of Perlin-Worley at startup
/// is a wait a player would notice.
pub const SHAPE_SIZE_DOWNLEVEL: u32 = 64;
/// The detail volume's size. Full tier only.
pub const DETAIL_SIZE: u32 = 32;
/// How wide the shape volume tiles, in metres: the size of a whole billow field before it
/// repeats.
pub const SHAPE_TILE_METRES: f32 = 6000.0;
/// And the detail volume, which is the wisps at a cloud's edge.
pub const DETAIL_TILE_METRES: f32 = 400.0;
/// How wide a cloud *feature* is, in metres: the wavelength of the weather map's lowest
/// octave, so this is the size of a weather system rather than of a cloud.
pub const FEATURE_METRES: f32 = 3000.0;

/// The cloud shadow map, in texels a side.
pub const SHADOW_SIZE: u32 = 512;
/// How much ground it covers, in metres on a side. Four kilometres at eight metres a texel:
/// wider than any shadow cascade, because a cloud's shadow is the one shadow that matters at
/// the far end of a valley.
pub const SHADOW_EXTENT: f32 = 4096.0;
/// The map's centre is snapped to this, in metres, so that it does not swim as the camera
/// moves. A whole number of texels.
pub const SHADOW_CELL: f32 = 64.0;

/// How much of the frame's width and height the ray march covers: a quarter of the pixels.
pub const MARCH_SCALE: u32 = 2;
/// How much of last frame's march a pixel keeps. High, because a cloud moves slowly and the
/// jitter it smooths away is the whole reason the march can afford forty steps.
pub const HISTORY_BLEND: f32 = 0.85;

/// The deck's default bottom and top, in metres above the world's origin.
pub const DEFAULT_BOTTOM: f32 = 1500.0;
/// See [`DEFAULT_BOTTOM`].
pub const DEFAULT_TOP: f32 = 4000.0;
/// How much of the light a metre of *solid* cloud takes, by default.
///
/// Solid is the word that matters. A cumulus core is very nearly opaque -- a player cannot see
/// the sun's shape through the middle of one, only through its thin edge -- and a bit over one
/// per cent a metre through the several hundred metres of a core is exactly that. It has to be comfortably
/// past opaque rather than only just: the sun's disc is fourteen thousand times as bright as
/// the sun's own number (its irradiance over the solid angle it subtends), so a deck that is
/// marginally opaque is a deck the sun blazes through. What keeps a *shadow* under a
/// broken sky from being equally black is that the shadow map measures a column rather than a
/// core, and multiplies this by how much of a column is cloud (`CLOUD_COLUMN_FILL` in
/// `common/clouds.wgsl`).
pub const DEFAULT_DENSITY: f32 = 0.012;

const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const NOISE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// How a scene's `volumetric_clouds` section describes its deck.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloudSettings {
    /// The deck's bottom and top, in metres above the world's origin.
    pub bottom: f32,
    pub top: f32,
    /// How much of the light a metre of solid cloud takes ([`DEFAULT_DENSITY`]).
    pub density: f32,
    /// How fine the billows are, as a multiple of the default: above one is smaller clouds
    /// with more of them, below one is a softer, larger sky.
    pub detail: f32,
    /// How deep the billows cut, 0 to 1: 0 is a smooth deck lit evenly by the sky, 1 one whose
    /// edges are eaten into and whose shape the sun models, over a grey base.
    pub billow: f32,
    /// How fast the deck is carried by the weather's wind, as a multiple of the wind itself.
    /// A cloud five hundred metres up does not travel at the speed the grass is bending at.
    pub wind_scale: f32,
    /// Whether the deck throws a shadow on the ground.
    pub shadow: bool,
    /// Whether the deck is marched against the scene ([`crate::smoke`]) instead of painted on
    /// the sky, for a camera that flies among the clouds.
    pub fly_through: bool,
}

impl Default for CloudSettings {
    fn default() -> Self {
        Self {
            bottom: DEFAULT_BOTTOM,
            top: DEFAULT_TOP,
            density: DEFAULT_DENSITY,
            detail: 1.0,
            billow: 0.0,
            wind_scale: 0.35,
            shadow: true,
            fly_through: false,
        }
    }
}

/// The clouds a frame is drawn under.
///
/// Given to the renderer once a frame with [`Renderer::set_clouds`](crate::Renderer::set_clouds).
/// The settings come from the scene's `volumetric_clouds` section and everything else comes
/// from the weather, which is why they arrive together: what the deck is made of is the
/// scene's business and how much of it there is today is the weather's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloudsFrame {
    pub settings: CloudSettings,
    /// How much of the sky is covered, 0 to 1. Zero is the whole feature off.
    pub coverage: f32,
    /// How hard it is raining through the deck, 0 to 1: a raining cloud is taller and darker.
    pub precipitation: f32,
    /// The wind carrying the deck, in metres a second. The frame's own wind; how much of it
    /// the clouds take is [`CloudSettings::wind_scale`].
    pub wind: Vec3,
    /// The seconds on the weather's clock, which is what the scroll is measured along.
    pub seconds: f32,
    /// A lightning flash lighting the deck from inside: where it is, and how hard.
    pub flash: Option<(Vec3, f32)>,
    /// The seed the weather map is offset by, so two scenes with one seed see one sky.
    pub seed: u64,
    /// The fixed tick this frame is drawn at. Two frames on one tick jitter the march the same
    /// way, and a frame whose tick and camera have not moved is not marched again at all.
    pub tick: u64,
}

impl Default for CloudsFrame {
    fn default() -> Self {
        Self {
            settings: CloudSettings::default(),
            coverage: 0.0,
            precipitation: 0.0,
            wind: Vec3::ZERO,
            seconds: 0.0,
            flash: None,
            seed: 0,
            tick: 0,
        }
    }
}

impl CloudsFrame {
    /// Whether there is a deck at all: a coverage at or below zero is the feature off.
    pub fn covered(&self) -> bool {
        self.coverage > 0.0 && self.coverage.is_finite()
    }

    /// How far the weather map has been carried, in metres. Wrapped into one tile of the
    /// feature lattice so that an hour of wind keeps the precision its phase needs -- the
    /// field repeats every [`FEATURE_METRES`] of the lowest octave, so a whole number of them
    /// is no movement at all.
    fn scroll(&self) -> [f32; 2] {
        let wind = self.wind * self.settings.wind_scale * self.seconds;
        let seed = self.seed as f64;
        let wrap = f64::from(FEATURE_METRES) * 8.0;
        let offset = |v: f32, salt: f64| {
            (f64::from(v) + (seed * salt).rem_euclid(wrap)).rem_euclid(wrap) as f32
        };
        [offset(wind.x, 0.618_033_988), offset(wind.z, 0.414_213_562)]
    }

    /// The four numbers `slab` carries, in every shader that has clouds.
    fn slab(&self) -> [f32; 4] {
        [
            self.settings.bottom,
            self.settings.top.max(self.settings.bottom + 1.0),
            self.settings.density.max(0.0),
            1.0,
        ]
    }

    fn weather(&self) -> [f32; 4] {
        let scroll = self.scroll();
        [
            scroll[0],
            scroll[1],
            FEATURE_METRES,
            self.coverage.clamp(0.0, 1.0),
        ]
    }

    fn detail(&self) -> [f32; 4] {
        let detail = self.settings.detail.clamp(0.1, 8.0);
        [
            detail / SHAPE_TILE_METRES,
            detail / DETAIL_TILE_METRES,
            self.precipitation.clamp(0.0, 1.0),
            self.seconds,
        ]
    }
}

/// The march's uniform. Must match `CloudUniform` in `clouds.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct MarchUniform {
    inverse_view_proj: [[f32; 4]; 4],
    previous_view_proj: [[f32; 4]; 4],
    slab: [f32; 4],
    weather: [f32; 4],
    detail: [f32; 4],
    flash: [f32; 4],
    sun: [f32; 4],
    sun_colour: [f32; 4],
    camera: [f32; 4],
    resolution: [f32; 4],
    flash_colour: [f32; 4],
}

/// The shadow map's. Must match `ShadowUniform` in `cloud_shadow.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct ShadowUniform {
    slab: [f32; 4],
    weather: [f32; 4],
    detail: [f32; 4],
    sun: [f32; 4],
    window: [f32; 4],
}

/// The debug view's. Must match `DebugUniform` in `cloud_debug.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct DebugUniform {
    view: [f32; 4],
}

/// The noise generator's. Must match `NoiseParams` in `cloud_noise.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct NoiseUniform {
    slice: [f32; 4],
}

/// The shaders the feature is built from.
pub(crate) struct CloudShaders<'a> {
    pub noise: &'a str,
    pub march: &'a str,
    pub shadow: &'a str,
    pub debug: &'a str,
}

/// What a frame tells the clouds about where the camera and the sun are.
pub(crate) struct CloudView {
    /// The view-projection the frame is drawn with, the temporal filter's jitter and all.
    pub view_proj: Mat4,
    /// The same without the jitter, which is what [`CloudView::previous_view_proj`] is.
    pub camera_view_proj: Mat4,
    pub previous_view_proj: Mat4,
    pub camera: Vec3,
    /// The direction towards the sun, and its colour times its intensity.
    pub sun: Vec3,
    pub sun_colour: [f32; 3],
    pub size: (u32, u32),
    /// Whether the scene has a procedural sky. A deck hangs in an atmosphere and reads the
    /// sky-view table for its ambient light; a scene with a cube-map sky, or none, has
    /// neither, and its clouds are switched off however much coverage the weather reports.
    pub sky: bool,
}

/// The deck, the shadow it throws, and everything drawn from them.
pub(crate) struct Clouds {
    /// What is overhead, or `None` for a clear sky -- which is the whole feature switched off.
    frame: Option<CloudsFrame>,
    /// The generated noise. Built once, in [`Clouds::new`], and never touched again.
    shape: wgpu::TextureView,
    detail: wgpu::TextureView,
    noise_sampler: wgpu::Sampler,
    clamp_sampler: wgpu::Sampler,

    /// The sky-view table the march reads for the deck's ambient light. A clone of the
    /// atmosphere's, kept so that the groups can be made again without asking for it.
    sky_view: wgpu::TextureView,
    march_uniform: wgpu::Buffer,
    march_layout: wgpu::BindGroupLayout,
    march_pipeline: wgpu::RenderPipeline,
    /// The quarter-resolution deck, and the copy of it the reprojection reads. They swap every
    /// frame that marches.
    targets: [wgpu::TextureView; 2],
    /// One bind group per history texture: group `n` reads target `1 - n`.
    march_groups: [wgpu::BindGroup; 2],
    /// Which of the two the last march wrote.
    current: usize,
    /// The size the targets were made for, and the size the frame is.
    target_size: (u32, u32),
    /// How many marches have been run since the targets were made, which is what the
    /// reprojection has to know before it reads a history that may hold nothing.
    marches: u64,
    /// Whether the targets have been made again since the sky was last pointed at them.
    targets_changed: bool,
    /// Whether the scene has a procedural sky for the deck to hang in.
    sky: bool,
    /// What the last march was for. A frame whose tick, camera and weather all match it is the
    /// same frame, and is not marched again.
    marched: Option<(u64, [u8; 64], CloudsFrame)>,

    shadow_uniform: wgpu::Buffer,
    shadow_pipeline: wgpu::RenderPipeline,
    shadow_group: wgpu::BindGroup,
    shadow_texture: wgpu::Texture,
    shadow_view: wgpu::TextureView,
    /// The snapped (-X, -Z) corner the map covers, and whether it holds anything.
    shadow_window: [f32; 4],

    debug_uniform: wgpu::Buffer,
    debug_pipeline: wgpu::RenderPipeline,
    debug_group: wgpu::BindGroup,

    /// The readback of the shadow map, for the tests and for anything that wants to know what
    /// the sun is doing outside the frame. `None` until one is asked for.
    readback: wgpu::Buffer,
}

impl Clouds {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        caps: &RenderCaps,
        shaders: &CloudShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let full = caps.tier == Tier::Full;
        let shape_size = match full {
            true => SHAPE_SIZE_FULL,
            false => SHAPE_SIZE_DOWNLEVEL,
        };
        let (shape, detail) = generate_noise(device, queue, shaders.noise, shape_size, full, cache);

        let noise_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee cloud noise sampler"),
            // Repeating on every axis, because the volumes tile and the march scrolls through
            // them for ever. This is the one sampler in the renderer that must not clamp.
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let clamp_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee cloud sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let uniform = |label, size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let march_uniform = uniform("ackee clouds", size_of::<MarchUniform>() as u64);
        let shadow_uniform = uniform("ackee cloud shadow", size_of::<ShadowUniform>() as u64);
        let debug_uniform = uniform("ackee cloud shadow debug", size_of::<DebugUniform>() as u64);

        let shadow_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee cloud shadow map"),
            size: wgpu::Extent3d {
                width: SHADOW_SIZE,
                height: SHADOW_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let shadow_view = shadow_texture.create_view(&Default::default());

        let march_layout = march_layout(device);
        let march_pipeline = march_pipeline(device, &march_layout, shaders.march, full, cache);
        // The sky-view table is pointed at properly by `set_sky_view`, which the renderer
        // calls whenever it rebuilds its frame group; a 1x1 black stands in until then, and
        // reads as a sky that lights nothing, which a renderer with no scene in it has.
        let sky_view = crate::environment::empty_texture(device, queue);
        let targets = march_targets(device, (1, 1));
        let march_groups = march_groups(
            device,
            &march_layout,
            &march_uniform,
            &noise_sampler,
            &clamp_sampler,
            &shape,
            &detail,
            &sky_view,
            &targets,
        );

        let shadow_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee cloud shadow layout"),
            entries: &[uniform_entry(0, wgpu::ShaderStages::FRAGMENT)],
        });
        let shadow_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee cloud shadow"),
            layout: &shadow_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: shadow_uniform.as_entire_binding(),
            }],
        });
        let shadow_pipeline = simple_pipeline(
            device,
            "ackee cloud shadow",
            &shadow_layout,
            shaders.shadow,
            "fs_cloud_shadow",
            SHADOW_FORMAT,
            cache,
        );

        let debug_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee cloud shadow debug layout"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture_entry(2, wgpu::TextureViewDimension::D2),
            ],
        });
        let debug_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee cloud shadow debug"),
            layout: &debug_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: debug_uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&clamp_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&shadow_view),
                },
            ],
        });
        let debug_pipeline = simple_pipeline(
            device,
            "ackee cloud shadow debug",
            &debug_layout,
            shaders.debug,
            "fs_cloud_shadow_debug",
            crate::post::HDR_FORMAT,
            cache,
        );

        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee cloud shadow readback"),
            size: u64::from(readback_stride() * SHADOW_SIZE),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        Self {
            frame: None,
            shape,
            detail,
            noise_sampler,
            clamp_sampler,
            sky_view,
            march_uniform,
            march_layout,
            march_pipeline,
            targets,
            march_groups,
            current: 0,
            target_size: (1, 1),
            marches: 0,
            targets_changed: true,
            sky: false,
            marched: None,
            shadow_uniform,
            shadow_pipeline,
            shadow_group,
            shadow_texture,
            shadow_view,
            shadow_window: [0.0; 4],
            debug_uniform,
            debug_pipeline,
            debug_group,
            readback,
        }
    }

    /// What is overhead this frame, or `None` for a clear sky.
    pub fn set(&mut self, frame: Option<CloudsFrame>) {
        self.frame = frame.filter(CloudsFrame::covered);
    }

    pub fn frame(&self) -> Option<CloudsFrame> {
        self.frame
    }

    /// Whether this frame draws a deck at all: the scene said so, the weather covered some of
    /// the sky, and there is a procedural sky to hang it in.
    pub fn active(&self) -> bool {
        self.frame.is_some() && self.sky
    }

    /// Both quarter-resolution targets. The sky's background pass binds the pair and reads the
    /// one [`Self::composited`] names.
    pub fn targets(&self) -> &[wgpu::TextureView; 2] {
        &self.targets
    }

    /// Which of the two holds this frame's deck.
    pub fn composited(&self) -> usize {
        self.current
    }

    /// Whether the targets have been made again since this was last asked, which is when the
    /// sky's background group has to be pointed at them again.
    pub fn take_targets_changed(&mut self) -> bool {
        std::mem::take(&mut self.targets_changed)
    }

    /// The shape and detail volumes, which the smoke clouds (`crate::smoke`) are cut from too.
    pub fn noise(&self) -> (&wgpu::TextureView, &wgpu::TextureView) {
        (&self.shape, &self.detail)
    }

    /// The cloud shadow map. Always the real texture: what says whether it holds anything is
    /// the window in the frame uniform, so a frame that turns the clouds off does not have to
    /// rebuild the bind group that names it.
    pub fn shadow_map(&self) -> &wgpu::TextureView {
        &self.shadow_view
    }

    /// The map's window, for the frame uniform: the (-X, -Z) corner, how wide it is in metres,
    /// and 1 while it holds anything.
    pub fn shadow_window(&self) -> [f32; 4] {
        self.shadow_window
    }

    /// The three vec4s every shader that has clouds carries, or zeroes for a clear sky. The
    /// fourth component of the first is the switch every one of them tests.
    pub fn frame_params(&self) -> [[f32; 4]; 3] {
        match self.frame.filter(|_| self.sky) {
            Some(frame) => [frame.slab(), frame.weather(), frame.detail()],
            None => [[0.0; 4]; 3],
        }
    }

    /// Points the march's bind groups at a new sky-view table, which is what it reads for the
    /// deck's ambient light. Called whenever the renderer rebuilds its frame group, because
    /// that is when the table can have been replaced.
    ///
    /// The targets are *kept*: this happens several times a second in a scene whose baked
    /// light follows the clock, and throwing the march's history away that often would be the
    /// reprojection never converging.
    pub fn set_sky_view(&mut self, device: &wgpu::Device, sky_view: &wgpu::TextureView) {
        self.sky_view = sky_view.clone();
        self.march_groups = march_groups(
            device,
            &self.march_layout,
            &self.march_uniform,
            &self.noise_sampler,
            &self.clamp_sampler,
            &self.shape,
            &self.detail,
            &self.sky_view,
            &self.targets,
        );
    }

    /// Makes the two quarter-resolution targets again at a new size. Whatever was in them is
    /// gone, so the reprojection starts cold.
    fn resize(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        self.target_size = size;
        self.targets = march_targets(device, size);
        self.current = 0;
        self.marches = 0;
        self.targets_changed = true;
        self.march_groups = march_groups(
            device,
            &self.march_layout,
            &self.march_uniform,
            &self.noise_sampler,
            &self.clamp_sampler,
            &self.shape,
            &self.detail,
            &self.sky_view,
            &self.targets,
        );
    }

    /// Writes this frame's uniforms and, where the frame is a new one, decides to march.
    ///
    /// Returns whether the march runs. A frame whose tick, camera and weather all match the
    /// last march is the same frame: the target already holds its answer, and re-marching it
    /// would give a different one, because the history it would blend with is the answer
    /// itself. Not marching is therefore both the cheap thing and the exactly repeatable one.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: &CloudView,
    ) -> bool {
        if self.sky != view.sky {
            self.sky = view.sky;
            // What the sky composites changed, so the group that names it has to be made
            // again even though the textures behind it have not moved.
            self.targets_changed = true;
        }
        let Some(frame) = self.frame.filter(|_| self.sky) else {
            self.shadow_window = [0.0; 4];
            self.marched = None;
            return false;
        };
        let size = (
            (view.size.0 / MARCH_SCALE).max(1),
            (view.size.1 / MARCH_SCALE).max(1),
        );
        if size != self.target_size {
            self.resize(device, size);
        }
        let key = (frame.tick, view_key(&view.view_proj), frame);
        let march = self.marched.as_ref() != Some(&key);
        self.marched = Some(key);
        // Which target this frame's deck ends up in is decided here rather than while the
        // graph runs, because the sky's background pass reads it and its bind group is built
        // before any of the passes are recorded. A frame that does not march keeps the one it
        // has, which is the answer it would have written again.
        let history_valid = self.marches > 0;
        if march {
            self.current = 1 - self.current;
            self.marches += 1;
        }

        // The shadow map's window, snapped so that it does not swim under a walking camera.
        let snap = |v: f32| (v / SHADOW_CELL).floor() * SHADOW_CELL;
        let corner = [
            snap(view.camera.x) - SHADOW_EXTENT * 0.5,
            snap(view.camera.z) - SHADOW_EXTENT * 0.5,
        ];
        self.shadow_window = [
            corner[0],
            corner[1],
            SHADOW_EXTENT,
            f32::from(u8::from(frame.settings.shadow)),
        ];
        let [slab, weather, detail] = [frame.slab(), frame.weather(), frame.detail()];
        queue.write_buffer(
            &self.shadow_uniform,
            0,
            bytemuck::bytes_of(&ShadowUniform {
                slab,
                weather,
                detail,
                sun: [view.sun.x, view.sun.y, view.sun.z, 0.0],
                window: self.shadow_window,
            }),
        );
        let (flash, flash_colour) = match frame.flash {
            // The colour of a bolt is the colour of a very hot spark, and the strength is what
            // the weather says is left of it. It is multiplied in here rather than in the
            // shader so that a flash of zero costs the march nothing at all.
            Some((position, strength)) => (
                [position.x, position.y, position.z, strength.max(0.0)],
                [
                    FLASH_COLOUR[0] * strength.max(0.0),
                    FLASH_COLOUR[1] * strength.max(0.0),
                    FLASH_COLOUR[2] * strength.max(0.0),
                    0.0,
                ],
            ),
            None => ([0.0; 4], [0.0; 4]),
        };
        queue.write_buffer(
            &self.march_uniform,
            0,
            bytemuck::bytes_of(&MarchUniform {
                inverse_view_proj: view.view_proj.inverse().to_cols_array_2d(),
                previous_view_proj: view.previous_view_proj.to_cols_array_2d(),
                slab,
                weather,
                detail,
                flash,
                // w: a camera that has not moved since last frame, whose history is read in
                // place rather than reprojected (`clouds.wgsl` says why).
                sun: [
                    view.sun.x,
                    view.sun.y,
                    view.sun.z,
                    f32::from(u8::from(view.previous_view_proj == view.camera_view_proj)),
                ],
                sun_colour: [
                    view.sun_colour[0],
                    view.sun_colour[1],
                    view.sun_colour[2],
                    0.0,
                ],
                camera: [
                    view.camera.x,
                    view.camera.y,
                    view.camera.z,
                    // The jitter, hashed from the tick: the same tick jitters the same way,
                    // which is what makes a replay of a sky the sky it recorded.
                    jitter_of(frame.tick),
                ],
                resolution: [
                    size.0 as f32,
                    size.1 as f32,
                    f32::from(u8::from(history_valid)),
                    HISTORY_BLEND,
                ],
                flash_colour: [
                    flash_colour[0],
                    flash_colour[1],
                    flash_colour[2],
                    frame.settings.billow.clamp(0.0, 1.0),
                ],
            }),
        );
        march
    }

    /// Whether this frame renders the shadow map: there is a deck, and it throws one.
    pub fn shadows(&self) -> bool {
        self.active() && self.frame.is_some_and(|f| f.settings.shadow)
    }

    /// How deep the billows of a deck the camera flies among are cut, or `None` for a deck that
    /// is painted on the sky.
    pub fn flown(&self) -> Option<f32> {
        self.frame
            .filter(|f| self.active() && f.settings.fly_through)
            .map(|f| f.settings.billow.clamp(0.0, 1.0))
    }

    /// Draws the cloud shadow map.
    ///
    /// Early in the frame, before the fog and the forward pass, both of which dim the sun by
    /// it. It depends on nothing -- the weather map is a function, not a texture -- so it can
    /// go first, which is what keeps it out of the way of the deck's own dependency on the
    /// sky-view table.
    pub fn record_shadow(&self, encoder: &mut wgpu::CommandEncoder) {
        if !self.shadows() {
            return;
        }
        pass(
            encoder,
            "ackee cloud shadow map",
            &self.shadow_view,
            &self.shadow_pipeline,
            &self.shadow_group,
        );
    }

    /// Marches the deck into the target [`Self::prepare`] picked. `march` is what it returned.
    pub fn record_march(&self, encoder: &mut wgpu::CommandEncoder, march: bool) {
        if !self.active() || !march {
            return;
        }
        // Into the target [`Self::prepare`] picked, reading the other one as its history: a
        // render pass cannot sample the target it is writing, which is why there are two.
        pass(
            encoder,
            "ackee clouds",
            &self.targets[self.current],
            &self.march_pipeline,
            &self.march_groups[self.current],
        );
    }

    /// Draws the shadow map over the finished scene (the `CloudShadow` debug view).
    pub fn draw_debug(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
    ) {
        queue.write_buffer(
            &self.debug_uniform,
            0,
            bytemuck::bytes_of(&DebugUniform {
                view: [
                    SHADOW_SIZE as f32,
                    size.0.max(1) as f32,
                    size.1.max(1) as f32,
                    self.shadow_window[3],
                ],
            }),
        );
        let mut render = encoder.begin_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee cloud shadow debug"),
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
        render.set_pipeline(&self.debug_pipeline);
        render.set_bind_group(0, &self.debug_group, &[]);
        render.draw(0..3, 0..1);
    }

    /// The shadow map as it stands, one byte a texel, row-major from the (-X, -Z) corner.
    ///
    /// Copies the map and waits for it, which is a thing to do in a test and not in a frame.
    pub fn read_shadow_map(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Vec<u8> {
        let stride = readback_stride();
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.shadow_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(SHADOW_SIZE),
                },
            },
            wgpu::Extent3d {
                width: SHADOW_SIZE,
                height: SHADOW_SIZE,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        let slice = self.readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let mapped = slice
            .get_mapped_range()
            .expect("the copy has been waited for");
        let mut out = Vec::with_capacity((SHADOW_SIZE * SHADOW_SIZE) as usize);
        for row in 0..SHADOW_SIZE {
            let start = (row * stride) as usize;
            out.extend_from_slice(&mapped[start..start + SHADOW_SIZE as usize]);
        }
        drop(mapped);
        self.readback.unmap();
        out
    }
}

/// What a bolt's light is made of: a very hot spark, which is blue-white and brighter than the
/// sun over the twentieth of a second it lasts.
const FLASH_COLOUR: [f32; 3] = [8.0, 9.0, 14.0];

/// The tick's own jitter, in 0 to 1: the SplitMix64 finalizer, which is the hash the rest of
/// the engine's seeded work uses.
fn jitter_of(tick: u64) -> f32 {
    let mut x = tick.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    (x >> 40) as f32 / 16_777_216.0
}

/// A view-projection as bytes, for telling one frame's camera from another's.
fn view_key(view_proj: &Mat4) -> [u8; 64] {
    let mut key = [0u8; 64];
    key.copy_from_slice(bytemuck::cast_slice(&view_proj.to_cols_array()));
    key
}

fn readback_stride() -> u32 {
    // Rows in a buffer copy are aligned; the map is 512 bytes wide, which already is.
    SHADOW_SIZE.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT
}

fn uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn texture_entry(
    binding: u32,
    dimension: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: dimension,
            multisampled: false,
        },
        count: None,
    }
}

fn march_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let sampler = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee clouds layout"),
        entries: &[
            uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
            sampler(1),
            sampler(2),
            texture_entry(3, wgpu::TextureViewDimension::D3),
            texture_entry(4, wgpu::TextureViewDimension::D3),
            texture_entry(5, wgpu::TextureViewDimension::D2),
            texture_entry(6, wgpu::TextureViewDimension::D2),
        ],
    })
}

/// The two quarter-resolution targets the march ping-pongs between.
fn march_targets(device: &wgpu::Device, size: (u32, u32)) -> [wgpu::TextureView; 2] {
    let make = |index: usize| {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee clouds target"),
                size: wgpu::Extent3d {
                    width: size.0.max(1),
                    height: size.1.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: TARGET_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor {
                label: Some(match index {
                    0 => "ackee clouds a",
                    _ => "ackee clouds b",
                }),
                ..Default::default()
            })
    };
    [make(0), make(1)]
}

/// The bind group each target is written with: the one that writes target `n` reads the other
/// as its history, because a render pass cannot sample the target it is writing.
#[allow(clippy::too_many_arguments)]
fn march_groups(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &wgpu::Buffer,
    noise_sampler: &wgpu::Sampler,
    clamp_sampler: &wgpu::Sampler,
    shape: &wgpu::TextureView,
    detail: &wgpu::TextureView,
    sky_view: &wgpu::TextureView,
    targets: &[wgpu::TextureView; 2],
) -> [wgpu::BindGroup; 2] {
    let group = |writing: usize| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee clouds"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(noise_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(clamp_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(shape),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(detail),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(sky_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    // A pass writing target `n` reads the other one: a render pass cannot
                    // sample the target it is writing, which is why there are two.
                    resource: wgpu::BindingResource::TextureView(&targets[1 - writing]),
                },
            ],
        })
    };
    [group(0), group(1)]
}

fn march_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    shader: &str,
    full: bool,
    cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    simple_pipeline(
        device,
        "ackee clouds",
        layout,
        shader,
        match full {
            true => "fs_march",
            false => "fs_layer",
        },
        TARGET_FORMAT,
        cache,
    )
}

fn simple_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    shader: &str,
    entry: &str,
    format: wgpu::TextureFormat,
    cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(shader)),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_fullscreen"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(format.into())],
        }),
        multiview_mask: None,
        cache,
    })
}

fn pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    target: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
) {
    let mut render = encoder.begin_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    render.set_pipeline(pipeline);
    render.set_bind_group(0, group, &[]);
    render.draw(0..3, 0..1);
}

/// Builds the shape and detail volumes, a slice at a time, and waits for them.
///
/// Once, at startup, on whichever queue the renderer has. A fragment pass per slice rather
/// than one compute dispatch, because the Downlevel tier draws clouds too and has no compute
/// pass: the aerial-perspective table is filled the same way and for the same reason.
fn generate_noise(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    shader: &str,
    shape_size: u32,
    full: bool,
    cache: Option<&wgpu::PipelineCache>,
) -> (wgpu::TextureView, wgpu::TextureView) {
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee cloud noise layout"),
        entries: &[uniform_entry(0, wgpu::ShaderStages::FRAGMENT)],
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ackee cloud noise"),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(shader)),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ackee cloud noise"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let build = |entry: &str| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee cloud noise"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[Some(NOISE_FORMAT.into())],
            }),
            multiview_mask: None,
            cache,
        })
    };
    let volume = |label: &str, size: u32| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: size,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: NOISE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    };
    let shape = volume("ackee cloud shape noise", shape_size);
    // The Downlevel tier's flat layer reads no detail volume, so it gets a single texel: the
    // binding has to be there for the layout, and nothing samples it.
    let detail_size = match full {
        true => DETAIL_SIZE,
        false => 1,
    };
    let detail = volume("ackee cloud detail noise", detail_size);

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("ackee cloud noise"),
    });
    let mut buffers = Vec::new();
    let mut groups = Vec::new();
    let mut run = |texture: &wgpu::Texture, size: u32, pipeline: &wgpu::RenderPipeline| {
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D3),
            ..Default::default()
        });
        for slice in 0..size {
            // One buffer per slice: a queue write lands before every command recorded in this
            // encoder, so the slices cannot share one (the aerial table has the same rule).
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee cloud noise slice"),
                size: size_of::<NoiseUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(
                &buffer,
                0,
                bytemuck::bytes_of(&NoiseUniform {
                    slice: [slice as f32, size as f32, size as f32, 0.0],
                }),
            );
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee cloud noise slice"),
                layout: &layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            let mut render = encoder.begin_pass(&wgpu::RenderPassDescriptor {
                label: Some("ackee cloud noise slice"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: Some(slice),
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            render.set_pipeline(pipeline);
            render.set_bind_group(0, &group, &[]);
            render.draw(0..3, 0..1);
            drop(render);
            buffers.push(buffer);
            groups.push(group);
        }
    };
    run(&shape, shape_size, &build("fs_shape"));
    run(&detail, detail_size, &build("fs_detail"));
    queue.submit([encoder.finish()]);
    // Waited for here rather than left to the first frame: the volumes are generated once and
    // the first frame that samples them should find them finished rather than empty.
    let _ = device.poll(wgpu::PollType::wait_indefinitely());

    let view = |texture: &wgpu::Texture| {
        texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D3),
            ..Default::default()
        })
    };
    (view(&shape), view(&detail))
}
