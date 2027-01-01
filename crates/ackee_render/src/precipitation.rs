//! Rain and snow: a camera-attached field of drops, what they land on, and the top-down map
//! that keeps them out from under a roof.
//!
//! One [`PrecipitationFrame`] a frame ([`Renderer::set_precipitation`](crate::Renderer::set_precipitation))
//! says what is falling, how hard, and in what wind; the renderer does the rest. `None`, or an
//! intensity of zero, is the feature switched off entirely -- no passes, no buffers touched, no
//! bindings bound -- so a scene without weather draws the frame it always drew, byte for byte.
//!
//! **The field is a lattice, not a swarm.** [`PrecipitationKind::extent`] metres of world space
//! are tiled in all three axes with one drop per cell, and a frame draws the tile around the
//! camera. A drop's place is a closed form of its index, the field's seed and the clock:
//!
//! - nothing is ever spawned, so nothing has to be respawned when the camera moves, and a
//!   thousand metres of movement leaves every drop inside the box by construction;
//! - the same tick places every drop where it placed it last time, so a frame drawn twice is
//!   the same frame twice, and a replay is the storm it recorded;
//! - the drop buffer is derived state. Nothing reads it back into the simulation, which is why
//!   there is no per-frame integration to drift.
//!
//! The clock reaches the GPU already wrapped into one box, with the whole boxes that have gone
//! by carried beside it as an integer. An hour of rain is 32 km of
//! fall and an `f32` cannot hold that to the millimetre; wrapped, it never has to.
//!
//! **Collision is two tests.** The rain occlusion map -- a square of orthographic depth looking
//! straight down at the world around the camera, drawn from static geometry -- gives the height of the topmost static surface under any point in
//! the box, in one texel fetch and whether or not the camera can see it. That is the ground
//! outside the view, and it is also the roof: a roof *is* the topmost surface over the floor
//! beneath it, so a drop stops on the roof and the floor stays dry. The scene depth from the
//! pre-pass is the second test, and the only one that knows about anything that moves.
//!
//! **Per tier** (ADR 0015, `docs/adr/0015-render-graph-and-tiers.md`):
//!
//! - **Full:** [`RAIN_DROPS`] drops or [`SNOW_FLAKES`] flakes stepped by a compute pass, lit
//!   and drawn as stretched quads, colliding against both the occlusion map and the scene
//!   depth, with splashes from an indirect draw and a hit buffer the surface state can read.
//!   The occlusion map is [`OCCLUSION_SIZE_FULL`]².
//! - **Downlevel:** [`DOWNLEVEL_DROPS`] drops placed on the CPU by the same closed form and
//!   drawn down the tier's own particle path as soft dots -- no stretching, no scene-depth
//!   collision, no splashes and no hit buffer. The occlusion map is
//!   [`OCCLUSION_SIZE_DOWNLEVEL`]² and is read back so that the field is still kept out from
//!   under a roof, which is the one part of the effect a player would notice missing.

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ackee_core::math::camera::rh::proj::directx::orthographic;
use ackee_core::math::camera::rh::view::look_to_mat4;
use ackee_core::math::{Mat4, Vec3};
use bytemuck::{Pod, Zeroable};

use crate::caps::RenderCaps;
use crate::particles::ParticleInstance;

/// Drops in the field at full intensity, on the Full tier.
pub const RAIN_DROPS: u32 = 100_000;
/// Flakes in the field at full intensity, on the Full tier. Snow is slower and bigger, so half
/// as many fill the same air.
pub const SNOW_FLAKES: u32 = 50_000;
/// Drops in the field at full intensity, on the Downlevel tier, whichever is falling.
pub const DOWNLEVEL_DROPS: u32 = 4_000;

/// How wide, tall and deep the box of rain around the camera is, in metres.
pub const RAIN_EXTENT: Vec3 = Vec3::new(40.0, 30.0, 40.0);
/// The same for snow, which is slower and needs less depth to read as weather.
pub const SNOW_EXTENT: Vec3 = Vec3::new(24.0, 18.0, 24.0);
/// How much of the box hangs below the camera. A camera stands a metre or two above the
/// ground, so most of the box wants to be above it: a drop below the ground is a drop that has
/// landed and is waiting out the rest of its fall invisibly.
const BOX_BELOW: f32 = 0.25;

/// A raindrop's terminal speed, in metres a second.
pub const RAIN_FALL_SPEED: f32 = 9.0;
/// A snowflake's, which is nearly a tenth of it.
pub const SNOW_FALL_SPEED: f32 = 1.0;
/// Half the width of a rain streak, in metres.
pub const RAIN_RADIUS: f32 = 0.02;
/// A flake's radius, in metres.
pub const SNOW_RADIUS: f32 = 0.035;
/// How many seconds of travel a rain streak is drawn as long as: the shutter speed the weather
/// is photographed at, and what decides how long a streak looks until one of the caps below
/// takes over.
pub const RAIN_STREAK_SECONDS: f32 = 0.05;
/// The longest a rain streak is drawn along its velocity, in metres, whatever the shutter
/// would make it.
///
/// A settled storm blows at 22 m/s, and a drop in it travels 1.2 m in a twentieth of a second:
/// a hundred thousand streaks that long, each as opaque as a still-air drop, close over the
/// frame as a flat grey sheet. This is the first of three bounds on that (the others are
/// [`RAIN_STREAK_MAX_PIXELS`] and the fades in `precipitation.wgsl`), and it is the one that
/// keeps a gale looking like rain in a gale rather than like fog.
pub const RAIN_STREAK_MAX_METRES: f32 = 0.35;
/// And the longest it is drawn on the screen, in pixels.
///
/// The metre cap alone is a cap in the world, not in the picture: a drop a metre from the lens
/// crosses the frame whatever its length in metres is. Both apply, and the shorter wins.
pub const RAIN_STREAK_MAX_PIXELS: f32 = 40.0;
/// How far a drop is drawn at its full opacity, in metres from the camera, and how far out it
/// has faded to nothing.
///
/// A pixel's cone holds more drops the further along it one looks, and each of them covers
/// less of the pixel, and the second of those grows more slowly than the first -- so a field
/// of even density is thickest at its far edge, which is where the sheet begins. The fade is
/// over the outer half of the box, and past [`RAIN_FADE_END`] -- which is beyond the box's
/// far corner -- nothing is left to see.
pub const RAIN_FADE_START: f32 = 14.0;
/// See [`RAIN_FADE_START`].
pub const RAIN_FADE_END: f32 = 30.0;
/// How far a flake flutters to either side of where the wind alone would carry it, in metres.
pub const SNOW_FLUTTER: f32 = 0.35;

// ----- Sleet, hail, dust and ash (Phase 53c) -----------------------------------------------
//
// Each is its own field rather than rain or snow drawn in another colour: its own number of
// drops, box, fall speed, size, flutter and look, and, for hail, a bounce off what it lands on.
// They share the lattice and its closed form, so every one of them is as deterministic as the
// rain is.

/// Sleet pellets in the field at full intensity, on the Full tier: fewer than raindrops and
/// larger, half-frozen.
pub const SLEET_DROPS: u32 = 70_000;
/// Hailstones: a storm's worth is sparse beside rain, and every one is seen.
pub const HAIL_STONES: u32 = 20_000;
/// Motes of dust in a sandstorm at full intensity: fine, and many.
pub const DUST_MOTES: u32 = 80_000;
/// Flakes of ash.
pub const ASH_FLAKES: u32 = 40_000;
/// A sleet pellet's fall, in metres a second: between rain's and snow's.
pub const SLEET_FALL_SPEED: f32 = 5.0;
/// A hailstone's. A centimetre of ice falls faster than rain.
pub const HAIL_FALL_SPEED: f32 = 14.0;
/// Dust barely falls: what carries it is the wind.
pub const DUST_FALL_SPEED: f32 = 0.15;
/// Ash falls slowly, a little faster than dust and slower than snow.
pub const ASH_FALL_SPEED: f32 = 0.6;
/// Half a sleet streak's width, in metres.
pub const SLEET_RADIUS: f32 = 0.012;
/// A hailstone's radius, in metres: a stone of about a centimetre, drawn a little larger so it
/// reads at a few metres.
pub const HAIL_RADIUS: f32 = 0.009;
/// A dust mote's radius: a soft puff of grains rather than one grain.
pub const DUST_RADIUS: f32 = 0.05;
/// An ash flake's.
pub const ASH_RADIUS: f32 = 0.02;
/// Seconds of travel a sleet streak is drawn as long as: shorter than rain's, because it is
/// slower and lumpier.
pub const SLEET_STREAK_SECONDS: f32 = 0.025;
/// How far dust and ash wander from where the wind alone would carry them, in metres. Dust
/// swirls in the eddies of the wind more than ash does, and both more than snow.
pub const DUST_FLUTTER: f32 = 0.9;
/// See [`DUST_FLUTTER`].
pub const ASH_FLUTTER: f32 = 0.5;
/// The box of dust and ash: wide, because what the eye reads in a sandstorm is the depth of it.
pub const DUST_EXTENT: Vec3 = Vec3::new(36.0, 16.0, 36.0);
/// How much of a hailstone's speed it keeps, upwards, off what it strikes.
pub const HAIL_RESTITUTION: f32 = 0.35;
/// What pulls a bouncing stone back down, in metres a second squared.
pub const HAIL_GRAVITY: f32 = 9.81;

/// Splash slots. Every drop that lands claims `index % PRECIPITATION_SPLASH_SLOTS`, so this is
/// both how many splashes can be on the ground at once and how long the hit list the surface
/// state reads is.
pub const SPLASH_SLOTS: u32 = 4096;
/// How long a splash lives, in seconds.
pub const SPLASH_SECONDS: f32 = 0.35;

/// Width and height of the rain occlusion map on the Full tier.
pub const OCCLUSION_SIZE_FULL: u32 = 512;
/// And on the Downlevel tier, which renders the same map from the same geometry at a quarter
/// of the area.
pub const OCCLUSION_SIZE_DOWNLEVEL: u32 = 256;
/// How much of the world the occlusion map covers, in metres on a side. Wider than any box of
/// precipitation, so a drop anywhere in the field has a texel under it.
pub const OCCLUSION_EXTENT: f32 = 64.0;
/// The map's centre is snapped to this, in metres, so that it does not swim as the camera
/// moves: within a cell the map is the same map and the heights under a drop do not move.
/// A whole number of texels at either size, which is what keeps the snap a snap.
pub const OCCLUSION_CELL: f32 = 8.0;
/// Frames between renders of the occlusion map, where the camera has stayed in its cell. The
/// map is static geometry, so what makes it stale is a door opening, not the camera.
pub const OCCLUSION_PERIOD: u64 = 8;
/// Frames after the one that copied it that the Downlevel tier takes the occlusion map up: never
/// sooner, and waited for if it has not arrived by then. Two, so the GPU has almost always
/// finished the copy and nothing waits; fixed, so which frames see a roof does not depend on how
/// quickly a driver maps a buffer, and a replay repeats on every backend.
pub const OCCLUSION_READBACK_FRAMES: u64 = 2;
/// How far above the top of the box the map's eye sits, in metres. A whole snapping cell, so
/// that the box still fits in the map's range once the camera has moved within its cell.
const OCCLUSION_ABOVE: f32 = OCCLUSION_CELL;
/// And how far below the bottom of it the map reaches, so that "nothing was drawn" reads as a
/// height below anything a drop could land on.
const OCCLUSION_BELOW: f32 = OCCLUSION_CELL;

/// The seconds one fixed tick stands for on the field's clock.
///
/// Precipitation is placed from the simulation's tick rather than from wall-clock time,
/// because that is what makes a replay of a storm the same storm. The tick is the engine's
/// fixed tick, whose default step this is; an app that sets another fixed step has weather
/// that falls proportionally faster or slower, which is a thing to know rather than a thing to
/// correct -- the alternative is a clock that does not repeat.
pub const TICK_SECONDS: f64 = 1.0 / 60.0;

/// The clock the flutter is sampled at is wrapped to this many seconds, so a long storm keeps
/// the precision its phase needs. A flake's flutter is a sine of no particular phase, so the
/// wrap is invisible.
const FLUTTER_WRAP: f64 = 4096.0;

/// Streams of the per-drop hash. Must match `common/precipitation.wgsl`.
const STREAMS: u32 = 8;

/// What is falling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PrecipitationKind {
    #[default]
    Rain,
    Snow,
    /// Rain and snow together, as half-frozen pellets: short icy streaks.
    Sleet,
    /// Stones of ice that bounce off what they land on.
    Hail,
    /// A sandstorm: motes that the wind carries and barely fall.
    Dust,
    /// Grey flakes that drift down on the wind.
    Ash,
}

impl PrecipitationKind {
    /// Drops in the field at full intensity, at a tier.
    pub fn drops(self, full: bool) -> u32 {
        match (self, full) {
            (_, false) => DOWNLEVEL_DROPS,
            (Self::Rain, true) => RAIN_DROPS,
            (Self::Snow, true) => SNOW_FLAKES,
            (Self::Sleet, true) => SLEET_DROPS,
            (Self::Hail, true) => HAIL_STONES,
            (Self::Dust, true) => DUST_MOTES,
            (Self::Ash, true) => ASH_FLAKES,
        }
    }

    /// How wide, tall and deep the box around the camera is, in metres.
    pub fn extent(self) -> Vec3 {
        match self {
            Self::Rain | Self::Sleet | Self::Hail => RAIN_EXTENT,
            Self::Snow => SNOW_EXTENT,
            Self::Dust | Self::Ash => DUST_EXTENT,
        }
    }

    /// How fast it falls, in metres a second.
    pub fn fall_speed(self) -> f32 {
        match self {
            Self::Rain => RAIN_FALL_SPEED,
            Self::Snow => SNOW_FALL_SPEED,
            Self::Sleet => SLEET_FALL_SPEED,
            Self::Hail => HAIL_FALL_SPEED,
            Self::Dust => DUST_FALL_SPEED,
            Self::Ash => ASH_FALL_SPEED,
        }
    }

    /// How wide one of them is, in metres.
    pub fn radius(self) -> f32 {
        match self {
            Self::Rain => RAIN_RADIUS,
            Self::Snow => SNOW_RADIUS,
            Self::Sleet => SLEET_RADIUS,
            Self::Hail => HAIL_RADIUS,
            Self::Dust => DUST_RADIUS,
            Self::Ash => ASH_RADIUS,
        }
    }

    /// How far one flutters from where the wind alone would put it. Rain does not flutter.
    pub fn flutter(self) -> f32 {
        match self {
            Self::Rain | Self::Hail => 0.0,
            Self::Snow => SNOW_FLUTTER,
            Self::Sleet => 0.04,
            Self::Dust => DUST_FLUTTER,
            Self::Ash => ASH_FLUTTER,
        }
    }

    /// How many seconds of travel one is drawn as long as: rain and sleet streak, the rest are
    /// round (0).
    pub fn streak_seconds(self) -> f32 {
        match self {
            Self::Rain => RAIN_STREAK_SECONDS,
            Self::Sleet => SLEET_STREAK_SECONDS,
            _ => 0.0,
        }
    }

    /// Whether it bounces off what it lands on rather than stopping there.
    pub fn bounces(self) -> bool {
        self == Self::Hail
    }

    /// The colour of one, lit, and how opaque it is at its middle: what the Downlevel tier's
    /// dots are drawn in and what `precipitation.wgsl` lights on the Full tier.
    pub fn look(self) -> [f32; 4] {
        match self {
            Self::Rain => [0.62, 0.66, 0.72, 0.35],
            Self::Snow => [0.95, 0.96, 1.0, 0.85],
            Self::Sleet => [0.80, 0.84, 0.90, 0.55],
            Self::Hail => [0.92, 0.94, 0.97, 0.95],
            Self::Dust => [0.66, 0.53, 0.37, 0.30],
            Self::Ash => [0.30, 0.29, 0.28, 0.80],
        }
    }

    /// The code the shaders and the hit buffer use: 0 rain, 1 snow, 2 sleet, 3 hail, 4 dust,
    /// 5 ash.
    pub fn code(self) -> u32 {
        match self {
            Self::Rain => 0,
            Self::Snow => 1,
            Self::Sleet => 2,
            Self::Hail => 3,
            Self::Dust => 4,
            Self::Ash => 5,
        }
    }

    /// Every kind, in code order.
    pub const ALL: [PrecipitationKind; 6] = [
        Self::Rain,
        Self::Snow,
        Self::Sleet,
        Self::Hail,
        Self::Dust,
        Self::Ash,
    ];
}

/// The precipitation a frame is drawn in.
///
/// Given to the renderer once a frame with
/// [`Renderer::set_precipitation`](crate::Renderer::set_precipitation), and `None` -- or an
/// intensity of zero -- turns the whole feature off. There is no setting for it on a scene or
/// an environment: what is falling is the weather's business, and the engine feeds this from
/// its `Weather` resource each frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrecipitationFrame {
    pub kind: PrecipitationKind,
    /// How hard it is falling, 0 to 1. It scales how many drops of the tier's full field are
    /// simulated and drawn; the ones left out are not stepped at all.
    pub intensity: f32,
    /// The wind carrying it, in metres a second. Normally the frame's own wind
    /// ([`WindFrame`](crate::WindFrame)), which is what makes rain and grass lean the same way.
    pub wind: Vec3,
    /// How hard it is gusting, 0 to 1. Kept beside the wind for the shaders that want to know
    /// how much of the speed is gust rather than steady.
    pub gust: f32,
    /// The fixed tick the field is placed at. Two frames on the same tick place every drop in
    /// the same spot, which is what a replay and the byte-identical tests rest on.
    pub tick: u64,
    /// The seed the field is hashed from: the scene's, so two runs of one scene see one storm.
    pub seed: u64,
}

impl Default for PrecipitationFrame {
    fn default() -> Self {
        Self {
            kind: PrecipitationKind::Rain,
            intensity: 0.0,
            wind: Vec3::ZERO,
            gust: 0.0,
            tick: 0,
            seed: 0,
        }
    }
}

impl PrecipitationFrame {
    /// Whether anything falls at all: an intensity at or below zero is the feature off.
    pub fn falls(&self) -> bool {
        self.intensity > 0.0 && self.intensity.is_finite()
    }

    /// How many drops this frame simulates and draws, at a tier.
    pub fn drops(&self, full: bool) -> u32 {
        let full_field = self.kind.drops(full) as f32;
        (full_field * self.intensity.clamp(0.0, 1.0)).round() as u32
    }

    /// The seconds on the field's clock.
    pub fn seconds(&self) -> f64 {
        self.tick as f64 * TICK_SECONDS
    }
}

/// A place precipitation landed.
///
/// One per [splash slot](SPLASH_SLOTS), read back with
/// [`Renderer::precipitation_hits`](crate::Renderer::precipitation_hits). The splash draw reads
/// the same records on the GPU, and the surface state that ripples and wets the ground will
/// read them there too.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default, Pod, Zeroable)]
pub struct PrecipitationHit {
    /// xyz: where it landed, w: the second of the field's clock it landed on.
    pub position_time: [f32; 4],
    /// xyz: the surface's up, w: 0 for an empty slot, else one more than the kind's
    /// [`PrecipitationKind::code`] (1 rain, 2 snow, 3 sleet, 4 hail, 5 dust, 6 ash).
    pub normal_kind: [f32; 4],
}

impl PrecipitationHit {
    /// Where it landed.
    pub fn position(&self) -> Vec3 {
        Vec3::new(
            self.position_time[0],
            self.position_time[1],
            self.position_time[2],
        )
    }

    /// The surface's up where it landed.
    pub fn normal(&self) -> Vec3 {
        Vec3::new(
            self.normal_kind[0],
            self.normal_kind[1],
            self.normal_kind[2],
        )
    }

    /// The second of the field's clock it landed on.
    pub fn seconds(&self) -> f32 {
        self.position_time[3]
    }

    /// What landed, or `None` for a slot nothing has landed in.
    pub fn kind(&self) -> Option<PrecipitationKind> {
        let code = self.normal_kind[3].round() as i32 - 1;
        PrecipitationKind::ALL
            .into_iter()
            .find(|kind| kind.code() as i32 == code)
    }
}

/// What the field has been doing, counted on the GPU and read back.
///
/// The hits and the spawns are running totals since
/// [`Renderer::reset_precipitation_counters`](crate::Renderer::reset_precipitation_counters);
/// the alive count is this frame's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PrecipitationCounters {
    /// Drops that landed -- on the static world or on something the camera can see.
    pub hits: u32,
    /// Drops that reached the top of the box and began a new fall.
    pub spawns: u32,
    /// Drops above the world, which is the number the draw puts on the screen.
    pub alive: u32,
}

/// One drop as the compute pass writes it. Must match `PrecipitationDrop` in
/// `common/precipitation.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default, Pod, Zeroable)]
pub struct PrecipitationDropGpu {
    /// xyz: where it is now, w: its radius in metres, 0 when it is under something.
    pub position_radius: [f32; 4],
    /// xyz: how fast it is going, w: how far down its fall it is, 0 to 1.
    pub velocity_fall: [f32; 4],
}

/// The field, as both the compute pass and the draw read it. Must match `PrecipitationField`
/// in `common/precipitation.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct FieldUniform {
    origin: [f32; 4],
    extent: [f32; 4],
    wind: [f32; 4],
    fall: [f32; 4],
    drift: [f32; 4],
    previous: [f32; 4],
    camera: [f32; 4],
    depth: [f32; 4],
    occlusion: [f32; 4],
    counts: [u32; 4],
    seed: [u32; 4],
    /// x: whole boxes the field has fallen through, y: the same one frame ago.
    falls: [i32; 4],
    /// What bounds a rain streak and what fades it: half of [`RAIN_STREAK_MAX_METRES`], half
    /// of [`RAIN_STREAK_MAX_PIXELS`], [`RAIN_FADE_START`] and [`RAIN_FADE_END`].
    streak: [f32; 4],
    occlusion_view_proj: [[f32; 4]; 4],
    view_proj: [[f32; 4]; 4],
    /// The wind volume's window (Phase 53d): zero for none.
    wind_volume: [f32; 4],
}

/// The shaders the feature is built from. The two Full-tier ones are `None` on a device
/// without compute; the debug view's is built at both tiers, because the occlusion map is.
pub(crate) struct PrecipitationShaders<'a> {
    pub simulate: Option<&'a str>,
    pub draw: Option<&'a str>,
    pub debug: &'a str,
}

/// The orthographic view the occlusion map is rendered from, and what turns its depth back
/// into a height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct OcclusionView {
    pub view_proj: Mat4,
    /// Where the eye is, in metres above the world's origin.
    pub eye: f32,
    /// How far below the eye the map reaches.
    pub range: f32,
    /// The snapped centre the map was built around.
    pub centre: Vec3,
}

/// The Full tier's GPU state: the pipelines, the buffers and the bind groups.
struct Gpu {
    simulate_layout: wgpu::BindGroupLayout,
    simulate: wgpu::ComputePipeline,
    splashes: wgpu::ComputePipeline,
    draw_layout: wgpu::BindGroupLayout,
    drop_pipeline: wgpu::RenderPipeline,
    splash_pipeline: wgpu::RenderPipeline,
    /// One [`PrecipitationDropGpu`] per drop the field can hold.
    drops: wgpu::Buffer,
    drop_capacity: u32,
    /// A word per splash slot: the drop that claimed it this frame, plus one.
    claims: wgpu::Buffer,
    /// [hits, spawns, alive, unused].
    counters: wgpu::Buffer,
    /// A [`PrecipitationHit`] per splash slot.
    hits: wgpu::Buffer,
    /// The splash draw's arguments, written by `cs_splashes`.
    indirect: wgpu::Buffer,
    /// A single white texel, bound where a frame has no pre-pass depth to read.
    /// The wind volume the simulation reads (Phase 53d).
    wind_volume: wgpu::TextureView,
    no_depth: wgpu::TextureView,
    simulate_group: Option<wgpu::BindGroup>,
    draw_group: Option<wgpu::BindGroup>,
    /// Drops the dispatch covers this frame.
    dispatch: u32,
}

/// The Downlevel tier's copy of the occlusion map, and the readback that keeps it up to date.
///
/// A quarter-megabyte of depth, asked for after the map is rendered and taken up
/// [`OCCLUSION_READBACK_FRAMES`] frames later. The field it culls is therefore kept out from
/// under a roof by a map two frames old, which for static geometry is the same map.
struct CpuOcclusion {
    staging: wgpu::Buffer,
    ready: Arc<AtomicBool>,
    mapping: bool,
    /// The frame that recorded the copy in flight.
    copied_on: u64,
    /// The last map that arrived, row-major, and the view it was rendered from.
    heights: Vec<f32>,
    view: Option<OcclusionView>,
    /// The view the copy in flight was rendered from.
    pending: Option<OcclusionView>,
}

/// Rain and snow: the field, the occlusion map and everything drawn from them.
pub(crate) struct Precipitation {
    /// The wind volume's window this frame (Phase 53d): zero for none.
    wind_window: [f32; 4],
    /// What is falling, or `None` for nothing -- which is the whole feature switched off.
    frame: Option<PrecipitationFrame>,
    /// The frame before it, which is what a crossing is measured against.
    previous: Option<PrecipitationFrame>,
    /// Width and height of the occlusion map, which the tier decides.
    occlusion_size: u32,
    occlusion_texture: wgpu::Texture,
    occlusion_view: wgpu::TextureView,
    /// The view the map holds, and the frame it was rendered on.
    occlusion: Option<OcclusionView>,
    occlusion_frame: u64,
    /// This frame's view, whether or not it is rendered again.
    view: Option<OcclusionView>,
    /// Whether this frame renders the map.
    refresh: bool,
    frames: u64,
    uniform: wgpu::Buffer,
    debug_pipeline: wgpu::RenderPipeline,
    debug_group: wgpu::BindGroup,
    /// The Full tier's compute and draw; `None` on a device without compute shaders.
    gpu: Option<Gpu>,
    /// The Downlevel tier's map readback; `None` on the Full tier, which reads the map on the
    /// GPU where it was written.
    cpu_occlusion: Option<CpuOcclusion>,
    /// This frame's drops, on the Downlevel tier.
    cpu_drops: Vec<ParticleInstance>,
}

impl Precipitation {
    pub fn new(
        device: &wgpu::Device,
        caps: &RenderCaps,
        shaders: &PrecipitationShaders<'_>,
        frame_layout: &wgpu::BindGroupLayout,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let full = caps.compute_shaders && caps.storage_buffers && caps.indirect_draws;
        let occlusion_size = match full {
            true => OCCLUSION_SIZE_FULL,
            false => OCCLUSION_SIZE_DOWNLEVEL,
        };
        let occlusion_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee rain occlusion"),
            size: wgpu::Extent3d {
                width: occlusion_size,
                height: occlusion_size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let occlusion_view = occlusion_texture.create_view(&Default::default());
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee precipitation field"),
            size: size_of::<FieldUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let debug_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee rain occlusion debug layout"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        // Unfilterable float, not depth, and the map is a depth texture: a
                        // depth format may be bound either way, and this is the only view of
                        // it that takes the float option. A `textureLoad` from a depth image
                        // has no GLSL translation (see `precipitation_debug.wgsl`), so the
                        // depth declaration is what made every Downlevel sample panic while
                        // creating this pipeline. The texels read are the same.
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let debug_group = debug_bind_group(device, &debug_layout, &uniform, &occlusion_view);
        let debug_pipeline = debug_pipeline(device, &debug_layout, shaders.debug, cache);

        let gpu = match (full, shaders.simulate, shaders.draw) {
            (true, Some(simulate), Some(draw)) => {
                Some(Gpu::new(device, simulate, draw, frame_layout, cache))
            }
            _ => None,
        };
        let cpu_occlusion = (!full).then(|| CpuOcclusion::new(device, occlusion_size));
        Self {
            frame: None,
            previous: None,
            occlusion_size,
            occlusion_texture,
            occlusion_view,
            occlusion: None,
            occlusion_frame: 0,
            view: None,
            refresh: false,
            frames: 0,
            uniform,
            debug_pipeline,
            debug_group,
            gpu,
            cpu_occlusion,
            cpu_drops: Vec::new(),
            wind_window: [0.0; 4],
        }
    }

    /// What is falling, as the renderer was last told.
    pub fn frame(&self) -> Option<PrecipitationFrame> {
        self.frame
    }

    /// Sets what falls from now on. A frame that does not fall, or `None`, is nothing at all.
    ///
    /// The wind volume's view and this frame's window (Phase 53d): what the Full tier's drops
    /// are carried by where each one is.
    pub(crate) fn set_wind_volume(&mut self, view: &wgpu::TextureView, window: [f32; 4]) {
        self.wind_window = window;
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.wind_volume = view.clone();
        }
    }

    /// Switching the kind, or switching the feature on, throws away the hits and the splashes
    /// of whatever was falling before: a snowflake's landing is not a raindrop's, and a splash
    /// left over from the last shower would fade out under a clear sky.
    pub fn set_frame(&mut self, queue: &wgpu::Queue, frame: Option<PrecipitationFrame>) {
        let frame = frame.filter(PrecipitationFrame::falls);
        let restarted = match (self.frame, frame) {
            (Some(was), Some(now)) => was.kind != now.kind || was.seed != now.seed,
            (None, Some(_)) => true,
            _ => false,
        };
        if restarted {
            self.previous = None;
            if let Some(gpu) = &self.gpu {
                gpu.clear(queue);
            }
        }
        self.frame = frame;
    }

    /// The occlusion map, which the debug view and the Downlevel readback both read.
    pub fn occlusion_view(&self) -> &wgpu::TextureView {
        &self.occlusion_view
    }

    /// Whether this frame draws the occlusion map again.
    pub fn refreshes(&self) -> bool {
        self.refresh
    }

    /// Whether this frame's drops are stepped on the GPU.
    pub fn on_gpu(&self) -> bool {
        self.frame.is_some() && self.gpu.is_some()
    }

    /// Where the box of precipitation around `camera` starts.
    fn origin(kind: PrecipitationKind, camera: Vec3) -> Vec3 {
        let extent = kind.extent();
        Vec3::new(
            camera.x - extent.x * 0.5,
            camera.y - extent.y * BOX_BELOW,
            camera.z - extent.z * 0.5,
        )
    }

    /// Decides this frame's occlusion view, before the shadow views are laid out -- the map is
    /// drawn by the shadow pipelines, so the renderer has to know about it while it is still
    /// deciding what they draw.
    ///
    /// The centre is snapped to [`OCCLUSION_CELL`], so the map does not swim under the field as
    /// the camera walks; it is drawn again every [`OCCLUSION_PERIOD`] frames, or at once when
    /// the camera leaves the cell it was drawn for.
    pub fn begin_frame(&mut self, camera: Vec3) -> Option<OcclusionView> {
        self.frames = self.frames.wrapping_add(1);
        let Some(frame) = self.frame else {
            self.view = None;
            self.refresh = false;
            return None;
        };
        let snap = |v: f32| (v / OCCLUSION_CELL).round() * OCCLUSION_CELL;
        let centre = Vec3::new(snap(camera.x), snap(camera.y), snap(camera.z));
        let extent = frame.kind.extent();
        // The eye sits a cell above the top of the box and the map reaches a cell below the
        // bottom of it, so every height a drop can be at is inside the map's range -- and
        // "nothing was drawn" decodes below all of them. It is measured from the *snapped*
        // camera, so climbing a ladder does not redraw the map on every rung: a depth is only a
        // height once the eye it was measured from is known, and an eye that moved is a map
        // that has to be drawn again.
        let snapped = Self::origin(frame.kind, centre);
        let eye = snapped.y + extent.y + OCCLUSION_ABOVE;
        let range = extent.y + OCCLUSION_ABOVE + OCCLUSION_BELOW;
        let half = OCCLUSION_EXTENT * 0.5;
        // Straight down. Up is +Z, which puts south at the top of the map and east to the left
        // of it -- nothing samples it by hand, and the debug view turns it the right way round.
        let view = look_to_mat4(Vec3::new(centre.x, eye, centre.z), Vec3::NEG_Y, Vec3::Z);
        let projection = orthographic(-half, half, -half, half, 0.0, range);
        let view = OcclusionView {
            view_proj: projection * view,
            eye,
            range,
            centre,
        };
        self.refresh = match self.occlusion {
            Some(held) => {
                held.centre.x != centre.x
                    || held.centre.z != centre.z
                    || (held.eye - eye).abs() > f32::EPSILON * 64.0
                    || self.frames.wrapping_sub(self.occlusion_frame) >= OCCLUSION_PERIOD
            }
            None => true,
        };
        if self.refresh {
            self.occlusion = Some(view);
            self.occlusion_frame = self.frames;
        }
        // The map that is there is the one the field reads, refreshed or not.
        self.view = self.occlusion;
        self.view
    }

    /// Writes this frame's uniform and makes the bind groups, after the pre-pass is decided.
    ///
    /// `scene_depth` is the pre-pass depth as a colour, or `None` in a frame that has no
    /// pre-pass, in which case nothing that moves occludes the rain and the occlusion map is
    /// the only collision there is. `size` is the frame's, which the depth is read at and the
    /// debug view is fitted to.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: Vec3,
        view_proj: Mat4,
        size: (u32, u32),
        scene_depth: Option<&wgpu::TextureView>,
    ) {
        self.cpu_drops.clear();
        let (Some(frame), Some(view)) = (self.frame, self.view) else {
            // Nothing falls: the buffers keep whatever the last storm left in them, and the
            // count that says how much of them to look at goes to zero.
            if let Some(gpu) = self.gpu.as_mut() {
                gpu.dispatch = 0;
            }
            return;
        };
        let full = self.gpu.is_some();
        let drops = frame.drops(full);
        let extent = frame.kind.extent();
        let origin = Self::origin(frame.kind, camera);
        let previous = self.previous.unwrap_or(frame);
        let (drift, falls) = drift_of(&frame, extent);
        let (drift_before, falls_before) = drift_of(&previous, extent);
        let uniform = FieldUniform {
            origin: origin.extend(frame.seconds() as f32).to_array(),
            extent: extent.extend(previous.seconds() as f32).to_array(),
            wind: frame.wind.extend(frame.gust.clamp(0.0, 1.0)).to_array(),
            fall: [
                frame.kind.fall_speed(),
                frame.kind.radius(),
                frame.kind.streak_seconds(),
                frame.kind.flutter(),
            ],
            drift,
            previous: drift_before,
            camera: camera.extend(SPLASH_SECONDS).to_array(),
            depth: [
                f32::from(u8::from(scene_depth.is_some())),
                size.0.max(1) as f32,
                size.1.max(1) as f32,
                self.occlusion_size as f32,
            ],
            occlusion: [view.range, view.eye, 0.0, 0.0],
            counts: [drops, 0, frame.kind.code(), SPLASH_SLOTS],
            seed: [frame.seed as u32, (frame.seed >> 32) as u32, 0, 0],
            falls: [falls, falls_before, 0, 0],
            // Halved here rather than in the shader: the vertex stage works in half-lengths
            // from the drop's centre, and halving a constant once a frame is cheaper than
            // halving it once a vertex.
            streak: [
                RAIN_STREAK_MAX_METRES * 0.5,
                RAIN_STREAK_MAX_PIXELS * 0.5,
                RAIN_FADE_START,
                RAIN_FADE_END,
            ],
            occlusion_view_proj: view.view_proj.to_cols_array_2d(),
            view_proj: view_proj.to_cols_array_2d(),
            wind_volume: self.wind_window,
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
        self.previous = Some(frame);

        match self.gpu.as_mut() {
            Some(gpu) => gpu.prepare(
                device,
                queue,
                &self.uniform,
                drops,
                &self.occlusion_view,
                scene_depth,
            ),
            None => {
                let heights = self.cpu_occlusion.as_ref().and_then(CpuOcclusion::map);
                self.cpu_drops = cpu_field(&frame, origin, drops, drift, heights);
            }
        }
    }

    /// This frame's drops on the Downlevel tier, for the tier's own particle draw.
    pub fn cpu_drops(&self) -> &[ParticleInstance] {
        &self.cpu_drops
    }

    /// Steps the field and works out its splashes (Full tier).
    pub fn run(&self, encoder: &mut wgpu::CommandEncoder) {
        let Some(gpu) = self.gpu.as_ref().filter(|_| self.frame.is_some()) else {
            return;
        };
        gpu.run(encoder);
    }

    /// Draws the drops and then the splashes over them, into a pass whose group 0 is the
    /// frame's (the drops are lit by it).
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, frame_bind_group: &wgpu::BindGroup) {
        let Some(gpu) = self.gpu.as_ref().filter(|_| self.frame.is_some()) else {
            return;
        };
        gpu.draw(pass, frame_bind_group);
    }

    /// Draws the occlusion map over the finished scene (the `RainOcclusion` debug view).
    pub fn draw_debug(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee rain occlusion debug"),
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
            timestamp_writes: crate::gpu_timing::stamp().render(),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.debug_pipeline);
        pass.set_bind_group(0, &self.debug_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Asks for a copy of the occlusion map (Downlevel tier), once the frame that drew it has
    /// been recorded.
    pub fn record_occlusion_readback(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let (Some(cpu), Some(view), true) =
            (self.cpu_occlusion.as_mut(), self.occlusion, self.refresh)
        else {
            return;
        };
        cpu.record(
            encoder,
            &self.occlusion_texture,
            self.occlusion_size,
            view,
            self.frames,
        );
    }

    /// Asks for the copy to be mapped, once the frame that made it has been submitted.
    pub fn start_occlusion_readback(&mut self) {
        if let Some(cpu) = self.cpu_occlusion.as_mut() {
            cpu.start();
        }
    }

    /// Takes the last copy up, on the frame [`OCCLUSION_READBACK_FRAMES`] after the one that made
    /// it.
    pub fn poll_occlusion(&mut self, device: &wgpu::Device) {
        if let Some(cpu) = self.cpu_occlusion.as_mut() {
            cpu.poll(device, self.frames);
        }
    }

    /// The hits in every splash slot, read back. Empty where the feature is off or the tier
    /// has no hit buffer.
    pub fn read_hits(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Vec<PrecipitationHit> {
        self.gpu
            .as_ref()
            .map(|gpu| gpu.read_hits(device, queue))
            .unwrap_or_default()
    }

    /// What the field has been doing, read back.
    pub fn read_counters(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> PrecipitationCounters {
        self.gpu
            .as_ref()
            .map(|gpu| gpu.read_counters(device, queue))
            .unwrap_or_default()
    }

    /// Every drop the last frame placed: where it is and how wide it is (0 where it is under
    /// something and not drawn). What the tests that are about the box read.
    pub fn read_drops(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Vec<PrecipitationDropGpu> {
        match self.gpu.as_ref() {
            Some(gpu) => gpu.read_drops(device, queue),
            None => self
                .cpu_drops
                .iter()
                .map(|instance| PrecipitationDropGpu {
                    position_radius: [
                        instance.center[0],
                        instance.center[1],
                        instance.center[2],
                        instance.size * 0.5,
                    ],
                    ..Default::default()
                })
                .collect(),
        }
    }

    /// Zeroes the running hit and spawn counters.
    pub fn reset_counters(&self, queue: &wgpu::Queue) {
        if let Some(gpu) = &self.gpu {
            queue.write_buffer(&gpu.counters, 0, bytemuck::cast_slice(&[0u32; 4]));
        }
    }
}

/// How far the field has drifted, wrapped into one box, and how many whole boxes it has fallen
/// through. Worked out in `f64` and handed over already wrapped, because after an hour of rain
/// the unwrapped number no longer has millimetres in it.
///
/// The fourth component is the clock the flutter is sampled at, wrapped for the same reason.
fn drift_of(frame: &PrecipitationFrame, extent: Vec3) -> ([f32; 4], i32) {
    let seconds = frame.seconds();
    let wrap = |v: f64, e: f32| {
        let e = f64::from(e.max(1e-3));
        (v - e * (v / e).floor()) as f32
    };
    let fall = f64::from(frame.wind.y - frame.kind.fall_speed()) * seconds;
    let falls = -(fall / f64::from(extent.y.max(1e-3))).floor();
    let drift = [
        wrap(f64::from(frame.wind.x) * seconds, extent.x),
        wrap(fall, extent.y),
        wrap(f64::from(frame.wind.z) * seconds, extent.z),
        (seconds - FLUTTER_WRAP * (seconds / FLUTTER_WRAP).floor()) as f32,
    ];
    (drift, falls as i32)
}

/// The per-drop hash, the same one `common/precipitation.wgsl` computes.
fn hash(index: u32, seed: u32) -> u32 {
    let mut x = index ^ seed.wrapping_mul(0x9e37_79b9);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

fn random(index: u32, stream: u32, seed: u32) -> f32 {
    (hash(index.wrapping_mul(STREAMS).wrapping_add(stream), seed) >> 8) as f32 / 16_777_216.0
}

/// Where drop `index` is in the box, in the box's own coordinates and before the wrap: the same
/// closed form `precipitation_offset` computes on the GPU.
fn offset_of(frame: &PrecipitationFrame, extent: Vec3, index: u32, drift: [f32; 4]) -> Vec3 {
    let seed = frame.seed as u32;
    let base = Vec3::new(
        random(index, 0, seed),
        random(index, 1, seed),
        random(index, 2, seed),
    ) * extent;
    let mut flutter = Vec3::ZERO;
    if frame.kind.flutter() > 0.0 {
        let phase = random(index, 3, seed) * std::f32::consts::TAU;
        let rate = 0.7 + random(index, 4, seed);
        let clock = drift[3];
        flutter = Vec3::new(
            (clock * rate + phase).sin(),
            0.0,
            (clock * rate * 0.83 + phase * 1.7).cos(),
        ) * frame.kind.flutter();
    }
    base + Vec3::new(drift[0], drift[1], drift[2]) + flutter
}

/// The Downlevel tier's field: the same closed form, stepped on the CPU, as the instances the
/// tier's particle path draws.
///
/// No collision (the roadmap's own line for this tier), so a drop is drawn all the way down the
/// box -- except under a roof, which the occlusion map still settles: a drop below the topmost
/// static surface over it is dropped, which is the part a player would otherwise notice.
fn cpu_field(
    frame: &PrecipitationFrame,
    origin: Vec3,
    drops: u32,
    drift: [f32; 4],
    occlusion: Option<(&[f32], OcclusionView, u32)>,
) -> Vec<ParticleInstance> {
    let extent = frame.kind.extent();
    let radius = frame.kind.radius();
    let streak = frame.kind.streak_seconds();
    // A dot the size of a raindrop is invisible at a tier that cannot stretch it into a
    // streak, so a Downlevel drop is drawn as wide as a streak is long: the same amount of
    // rain, spent on fewer and larger marks. Sleet is drawn the same way at its own length;
    // the round kinds at their own size, and hail a little larger so a stone reads as one.
    let size = if streak > 0.0 {
        (radius * 2.0).max(frame.kind.fall_speed() * streak * 0.5)
    } else if frame.kind.bounces() {
        radius * 3.0
    } else {
        radius * 2.0
    };
    let colour = frame.kind.look();
    let fall_speed = (frame.kind.fall_speed() - frame.wind.y).max(0.1);
    (0..drops)
        .filter_map(|index| {
            let offset = offset_of(frame, extent, index, drift);
            let local = offset - extent * (offset / extent).floor();
            let mut position = origin + local;
            if let Some((heights, view, size)) = occlusion {
                let surface = surface_height(heights, &view, size, position);
                if position.y <= surface {
                    // A stone that struck bounces back up for a moment (the same arc the
                    // Full tier's `drop_state` draws); everything else stops where it lands.
                    let arc = frame
                        .kind
                        .bounces()
                        .then(|| hail_bounce(surface - position.y, fall_speed));
                    match arc.flatten() {
                        Some(height) => position.y = surface + height,
                        None => return None,
                    }
                }
            }
            Some(ParticleInstance {
                center: position.to_array(),
                size,
                color: colour,
                ..Default::default()
            })
        })
        .collect()
}

/// How high a hailstone is above what it struck, `below` metres of fall after striking it at
/// `fall_speed`: it leaves the surface at [`HAIL_RESTITUTION`] of its speed and comes back down
/// under [`HAIL_GRAVITY`]; `None` once it has landed again, when it lies with the rest. The
/// same arc `precipitation_hail_bounce` computes on the GPU.
pub fn hail_bounce(below: f32, fall_speed: f32) -> Option<f32> {
    let fall_speed = fall_speed.max(0.1);
    let t = below.max(0.0) / fall_speed;
    let up = fall_speed * HAIL_RESTITUTION;
    let flight = 2.0 * up / HAIL_GRAVITY;
    (t < flight).then_some(up * t - 0.5 * HAIL_GRAVITY * t * t)
}

/// The height of the topmost static surface under `position`, from a copy of the occlusion map
/// on the CPU. Far below the world where the map says nothing was drawn.
fn surface_height(heights: &[f32], view: &OcclusionView, size: u32, position: Vec3) -> f32 {
    let clip = view.view_proj * position.extend(1.0);
    if clip.w.abs() < 1e-6 {
        return f32::MIN;
    }
    let ndc = clip.truncate() / clip.w;
    if ndc.x.abs() > 1.0 || ndc.y.abs() > 1.0 {
        return f32::MIN;
    }
    let u = (ndc.x * 0.5 + 0.5) * size as f32;
    let v = (0.5 - ndc.y * 0.5) * size as f32;
    let x = (u as u32).min(size - 1) as usize;
    let y = (v as u32).min(size - 1) as usize;
    let depth = heights[y * size as usize + x];
    if depth >= 1.0 {
        return f32::MIN;
    }
    view.eye - depth * view.range
}

impl Gpu {
    fn new(
        device: &wgpu::Device,
        simulate: &str,
        draw: &str,
        frame_layout: &wgpu::BindGroupLayout,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let simulate_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee precipitation simulation layout"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::COMPUTE),
                storage_entry(1, false),
                storage_entry(2, false),
                storage_entry(3, false),
                storage_entry(4, false),
                storage_entry(5, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                // The wind round the camera (Phase 53d).
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee precipitation simulation shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(simulate)),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee precipitation simulation layout"),
            bind_group_layouts: &[Some(&simulate_layout)],
            immediate_size: 0,
        });
        let compute = |label, entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache,
            })
        };
        let simulate = compute("ackee precipitation simulation", "cs_precipitation");
        let splashes = compute("ackee precipitation splashes", "cs_splashes");

        let draw_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee precipitation draw layout"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                storage_entry_at(1, wgpu::ShaderStages::VERTEX, true),
                storage_entry_at(2, wgpu::ShaderStages::VERTEX, true),
            ],
        });
        let draw_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee precipitation shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(draw)),
        });
        let draw_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee precipitation draw layout"),
            bind_group_layouts: &[Some(frame_layout), Some(&draw_layout)],
            immediate_size: 0,
        });
        let render = |label, vertex, fragment| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&draw_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &draw_module,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState {
                    // A streak is seen from both sides as it turns.
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: crate::renderer::DEPTH_FORMAT,
                    // Behind the world, in front of nothing: a drop is hidden by what it is
                    // behind and writes no depth of its own, as every transparent thing does.
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &draw_module,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: crate::post::HDR_FORMAT,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache,
            })
        };
        let drop_pipeline = render("ackee precipitation drops", "vs_drop", "fs_drop");
        let splash_pipeline = render("ackee precipitation splashes", "vs_splash", "fs_splash");

        let storage = |label, size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        };
        Self {
            simulate_layout,
            simulate,
            splashes,
            draw_layout,
            drop_pipeline,
            splash_pipeline,
            // Grown to the field's size the first frame anything falls; a scene with no
            // weather in it never pays for the three megabytes.
            drops: storage(
                "ackee precipitation drops",
                size_of::<PrecipitationDropGpu>() as u64,
            ),
            drop_capacity: 1,
            claims: storage(
                "ackee precipitation splash claims",
                u64::from(SPLASH_SLOTS) * 4,
            ),
            counters: storage("ackee precipitation counters", 16),
            hits: storage(
                "ackee precipitation hits",
                u64::from(SPLASH_SLOTS) * size_of::<PrecipitationHit>() as u64,
            ),
            indirect: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee precipitation splash draw"),
                size: 16,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::INDIRECT
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            no_depth: white_texel(device),
            wind_volume: crate::wind_volume::still_air(device),
            simulate_group: None,
            draw_group: None,
            dispatch: 0,
        }
    }

    /// Throws away the hits, the splashes and the claims: what one kind of weather left behind
    /// is not what the next one would have.
    fn clear(&self, queue: &wgpu::Queue) {
        queue.write_buffer(
            &self.hits,
            0,
            &vec![0u8; SPLASH_SLOTS as usize * size_of::<PrecipitationHit>()],
        );
        queue.write_buffer(&self.claims, 0, &vec![0u8; SPLASH_SLOTS as usize * 4]);
    }

    fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        uniform: &wgpu::Buffer,
        drops: u32,
        occlusion: &wgpu::TextureView,
        scene_depth: Option<&wgpu::TextureView>,
    ) {
        self.dispatch = drops;
        if drops > self.drop_capacity {
            self.drop_capacity = drops.next_power_of_two();
            self.drops = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee precipitation drops"),
                size: u64::from(self.drop_capacity) * size_of::<PrecipitationDropGpu>() as u64,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            self.draw_group = None;
            self.simulate_group = None;
        }
        // This frame's alive count starts at zero; the hits and the spawns are running totals
        // and are only ever reset by hand.
        queue.write_buffer(&self.counters, 8, bytemuck::cast_slice(&[0u32, 0]));
        let depth = scene_depth.unwrap_or(&self.no_depth);
        fn entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            }
        }
        // The scene depth is a new texture whenever the frame is resized, so the group is
        // remade every frame rather than cached against something that would have to be
        // compared. Two bind groups a frame is nothing beside a hundred thousand drops.
        self.simulate_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee precipitation simulation"),
            layout: &self.simulate_layout,
            entries: &[
                entry(0, uniform),
                entry(1, &self.drops),
                entry(2, &self.claims),
                entry(3, &self.counters),
                entry(4, &self.hits),
                entry(5, &self.indirect),
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(occlusion),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(&self.wind_volume),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
            ],
        }));
        if self.draw_group.is_none() {
            self.draw_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee precipitation draw"),
                layout: &self.draw_layout,
                entries: &[
                    entry(0, uniform),
                    entry(1, &self.drops),
                    entry(2, &self.hits),
                ],
            }));
        }
    }

    fn run(&self, encoder: &mut wgpu::CommandEncoder) {
        let (Some(group), true) = (self.simulate_group.as_ref(), self.dispatch > 0) else {
            return;
        };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee precipitation"),
            timestamp_writes: crate::gpu_timing::stamp().compute(),
        });
        pass.set_bind_group(0, group, &[]);
        pass.set_pipeline(&self.simulate);
        pass.dispatch_workgroups(self.dispatch.div_ceil(64), 1, 1);
        // The splashes read the claims the dispatch above wrote, so they are a dispatch of
        // their own rather than a tail of that one: a workgroup cannot wait on its siblings.
        pass.set_pipeline(&self.splashes);
        pass.dispatch_workgroups(SPLASH_SLOTS.div_ceil(64), 1, 1);
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>, frame_bind_group: &wgpu::BindGroup) {
        let (Some(group), true) = (self.draw_group.as_ref(), self.dispatch > 0) else {
            return;
        };
        pass.set_bind_group(0, frame_bind_group, &[]);
        pass.set_bind_group(1, group, &[]);
        pass.set_pipeline(&self.drop_pipeline);
        pass.draw(0..6, 0..self.dispatch);
        pass.set_pipeline(&self.splash_pipeline);
        pass.draw_indirect(&self.indirect, 0);
    }

    fn read_counters(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> PrecipitationCounters {
        let words: Vec<u32> = read_buffer(device, queue, &self.counters, 16);
        PrecipitationCounters {
            hits: words.first().copied().unwrap_or(0),
            spawns: words.get(1).copied().unwrap_or(0),
            alive: words.get(2).copied().unwrap_or(0),
        }
    }

    fn read_hits(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Vec<PrecipitationHit> {
        read_buffer(
            device,
            queue,
            &self.hits,
            u64::from(SPLASH_SLOTS) * size_of::<PrecipitationHit>() as u64,
        )
    }

    fn read_drops(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Vec<PrecipitationDropGpu> {
        if self.dispatch == 0 {
            return Vec::new();
        }
        read_buffer(
            device,
            queue,
            &self.drops,
            u64::from(self.dispatch) * size_of::<PrecipitationDropGpu>() as u64,
        )
    }
}

impl CpuOcclusion {
    fn new(device: &wgpu::Device, size: u32) -> Self {
        Self {
            staging: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee rain occlusion readback"),
                size: u64::from(size) * u64::from(size) * 4,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            ready: Arc::new(AtomicBool::new(false)),
            mapping: false,
            copied_on: 0,
            heights: Vec::new(),
            view: None,
            pending: None,
        }
    }

    /// The map on the CPU, with the view it was rendered from and its size.
    fn map(&self) -> Option<(&[f32], OcclusionView, u32)> {
        let view = self.view?;
        let size = (self.heights.len() as f64).sqrt() as u32;
        (size > 0).then_some((self.heights.as_slice(), view, size))
    }

    fn record(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        size: u32,
        view: OcclusionView,
        frame: u64,
    ) {
        if self.mapping || self.pending.is_some() {
            return;
        }
        self.copied_on = frame;
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::DepthOnly,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    // A kilobyte a row at 256 texels, which is four times the alignment wgpu
                    // asks for, so the copy is one block with no padding to unpick.
                    bytes_per_row: Some(size * 4),
                    rows_per_image: Some(size),
                },
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
        );
        self.pending = Some(view);
    }

    /// Maps the copy, once the frame that made it has been submitted.
    fn start(&mut self) {
        if self.mapping || self.pending.is_none() {
            return;
        }
        self.mapping = true;
        self.ready.store(false, Ordering::Release);
        let ready = self.ready.clone();
        self.staging
            .map_async(wgpu::MapMode::Read, .., move |result| {
                ready.store(result.is_ok(), Ordering::Release);
            });
    }

    /// Takes the copy up on its frame, `frame` being the one about to place the field.
    fn poll(&mut self, device: &wgpu::Device, frame: u64) {
        if !self.mapping || frame.wrapping_sub(self.copied_on) < OCCLUSION_READBACK_FRAMES {
            return;
        }
        let _ = device.poll(wgpu::PollType::Poll);
        // A browser cannot wait on the GPU, so there the map is taken on the first frame it is
        // there by; everywhere else this is the frame, and the copy is finished first.
        #[cfg(not(target_arch = "wasm32"))]
        if !self.ready.load(Ordering::Acquire) {
            let _ = device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(5)),
            });
        }
        if !self.ready.load(Ordering::Acquire) {
            return;
        }
        if let Ok(bytes) = self.staging.get_mapped_range(..) {
            self.heights = bytemuck::cast_slice::<u8, f32>(&bytes).to_vec();
            drop(bytes);
            self.view = self.pending;
        }
        self.staging.unmap();
        self.mapping = false;
        self.pending = None;
    }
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

fn storage_entry(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    storage_entry_at(binding, wgpu::ShaderStages::COMPUTE, read_only)
}

fn storage_entry_at(
    binding: u32,
    visibility: wgpu::ShaderStages,
    read_only: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn debug_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &wgpu::Buffer,
    occlusion: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ackee rain occlusion debug"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(occlusion),
            },
        ],
    })
}

fn debug_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    shader: &str,
    cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ackee rain occlusion debug shader"),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(shader)),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ackee rain occlusion debug layout"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("ackee rain occlusion debug"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_occlusion"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_occlusion"),
            compilation_options: Default::default(),
            targets: &[Some(crate::post::HDR_FORMAT.into())],
        }),
        multiview_mask: None,
        cache,
    })
}

/// A single white texel: what the simulation binds where a frame has no pre-pass depth, so
/// that nothing is ever in front of a drop rather than everything being.
fn white_texel(device: &wgpu::Device) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ackee precipitation depth stand-in"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    texture.create_view(&Default::default())
}

/// Copies a buffer out and waits for it. For the tools and the tests: a frame never does this.
fn read_buffer<T: Pod>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    buffer: &wgpu::Buffer,
    size: u64,
) -> Vec<T> {
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee precipitation readback"),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("ackee precipitation readback"),
    });
    encoder.copy_buffer_to_buffer(buffer, 0, &staging, 0, size);
    queue.submit([encoder.finish()]);
    staging.map_async(wgpu::MapMode::Read, .., |_| {});
    if device.poll(wgpu::PollType::wait_indefinitely()).is_err() {
        return Vec::new();
    }
    let Ok(bytes) = staging.get_mapped_range(..) else {
        return Vec::new();
    };
    let values = bytemuck::cast_slice::<u8, T>(&bytes).to_vec();
    drop(bytes);
    staging.unmap();
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rain(tick: u64) -> PrecipitationFrame {
        PrecipitationFrame {
            kind: PrecipitationKind::Rain,
            intensity: 1.0,
            wind: Vec3::new(3.0, 0.0, -1.0),
            gust: 0.2,
            tick,
            seed: 0x5eed,
        }
    }

    #[test]
    fn nothing_falls_without_an_intensity() {
        assert!(!PrecipitationFrame::default().falls());
        assert!(
            !PrecipitationFrame {
                intensity: f32::NAN,
                ..rain(0)
            }
            .falls()
        );
        assert!(rain(0).falls());
        assert_eq!(rain(0).drops(true), RAIN_DROPS);
        assert_eq!(rain(0).drops(false), DOWNLEVEL_DROPS);
        assert_eq!(
            PrecipitationFrame {
                intensity: 0.25,
                ..rain(0)
            }
            .drops(true),
            RAIN_DROPS / 4
        );
    }

    #[test]
    fn every_drop_stays_in_the_box_however_far_the_camera_goes() {
        let frame = rain(0);
        let extent = frame.kind.extent();
        // A day of rain and a thousand kilometres of walking.
        for tick in [0u64, 1, 60, 60 * 60 * 24] {
            let frame = rain(tick);
            let (drift, _) = drift_of(&frame, extent);
            for camera in [Vec3::ZERO, Vec3::new(1000.0, 3.0, -1000.0)] {
                let origin = Precipitation::origin(frame.kind, camera);
                for index in [0u32, 1, 999, 99_999] {
                    let offset = offset_of(&frame, extent, index, drift);
                    let local = offset - extent * (offset / extent).floor();
                    assert!(
                        local.cmpge(Vec3::ZERO).all() && local.cmplt(extent).all(),
                        "drop {index} left the box at tick {tick}: {local}"
                    );
                    let world = origin + local;
                    assert!(
                        (world - camera).abs().cmple(extent).all(),
                        "drop {index} is {world} with the camera at {camera}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_clock_wraps_but_the_fall_count_does_not() {
        let extent = RAIN_EXTENT;
        // One box of fall takes extent.y / fall_speed seconds, which is 200 ticks at 30 m and
        // 9 m/s. Every whole box the field has fallen through is counted, not wrapped away.
        let (_, first) = drift_of(&rain(0), extent);
        assert_eq!(first, 0);
        let period = (f64::from(extent.y) / f64::from(RAIN_FALL_SPEED) / TICK_SECONDS) as u64;
        let (_, one) = drift_of(&rain(period), extent);
        assert_eq!(one, 1, "one box of fall is one fall");
        let (_, many) = drift_of(&rain(period * 37), extent);
        assert_eq!(many, 37);
        // And the wrapped drift stays inside the box, whatever the clock says.
        for tick in [1u64, 199, 200, 201, 100_000] {
            let (drift, _) = drift_of(&rain(tick), extent);
            assert!(
                drift[1] >= 0.0 && drift[1] < extent.y,
                "the drift left the box at tick {tick}: {drift:?}"
            );
        }
    }

    #[test]
    fn the_same_tick_places_the_same_drops() {
        let extent = SNOW_EXTENT;
        let snow = |tick| PrecipitationFrame {
            kind: PrecipitationKind::Snow,
            ..rain(tick)
        };
        let (drift, _) = drift_of(&snow(4_321), extent);
        let (again, _) = drift_of(&snow(4_321), extent);
        assert_eq!(drift, again);
        for index in [0u32, 7, 4_000] {
            assert_eq!(
                offset_of(&snow(4_321), extent, index, drift),
                offset_of(&snow(4_321), extent, index, again)
            );
        }
        // A different seed is a different storm.
        let other = PrecipitationFrame {
            seed: 0x1234,
            ..snow(4_321)
        };
        assert_ne!(
            offset_of(&snow(4_321), extent, 3, drift),
            offset_of(&other, extent, 3, drift)
        );
    }

    /// Phase 53c: every kind is a field of its own -- its own count, speed, size, look and
    /// code -- and rain and snow are what they were.
    #[test]
    fn each_kind_falls_its_own_way() {
        let kinds = PrecipitationKind::ALL;
        for (i, a) in kinds.iter().enumerate() {
            assert_eq!(a.code(), i as u32);
            for b in &kinds[i + 1..] {
                assert!(
                    (a.fall_speed(), a.radius(), a.look())
                        != (b.fall_speed(), b.radius(), b.look()),
                    "{a:?} and {b:?} fall alike"
                );
            }
            let hit = PrecipitationHit {
                normal_kind: [0.0, 1.0, 0.0, (a.code() + 1) as f32],
                ..Default::default()
            };
            assert_eq!(hit.kind(), Some(*a), "a hit remembers what landed");
        }
        assert_eq!(
            PrecipitationKind::Rain.streak_seconds(),
            RAIN_STREAK_SECONDS
        );
        assert_eq!(PrecipitationKind::Snow.flutter(), SNOW_FLUTTER);
        assert_eq!(PrecipitationKind::Rain.look(), [0.62, 0.66, 0.72, 0.35]);
        assert_eq!(PrecipitationKind::Snow.look(), [0.95, 0.96, 1.0, 0.85]);
        // Dust and ash are carried by the wind far more than they fall: in a 10 m/s wind a
        // mote goes sixty times as far sideways as down.
        for kind in [PrecipitationKind::Dust, PrecipitationKind::Ash] {
            assert!(10.0 / kind.fall_speed() > 15.0, "{kind:?}");
        }
        assert!(PrecipitationKind::Hail.bounces());
        assert!(kinds.iter().filter(|k| k.bounces()).count() == 1);
    }

    /// Phase 53c: a hailstone leaves what it struck at a third of its speed, rises and comes
    /// back down, and then lies still; the arc is continuous at the strike.
    #[test]
    fn a_hailstone_bounces_once_and_lies() {
        let speed = HAIL_FALL_SPEED;
        assert_eq!(hail_bounce(0.0, speed), Some(0.0));
        let up = speed * HAIL_RESTITUTION;
        let top = up * up / (2.0 * HAIL_GRAVITY);
        // At the top of the arc: half its flight, which is `up / g` seconds after the strike.
        let below_at_top = speed * up / HAIL_GRAVITY;
        let height = hail_bounce(below_at_top, speed).unwrap();
        assert!((height - top).abs() < 1e-4, "{height} against {top}");
        assert!(top > 0.5 && top < 2.0, "a stone bounces knee high: {top} m");
        // Past its flight it has landed again.
        assert_eq!(hail_bounce(below_at_top * 2.0 + 0.01, speed), None);
    }

    /// Phase 53c, the Downlevel tier: over a floor, hail is drawn bouncing above it while rain
    /// at the same tick is gone below it, and every stone drawn is on or over the floor.
    #[test]
    fn downlevel_hail_bounces_off_the_occlusion_map() {
        let floor = 0.0f32;
        let camera = Vec3::new(0.0, 1.7, 0.0);
        let size = 16u32;
        let centre = Vec3::ZERO;
        let range = 60.0f32;
        let eye = 40.0f32;
        let half = OCCLUSION_EXTENT * 0.5;
        let view = look_to_mat4(Vec3::new(centre.x, eye, centre.z), Vec3::NEG_Y, Vec3::Z);
        let view = OcclusionView {
            view_proj: orthographic(-half, half, -half, half, 0.0, range) * view,
            eye,
            range,
            centre,
        };
        // The depth of a floor at y = 0 from an eye at 40 over a range of 60.
        let heights = vec![(eye - floor) / range; (size * size) as usize];
        let frame = |kind| PrecipitationFrame {
            kind,
            intensity: 1.0,
            wind: Vec3::ZERO,
            gust: 0.0,
            tick: 600,
            seed: 0x5eed,
        };
        let draw = |kind| {
            let frame = frame(kind);
            let extent = kind.extent();
            let origin = Precipitation::origin(kind, camera);
            let (drift, _) = drift_of(&frame, extent);
            cpu_field(&frame, origin, 4_000, drift, Some((&heights, view, size)))
        };
        let hail = draw(PrecipitationKind::Hail);
        let rain = draw(PrecipitationKind::Rain);
        assert!(hail.iter().all(|p| p.center[1] >= floor - 1e-4));
        assert!(rain.iter().all(|p| p.center[1] > floor));
        // Some stones are in the air off the floor: lower than any stone still falling could
        // be at its fall's start, and more of them than rain has drops that low.
        let low =
            |field: &[ParticleInstance]| field.iter().filter(|p| p.center[1] < floor + 1.0).count();
        assert!(
            low(&hail) > low(&rain),
            "hail bounces where rain stops: {} against {}",
            low(&hail),
            low(&rain)
        );
        assert_ne!(hail[0].color, rain[0].color);
    }
}
