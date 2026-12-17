//! Surface state: how wet the ground is, how deep the snow lies on it and where something has
//! walked through that snow, per two-metre cell, in a window that follows the camera.
//!
//! The weather is one global state, and a global state cannot say that the yard is soaked and
//! the barn floor is dry. That difference is what everything downstream wants -- the shader
//! darkens albedo where it is wet, the terrain lifts its vertices where snow lies, physics
//! lowers friction where there is water -- so it lives here, on the CPU, as the authoritative
//! copy. The GPU gets a picture of it ([`SurfaceGrid::pack`]) and draws from that; nothing
//! reads the picture back.
//!
//! **Where the difference comes from.** Three inputs decide a cell: the baked sky exposure
//! under it (a cell that cannot see the sky is never rained on), the ground's slope (snow does
//! not sit on a cliff) and the weather. Exposure and slope are properties of the world and are
//! sampled from the terrain and the cooked `.expo` map. The weather is the same everywhere
//! unless the weather map varies (Phase 53): then each cell has its own, sampled from the field
//! at the ground's height under it, so a hill under a cold volume gathers snow while the shore
//! below it is rained on, and a storm wets the ground it crosses and not the ground it hasn't
//! reached. A cell's weather is sampled again with its band of rows (below), so it follows the
//! field a few ticks behind.
//!
//! **The window.** [`WINDOW_CELLS`] squared cells of [`CELL_SIZE`] metres, so 512 m around the
//! active camera, shifted by whole cells as the camera moves so the overlap keeps its state
//! and only the newly entered strip is initialised -- from the weather's own `wetness` and
//! `snow_cover`, so the edge of the window agrees with the global parameter rather than
//! stepping at it. Ground beyond the window answers from those globals too.
//!
//! **What it costs.** Most ticks of most games change nothing here: the ground is what it was,
//! it is not raining, and a dry cell dries to a dry cell. So the ground is read again only
//! when something says it may differ ([`GroundState`]) and a row of cells that nothing can change
//! is left alone ([`Still`]). Both leave out only work whose result is the value already there,
//! bit for bit; what is left is done across the threads, a row at a time, and no row reads
//! another.
//!
//! **Determinism.** Flat `Vec<f32>`, fixed loop order, no hash maps and no clock: the state
//! after N ticks is a pure function of the weather and the camera path, so
//! [`SurfaceGrid::hash`] goes in the report beside the weather's and two runs on any number of
//! threads agree. The grid is stepped by one system, [`update_surface`], and marked by one
//! other, [`update_surface_tracks`]; nothing else writes it.
//!
//! **Tracks.** A grounded character controller and a dynamic body resting on the ground press
//! their own footprints into the snow each tick, at their collider's radius and (for a body) a
//! depth from its mass; see [`update_surface_tracks`] for the rules and the constants around
//! it. Snowfall fills them back in over [`SurfaceSettings::track_refill_seconds`].
//!
//! **What is still owed** (milestone 21g): the shading of the snow and of the tracks -- the
//! terrain vertex shader lowering the ground where a track lies and meshes showing it as a
//! normal change -- is the renderer's half of the same milestone.

use std::path::{Path, PathBuf};

use ackee_asset::sky_exposure::SkyExposure;
use ackee_core::FixedTime;
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, SystemAccess, WorldView};
use ackee_render::{Camera, Renderer};
use ackee_scene::Transform;
use ackee_scene::hierarchy::{Hierarchy, world_transform};
use ackee_terrain::{Terrain, TerrainQuery};

use crate::terrain_streaming::TerrainStream;
use crate::weather::Weather;

/// Metres a cell. Two is the coarsest a footprint can be seen in and the finest a 512-metre
/// window can afford: 256 × 256 cells is three floats over 65,536 cells, 768 KB of state.
pub const CELL_SIZE: f32 = 2.0;
/// Cells along each side of the window that follows the camera.
pub const WINDOW_CELLS: u32 = 256;
/// The snow depth [`SurfaceGrid::pack`] normalises against, and the depth the melt times are
/// quoted for. Deeper snow than this is still simulated; it just packs as 255.
pub const MAX_SNOW_DEPTH: f32 = 0.5;
/// The global material parameter the weather writes each frame: global wetness, snow cover,
/// temperature in °C, and a spare.
pub const WETNESS_PARAMETER: &str = "wetness";
/// The window is refreshed from the terrain a band of rows at a time, this many ticks to the
/// full sweep, so a tick costs one band of terrain queries rather than 65,536 of them. A cell
/// the window has just entered is refreshed at once and does not wait for its band.
pub const REFRESH_BANDS: u32 = 16;

/// How fast ground wets, dries, gathers snow and loses it.
///
/// The rates are stated per second and applied on the fixed step, so they do not depend on the
/// frame rate. Wetness approaches a target rather than climbing linearly (`dw = (1 − w) ·
/// wet − w · dry`), which is why rain cannot push it past one and why ground under heavy rain
/// settles just short of soaked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceSettings {
    /// How fast fully exposed ground wets under full rain, per second. At 0.5 open ground is
    /// past 0.95 in half a minute, which is what a downpour looks like.
    pub wetting_rate: f32,
    /// How fast ground dries at 0 °C in still air, per second.
    pub drying_rate: f32,
    /// What each degree above zero adds to the drying rate, as a share of it.
    pub drying_per_degree: f32,
    /// What each metre a second of wind adds, as a share of the drying rate.
    pub drying_per_wind: f32,
    /// The share of the drying rate that ground with no sky over it keeps. Shade holds damp:
    /// a floor under a roof that somehow got wet stays wet far longer than the yard.
    pub shade_drying: f32,
    /// Metres of snow a second on fully exposed flat ground under full snowfall.
    pub snowfall_rate: f32,
    /// Seconds in which a [`MAX_SNOW_DEPTH`] cover melts away at
    /// [`SurfaceSettings::melt_reference_temperature`]. Half the temperature, twice the time.
    pub melt_seconds: f32,
    /// The temperature `melt_seconds` is quoted at, in °C.
    pub melt_reference_temperature: f32,
    /// Ground steeper than this holds no snow at all.
    pub settle_slope_degrees: f32,
    /// Over the degrees below that, snow fades out rather than stopping at a line.
    pub settle_fade_degrees: f32,
    /// Seconds of full snowfall that fill a track of depth 1 back in.
    pub track_refill_seconds: f32,
    /// How fast a puddle fills under full rain on open ground, per second (Phase 53f).
    pub puddle_fill_rate: f32,
    /// How fast a puddle evaporates at 0 °C in still air under a noon sun, per second; warmth,
    /// wind and shade change it as they change drying.
    pub puddle_evaporation: f32,
}

impl Default for SurfaceSettings {
    fn default() -> Self {
        Self {
            wetting_rate: 0.5,
            drying_rate: 0.004,
            drying_per_degree: 0.05,
            drying_per_wind: 0.08,
            shade_drying: 0.25,
            snowfall_rate: 0.01,
            melt_seconds: 120.0,
            melt_reference_temperature: 5.0,
            settle_slope_degrees: 50.0,
            settle_fade_degrees: 10.0,
            track_refill_seconds: 30.0,
            puddle_fill_rate: 0.02,
            puddle_evaporation: 0.002,
        }
    }
}

/// The weather as the grid reads it: what is falling, how warm and windy it is, and the global
/// values a cell outside the window (or newly inside it) takes.
///
/// A plain value rather than a borrow of [`Weather`], so the grid can be stepped in a test
/// with no world, no scene and no clock -- which is how the rules below are checked.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Precipitation {
    /// Rain intensity, 0 to 1.
    pub rain: f32,
    /// Snowfall intensity, 0 to 1.
    pub snow: f32,
    /// Degrees Celsius.
    pub temperature: f32,
    /// Wind speed in metres a second.
    pub wind: f32,
    /// The weather's own wetness, which new cells start at.
    pub global_wetness: f32,
    /// The weather's own snow cover, 0 to 1, which new cells start at (times
    /// [`MAX_SNOW_DEPTH`]).
    pub global_snow: f32,
    /// Whether puddles fill and evaporate on their own (Phase 53f) rather than following the
    /// wetness: on where the weather has a climate.
    pub dynamic: bool,
    /// How high the sun is, 0 (set) to 1 (overhead): what evaporates a puddle.
    pub sun: f32,
    /// Which way the wind blows over the ground, unit length in X and Z (zero in still air):
    /// what decides the lee a drift gathers in (Phase 53f).
    pub wind_direction: [f32; 2],
}

impl Precipitation {
    /// Reads the weather. Rain and snow are the one precipitation intensity put in whichever
    /// slot the kind says, so a change of kind crossfades rather than falling twice.
    pub fn from_weather(weather: &Weather) -> Self {
        let intensity = weather.precipitation_intensity().clamp(0.0, 1.0);
        let (wet, settle) = weather.falling_kind().wet_and_settle();
        let (rain, snow) = (intensity * wet, intensity * settle);
        Self {
            rain,
            snow,
            temperature: weather.temperature(),
            wind: weather.wind_speed(),
            global_wetness: weather.wetness().clamp(0.0, 1.0),
            global_snow: weather.snow_cover().clamp(0.0, 1.0),
            dynamic: weather.has_climate(),
            sun: weather.sun_direction().y.max(0.0),
            wind_direction: {
                let wind = weather.wind_vector();
                let flat = ackee_core::math::Vec2::new(wind.x, wind.z).normalize_or_zero();
                [flat.x, flat.y]
            },
        }
    }
}

/// What the world says about the ground under one cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ground {
    /// The up-facing part of the ground's unit normal: 1 on the flat, 0 on a wall. A cell with
    /// no terrain under it is flat, which is what a scene of meshes on a ground plane wants.
    pub up: f32,
    /// Sky visibility, 0 to 1, from the cooked map. 1 where no map covers the cell, so a game
    /// that has not baked one is simply out in the open everywhere.
    pub sky: f32,
    /// The baked puddle mask, 0 to 1; 0 where no map covers the cell.
    pub puddle: f32,
    /// What water there is (Phase 52d): 1 under a water body's surface, where the ground stays
    /// soaked and snow does not settle; between 0 and 1 on a shore the waves reach, wetted the
    /// more the lower it lies; 0 away from water.
    pub water: f32,
    /// The ground's world height, where a regional weather is sampled for the cell (Phase 53);
    /// `None` with no terrain under it, which samples at the camera's height.
    pub height: Option<f32>,
}

impl Default for Ground {
    fn default() -> Self {
        Self {
            up: 1.0,
            sky: 1.0,
            puddle: 0.0,
            water: 0.0,
            height: None,
        }
    }
}

/// The weather one cell has where the weather map varies (Phase 53): what falls on it and how
/// warm and windy it is there, as [`Precipitation`] has them for the camera.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CellWeather {
    /// Rain intensity, 0 to 1.
    pub rain: f32,
    /// Snowfall intensity, 0 to 1.
    pub snow: f32,
    /// Degrees Celsius.
    pub temperature: f32,
    /// Wind speed in metres a second.
    pub wind: f32,
}

impl CellWeather {
    /// What the field's sample at a cell makes of it, read the way [`Precipitation`] reads
    /// the weather at the camera: the intensity (with the pulse a bolt adds, which is the
    /// whole sky's) in whichever slot the kind at that temperature says.
    pub fn from_sample(sample: &crate::weather_map::WeatherSample, pulse: f32) -> Self {
        let intensity = (sample.precipitation + pulse).clamp(0.0, 1.0);
        let (wet, settle) = sample
            .kind
            .at_temperature(sample.temperature)
            .wet_and_settle();
        Self {
            rain: intensity * wet,
            snow: intensity * settle,
            temperature: sample.temperature,
            wind: sample.wind_speed,
        }
    }
}

/// What one cell's weather does to it per second, worked out once a tick for the whole grid
/// or once a cell where the weather map varies.
#[derive(Debug, Clone, Copy)]
struct Rates {
    drying: f32,
    wetting: f32,
    snowfall: f32,
    melt: f32,
    refill: f32,
    puddle_fill: f32,
    evaporation: f32,
}

impl Rates {
    fn of(s: &SurfaceSettings, w: &CellWeather) -> Self {
        Self::new(s, w.rain, w.snow, w.temperature, w.wind)
    }

    fn new(s: &SurfaceSettings, rain: f32, snow: f32, temperature: f32, wind: f32) -> Self {
        let warmth = temperature.max(0.0);
        let drying = s.drying_rate
            * (1.0 + warmth * s.drying_per_degree + wind.max(0.0) * s.drying_per_wind);
        let wetting = s.wetting_rate * rain.clamp(0.0, 1.0);
        let falling = snow.clamp(0.0, 1.0);
        let snowfall = s.snowfall_rate * falling;
        let melt = if temperature > 0.0 {
            MAX_SNOW_DEPTH / s.melt_seconds.max(1e-3)
                * (temperature / s.melt_reference_temperature.max(1e-3))
        } else {
            0.0
        };
        let refill = if falling > 0.0 {
            falling / s.track_refill_seconds.max(1e-3)
        } else {
            0.0
        };
        let puddle_fill = s.puddle_fill_rate * rain.clamp(0.0, 1.0);
        let evaporation = s.puddle_evaporation
            * (1.0 + warmth * s.drying_per_degree + wind.max(0.0) * s.drying_per_wind);
        Self {
            drying,
            wetting,
            snowfall,
            melt,
            refill,
            puddle_fill,
            evaporation,
        }
    }
}

/// The packed window the renderer uploads: one `Rgba8` image over a square of ground.
///
/// R is wetness, G is snow depth over [`MAX_SNOW_DEPTH`], B is the track depression and A is
/// the baked puddle mask (255 where nothing is baked, which reads as "no puddle here" once the
/// shader multiplies it by the hollow's depth). Nothing in it is read back: it is a picture of
/// state that lives on the CPU.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceImage {
    /// World X and Z of the (−X, −Z) corner of texel (0, 0).
    pub origin: [f32; 2],
    /// Metres a texel.
    pub cell_size: f32,
    /// Texels along each side.
    pub resolution: u32,
    /// `resolution²` RGBA texels, row by row from −Z.
    pub rgba: Vec<u8>,
    /// Phase 53f's layer, where a scene has `surfaces`: R the open-sky snow over
    /// [`MAX_SNOW_DEPTH`], G the mud's rut, B and A the height of the topmost static surface
    /// over the cell as sixteen bits ([`encode_top`]; 0 where nothing is known). Empty without.
    pub detail: Vec<u8>,
    /// The deep snow's layer (Phase 53f): R the snow's surface above the ground over
    /// [`crate::surface_details::DEEP_PACK_MAX`], at
    /// [`crate::surface_details::DEEP_CELL_SIZE`] a texel over the square of that many texels
    /// centred where the image is. Empty without deep snow.
    pub deep: Vec<u8>,
}

/// The height of the topmost surface as the detail layer's two bytes: 1/32 m steps from
/// −1024 m, so 0 is "nothing known" and anything from −1024 m to +1024 m packs to within 3 cm.
pub fn encode_top(top: f32) -> [u8; 2] {
    if !top.is_finite() {
        return [0, 0];
    }
    let steps = ((top + 1024.0) * 32.0).round().clamp(1.0, 65535.0) as u16;
    steps.to_be_bytes()
}

/// Rows of the surface image one thread packs at a time: sixteen bands of the 256-texel image.
const PACK_BAND_ROWS: usize = 16;

/// Where [`SurfaceGrid::version`]s come from: one counter for every grid in the process, so no
/// two states of any two grids share a version.
static NEXT_VERSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// What the ground under the grid was read from: while it is the same, so is every reading of it.
#[derive(Debug, Clone, Default)]
pub struct GroundState {
    /// Each terrain, where it stands, and its [`TerrainStreamer::revision`].
    ///
    /// [`TerrainStreamer::revision`]: ackee_terrain::TerrainStreamer::revision
    terrains: Vec<(Entity, Vec3, u64)>,
    /// The scene's water, which is shared as long as it does not change.
    water: Option<std::sync::Arc<ackee_water::WaterField>>,
}

impl PartialEq for GroundState {
    fn eq(&self, other: &Self) -> bool {
        self.terrains == other.terrains
            && match (&self.water, &other.water) {
                (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
                (a, b) => a.is_none() && b.is_none(),
            }
    }
}

/// Rows of cells one thread steps at a time.
const STEP_ROWS: usize = 32;

/// What a step of the grid is worked out with, the same for every cell.
struct Rules {
    settings: SurfaceSettings,
    /// The cosines of the slopes that hold no snow and all of it.
    steep: f32,
    gentle: f32,
    step: f32,
    /// How strongly the sun dries puddles that fill on their own; `None` where they do not.
    sun: Option<f32>,
}

/// One row of the grid's cells, for a thread to step by itself.
struct Row<'a> {
    wetness: &'a mut [f32],
    snow: &'a mut [f32],
    track: &'a mut [f32],
    fill: &'a mut [f32],
    sky: &'a [f32],
    puddle: &'a [f32],
    up: &'a [f32],
    water: &'a [f32],
    /// Each cell's own rates where the weather map varies; empty for the whole grid's.
    rates: &'a [Rates],
    still: &'a mut Still,
}

impl Row<'_> {
    fn step(&mut self, rules: &Rules, global: Rates) {
        let count = self.wetness.len();
        // One length for every plane, so the loops below need not ask again cell by cell.
        let (wetness, snow) = (&mut self.wetness[..count], &mut self.snow[..count]);
        let (track, fill) = (&mut self.track[..count], &mut self.fill[..count]);
        let (sky, puddle) = (&self.sky[..count], &self.puddle[..count]);
        let (up, water) = (&self.up[..count], &self.water[..count]);
        let s = &rules.settings;
        let step = rules.step;
        let settles = (rules.gentle - rules.steep).max(1e-4);
        let mut still = Still {
            dry: true,
            bare: true,
        };
        for index in 0..count {
            // Where the weather map varies the cell's own weather, else the camera's.
            let r = self.rates.get(index).copied().unwrap_or(global);
            let sky = sky[index];
            if let Some(sun) = rules.sun
                && puddle[index] > 0.0
            {
                // Rain fills a hollow where it reaches; the sun, warmth and wind take it away,
                // slower in the shade.
                let sun = s.shade_drying + (1.0 - s.shade_drying) * sky * sun;
                let next = fill[index] + (r.puddle_fill * sky - r.evaporation * sun) * step;
                fill[index] = next.clamp(0.0, 1.0);
            }
            let wet = wetness[index];
            // Rain only reaches ground that can see the sky; drying is slower in the shade.
            let dry = r.drying * (s.shade_drying + (1.0 - s.shade_drying) * sky);
            let mut now =
                (wet + ((1.0 - wet) * r.wetting * sky - wet * dry) * step).clamp(0.0, 1.0);

            // Snow settles on ground flat enough to hold it and melts above freezing.
            let settle = ((up[index] - rules.steep) / settles).clamp(0.0, 1.0);
            let mut depth = (snow[index] + (r.snowfall * sky * settle - r.melt) * step).max(0.0);

            // Snowfall fills tracks back in; nothing else does.
            let mut pressed = (track[index] - r.refill * step).max(0.0);

            // Under water the ground is soaked and holds no snow; the swash wets a shore.
            let under = water[index];
            if under >= 1.0 {
                (now, depth, pressed) = (1.0, 0.0, 0.0);
            } else if under > 0.0 {
                now = now.max(under);
            }
            wetness[index] = now;
            snow[index] = depth;
            track[index] = pressed;
            still.dry &= now == 0.0 || under >= 1.0 || now == under;
            still.dry &= fill[index] == 0.0 || puddle[index] <= 0.0;
            still.bare &= depth == 0.0;
        }
        *self.still = still;
    }
}

/// What a row of cells is at rest in, as its last step found it: a step in which nothing falls
/// cannot change it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Still {
    /// No cell has anything left to dry: bone dry, soaked by the water it lies under, or wetted by
    /// the swash and no more; and no puddle of its own.
    dry: bool,
    /// No cell holds snow.
    bare: bool,
}

/// The authoritative surface state around the camera. A world resource, inserted with the
/// weather and removed with it.
#[derive(Debug, Clone)]
pub struct SurfaceGrid {
    cells: u32,
    cell_size: f32,
    /// The integer cell coordinate of cell (0, 0): world X of its −X edge is `base[0] *
    /// cell_size`.
    base: [i32; 2],
    wetness: Vec<f32>,
    snow: Vec<f32>,
    track: Vec<f32>,
    sky: Vec<f32>,
    puddle: Vec<f32>,
    up: Vec<f32>,
    water: Vec<f32>,
    /// How full each cell's puddle is, 0 to 1, where puddles fill on their own (Phase 53f).
    fill: Vec<f32>,
    /// The ground's world height under each cell, NaN where there is no terrain (Phase 53).
    height: Vec<f32>,
    /// Each cell's own weather where the weather map varies (Phase 53); empty where it does
    /// not, and the whole grid has the camera's.
    regional: Vec<CellWeather>,
    /// What each cell's own weather does to it per second, beside `regional` and as long: worked
    /// out when a cell's weather is sampled (its band, or the window taking it in) rather than for
    /// all 65,536 cells every tick, and again for every cell when the settings change.
    rates: Vec<Rates>,
    /// Whether puddles have filled on their own here: the fill is in the hash only then, so a
    /// grid that never had a climate hashes as it always did.
    dynamic: bool,
    /// The band of rows the next tick re-reads from the terrain.
    band: u32,
    /// Whether the ground has been read at all yet. The first step reads the whole window
    /// rather than a band of it: a grid whose first eight ticks thought the barn floor was
    /// open sky would have wet it before it found out.
    warmed: bool,
    /// What [`SurfaceGrid::version`] answers: drawn afresh from [`NEXT_VERSION`] whenever a
    /// plane may have changed.
    version: u64,
    settings: SurfaceSettings,
    /// Mud, snow on meshes, drifts and deep snow (Phase 53f), where the scene asks for them.
    details: Option<crate::surface_details::Details>,
    /// The baked maps, by the file they came from. `None` records a file that is not there, so
    /// a missing map is looked for once rather than every tick.
    maps: Vec<(PathBuf, Option<SkyExposure>)>,
    /// What the ground was last read from, where the caller says; and the bands read since that
    /// changed, all of them once the whole window is up to date with it.
    ground: Option<GroundState>,
    read: u32,
    /// Each row's rest, forgotten by whatever writes to the row.
    still: Vec<Still>,
}

impl Default for SurfaceGrid {
    fn default() -> Self {
        Self::new(&Precipitation::default(), SurfaceSettings::default())
    }
}

impl SurfaceGrid {
    /// Moves the grid with the world by `-delta` (a floating origin's rebase, Phase 55c): its
    /// cells stay where they were on the ground. A rebase steps by whole multiples of 4 m
    /// (`world_origin` rounds it so), which are whole cells.
    pub fn shift_origin(&mut self, delta: Vec3) {
        self.touch();
        let cells = [delta.x / self.cell_size, delta.z / self.cell_size];
        debug_assert!(cells.iter().all(|c| c.fract() == 0.0), "{delta}");
        self.base[0] -= cells[0].round() as i32;
        self.base[1] -= cells[1].round() as i32;
    }
}

impl SurfaceGrid {
    /// A window centred on the origin, every cell at the weather's global state.
    pub fn new(weather: &Precipitation, settings: SurfaceSettings) -> Self {
        let cells = WINDOW_CELLS;
        let count = (cells * cells) as usize;
        let half = cells as i32 / 2;
        Self {
            cells,
            cell_size: CELL_SIZE,
            base: [-half, -half],
            wetness: vec![weather.global_wetness.clamp(0.0, 1.0); count],
            snow: vec![weather.global_snow.clamp(0.0, 1.0) * MAX_SNOW_DEPTH; count],
            track: vec![0.0; count],
            sky: vec![1.0; count],
            puddle: vec![0.0; count],
            up: vec![1.0; count],
            water: vec![0.0; count],
            fill: vec![0.0; count],
            height: vec![f32::NAN; count],
            regional: Vec::new(),
            rates: Vec::new(),
            dynamic: false,
            band: 0,
            warmed: false,
            version: NEXT_VERSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            settings,
            details: None,
            maps: Vec::new(),
            ground: None,
            read: 0,
            still: vec![Still::default(); cells as usize],
        }
    }

    /// Says what the ground is about to be read from. The window is read again, a band a tick,
    /// when that is not what it was; a grid that is never told reads a band every tick, as it
    /// cannot know.
    pub fn ground_from(&mut self, state: GroundState) {
        if self.ground.as_ref() != Some(&state) {
            self.ground = Some(state);
            self.read = 0;
        }
    }

    /// Whether every cell has been read from the ground as it is.
    fn ground_is_read(&self) -> bool {
        self.ground.is_some() && self.read >= REFRESH_BANDS
    }

    /// Turns on what a scene's `surfaces` section asks for (Phase 53f), or off with `None`.
    /// The planes it adds start at the global state, as the grid's own do.
    pub fn set_features(
        &mut self,
        features: Option<ackee_scene::weather_map::SurfaceFeaturesDesc>,
    ) {
        self.touch();
        self.details = features.map(|features| {
            let seed = self.snow.first().copied().unwrap_or(0.0);
            crate::surface_details::Details::new(features, self.cells, seed)
        });
    }

    /// What the grid does beyond wetting and snowing, if anything.
    pub fn features(&self) -> Option<ackee_scene::weather_map::SurfaceFeaturesDesc> {
        self.details.as_ref().map(|d| d.features)
    }

    /// The extra planes, for tests and tools.
    pub fn details(&self) -> Option<&crate::surface_details::Details> {
        self.details.as_ref()
    }

    pub fn settings(&self) -> &SurfaceSettings {
        &self.settings
    }

    /// What the state is a picture of, for the renderer to tell a new one from the one it holds
    /// ([`ackee_render::SurfaceStateFrame::version`]): a different number whenever a tick, a
    /// track or a rebase may have changed the planes, and the same one while nothing has.
    ///
    /// It used to be [`SurfaceGrid::hash`], which answers the same question by walking every
    /// cell -- 0.7 ms of FNV over up to a megabyte every fourth frame. The hash stays what the
    /// report carries; this is only ever compared with itself, and never leaves the process.
    pub fn version(&self) -> u64 {
        self.version
    }

    fn touch(&mut self) {
        self.version = NEXT_VERSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn set_settings(&mut self, settings: SurfaceSettings) {
        if settings != self.settings {
            self.rates = self
                .regional
                .iter()
                .map(|w| Rates::of(&settings, w))
                .collect();
        }
        self.settings = settings;
    }

    /// Cells along each side of the window.
    pub fn cells(&self) -> u32 {
        self.cells
    }

    /// Metres a cell.
    pub fn cell_size(&self) -> f32 {
        self.cell_size
    }

    /// World X and Z of the window's (−X, −Z) corner.
    pub fn origin(&self) -> [f32; 2] {
        [
            self.base[0] as f32 * self.cell_size,
            self.base[1] as f32 * self.cell_size,
        ]
    }

    /// The window's size in metres.
    pub fn extent(&self) -> f32 {
        self.cells as f32 * self.cell_size
    }

    /// One fixed step: shift the window onto the camera, re-read a band of ground, then move
    /// every cell's wetness, snow and tracks.
    ///
    /// `ground` answers what the world is under a world-space point; it is called only for
    /// cells being re-read, which is a band of the window plus whatever the shift brought in.
    pub fn advance(
        &mut self,
        weather: &Precipitation,
        step: f32,
        camera: Vec3,
        ground: &impl Fn(f32, f32) -> Ground,
    ) {
        self.advance_inner(weather, step, camera, ground, None);
    }

    /// [`SurfaceGrid::advance`] where the weather differs from place to place (Phase 53):
    /// `field` answers a cell's weather at a world point, the ground's height under the cell
    /// (or the camera's where there is no terrain). Each cell is sampled when it enters the
    /// window and again with its band of rows; `weather` is still what new cells start at.
    pub fn advance_regional(
        &mut self,
        weather: &Precipitation,
        step: f32,
        camera: Vec3,
        ground: &impl Fn(f32, f32) -> Ground,
        field: &impl Fn(Vec3) -> CellWeather,
    ) {
        self.advance_inner(weather, step, camera, ground, Some(field));
    }

    fn advance_inner(
        &mut self,
        weather: &Precipitation,
        step: f32,
        camera: Vec3,
        ground: &impl Fn(f32, f32) -> Ground,
        field: Option<&dyn Fn(Vec3) -> CellWeather>,
    ) {
        let count = (self.cells * self.cells) as usize;
        let mut whole = !self.warmed;
        match field {
            Some(_) if self.regional.len() != count => {
                // The field began to vary: every cell is sampled at once, not band by band.
                self.regional = vec![CellWeather::default(); count];
                self.rates = vec![Rates::of(&self.settings, &CellWeather::default()); count];
                whole = true;
            }
            None if !self.regional.is_empty() => {
                self.regional = Vec::new();
                self.rates = Vec::new();
            }
            _ => {}
        }
        self.shift_to(camera, weather, ground, field);
        if whole {
            self.refresh_rows(0, self.cells, Some(ground), field, camera.y);
            self.warmed = true;
            self.read = REFRESH_BANDS;
        } else {
            self.refresh_band(ground, field, camera.y);
        }
        self.integrate(weather, step.max(0.0));
    }

    /// The ground's world height under the cell at a point, as the grid last read it; `None`
    /// where there is no terrain or outside the window.
    pub fn ground_height_at(&self, x: f32, z: f32) -> Option<f32> {
        let [origin_x, origin_z] = self.origin();
        let cx = ((x - origin_x) / self.cell_size).floor() as i32;
        let cz = ((z - origin_z) / self.cell_size).floor() as i32;
        let cells = self.cells as i32;
        if !(0..cells).contains(&cx) || !(0..cells).contains(&cz) {
            return None;
        }
        let height = self.height[(cz * cells + cx) as usize];
        (!height.is_nan()).then_some(height)
    }

    /// The weather a cell has where the weather map varies (Phase 53): `None` where it does
    /// not, and every cell has the camera's.
    pub fn cell_weather_at(&self, x: f32, z: f32) -> Option<CellWeather> {
        if self.regional.is_empty() {
            return None;
        }
        let [origin_x, origin_z] = self.origin();
        let cx = ((x - origin_x) / self.cell_size).floor() as i32;
        let cz = ((z - origin_z) / self.cell_size).floor() as i32;
        let last = self.cells as i32 - 1;
        let index = (cz.clamp(0, last) * self.cells as i32 + cx.clamp(0, last)) as usize;
        Some(self.regional[index])
    }

    /// The point a cell's weather is sampled at: its centre, at the ground's height or the
    /// camera's where there is no ground.
    fn weather_point(&self, index: usize, x: f32, z: f32, camera_y: f32) -> Vec3 {
        let height = self.height[index];
        Vec3::new(x, if height.is_nan() { camera_y } else { height }, z)
    }

    /// Moves the window so the camera is in the middle of it, keeping the overlap.
    fn shift_to(
        &mut self,
        camera: Vec3,
        weather: &Precipitation,
        ground: &impl Fn(f32, f32) -> Ground,
        field: Option<&dyn Fn(Vec3) -> CellWeather>,
    ) {
        let half = self.cells as i32 / 2;
        let wanted = [
            (camera.x / self.cell_size).floor() as i32 - half,
            (camera.z / self.cell_size).floor() as i32 - half,
        ];
        let shift = [wanted[0] - self.base[0], wanted[1] - self.base[1]];
        if shift == [0, 0] {
            return;
        }
        self.touch();
        self.still.fill(Still::default());
        let cells = self.cells as i32;
        // Every plane moves in place, so a step of the camera costs a copy of the window and no
        // allocation (it was ten fresh planes, 3.4 MB, a shift).
        let wetness_seed = weather.global_wetness.clamp(0.0, 1.0);
        let snow_seed = weather.global_snow.clamp(0.0, 1.0) * MAX_SNOW_DEPTH;
        shift_plane(&mut self.wetness, cells, shift, wetness_seed);
        shift_plane(&mut self.snow, cells, shift, snow_seed);
        shift_plane(&mut self.track, cells, shift, 0.0);
        shift_plane(&mut self.sky, cells, shift, 1.0);
        shift_plane(&mut self.puddle, cells, shift, 0.0);
        shift_plane(&mut self.up, cells, shift, 1.0);
        shift_plane(&mut self.water, cells, shift, 0.0);
        shift_plane(&mut self.fill, cells, shift, 0.0);
        shift_plane(&mut self.height, cells, shift, f32::NAN);
        if let Some(details) = self.details.as_mut() {
            details.shift(cells, shift, snow_seed);
        }
        let regional = !self.regional.is_empty();
        if regional {
            let calm = CellWeather::default();
            let still = Rates::of(&self.settings, &calm);
            shift_plane(&mut self.regional, cells, shift, calm);
            shift_plane(&mut self.rates, cells, shift, still);
        }
        self.base = wanted;
        // Newly entered: the global state (above), and its ground read at once rather than
        // waiting for its band to come round.
        for z in 0..cells {
            let row_entered = !(0..cells).contains(&(z + shift[1]));
            for x in 0..cells {
                if !row_entered && (0..cells).contains(&(x + shift[0])) {
                    continue;
                }
                let index = (z * cells + x) as usize;
                let (px, pz) = (
                    (wanted[0] + x) as f32 * self.cell_size + self.cell_size / 2.0,
                    (wanted[1] + z) as f32 * self.cell_size + self.cell_size / 2.0,
                );
                let read = ground(px, pz);
                self.sky[index] = read.sky;
                self.puddle[index] = read.puddle;
                self.up[index] = read.up;
                self.water[index] = read.water;
                self.height[index] = read.height.unwrap_or(f32::NAN);
                if let Some(field) = field
                    && regional
                {
                    let y = read.height.unwrap_or(camera.y);
                    self.regional[index] = field(Vec3::new(px, y, pz));
                    self.rates[index] = Rates::of(&self.settings, &self.regional[index]);
                }
            }
        }
    }

    /// Re-reads one band of rows from the world, so tiles that streamed in and maps that
    /// loaded reach the grid without a sweep of the whole window every tick.
    fn refresh_band(
        &mut self,
        ground: &impl Fn(f32, f32) -> Ground,
        field: Option<&dyn Fn(Vec3) -> CellWeather>,
        camera_y: f32,
    ) {
        let rows = self.cells.div_ceil(REFRESH_BANDS).max(1);
        let first = self.band * rows;
        // The bands go round whether or not there is anything to read, so a change is taken in by
        // the same rows on the same ticks however long nothing had changed before it.
        self.band = (self.band + 1) % REFRESH_BANDS;
        let ground = (!self.ground_is_read()).then_some(ground);
        if ground.is_some() || field.is_some() {
            self.refresh_rows(first, rows, ground, field, camera_y);
        }
        self.read = (self.read + 1).min(REFRESH_BANDS);
    }

    /// Re-reads rows of ground (or with `None` leaves it as it was read), and where the weather
    /// map varies samples their weather again at the height under each cell.
    fn refresh_rows(
        &mut self,
        first: u32,
        rows: u32,
        ground: Option<&impl Fn(f32, f32) -> Ground>,
        field: Option<&dyn Fn(Vec3) -> CellWeather>,
        camera_y: f32,
    ) {
        for z in first..(first + rows).min(self.cells) {
            let mut differs = false;
            for x in 0..self.cells {
                let index = (z * self.cells + x) as usize;
                let (px, pz) = self.cell_centre(x, z);
                if let Some(ground) = ground {
                    let read = ground(px, pz);
                    let height = read.height.unwrap_or(f32::NAN);
                    differs |= [
                        (self.sky[index], read.sky),
                        (self.puddle[index], read.puddle),
                        (self.up[index], read.up),
                        (self.water[index], read.water),
                        (self.height[index], height),
                    ]
                    .iter()
                    .any(|(was, is)| was.to_bits() != is.to_bits());
                    self.sky[index] = read.sky;
                    self.puddle[index] = read.puddle;
                    self.up[index] = read.up;
                    self.water[index] = read.water;
                    self.height[index] = height;
                }
                if let Some(field) = field
                    && !self.regional.is_empty()
                {
                    let point = self.weather_point(index, px, pz, camera_y);
                    self.regional[index] = field(point);
                    self.rates[index] = Rates::of(&self.settings, &self.regional[index]);
                }
            }
            if differs {
                self.still[z as usize] = Still::default();
                self.touch();
            }
        }
    }

    /// The rules, per cell. See the module docs and [`SurfaceSettings`].
    fn integrate(&mut self, weather: &Precipitation, step: f32) {
        let s = self.settings;
        let global = Rates::new(
            &s,
            weather.rain,
            weather.snow,
            weather.temperature,
            weather.wind,
        );
        let steep = s.settle_slope_degrees.to_radians().cos();
        let gentle = (s.settle_slope_degrees - s.settle_fade_degrees.max(0.0))
            .max(0.0)
            .to_radians()
            .cos();
        self.dynamic |= weather.dynamic;
        let regional = !self.regional.is_empty();
        let rules = Rules {
            settings: s,
            steep,
            gentle,
            step,
            sun: weather.dynamic.then(|| weather.sun.max(0.25)),
        };
        // Drifts move the snow about after this, so with them nothing is ever at rest.
        let quiet =
            !regional && self.details.is_none() && global.wetting == 0.0 && global.snowfall == 0.0;
        let cells = self.cells as usize;
        // A row apart: its planes, what the ground is like under it, and where its rest is kept.
        let grounds = self
            .sky
            .chunks(cells)
            .zip(self.puddle.chunks(cells))
            .zip(self.up.chunks(cells).zip(self.water.chunks(cells)));
        let mut rows: Vec<Row<'_>> = self
            .wetness
            .chunks_mut(cells)
            .zip(self.snow.chunks_mut(cells))
            .zip(
                self.track
                    .chunks_mut(cells)
                    .zip(self.fill.chunks_mut(cells)),
            )
            .zip(grounds)
            .zip(&mut self.still)
            .enumerate()
            .filter(|(_, (_, still))| !(quiet && still.dry && (still.bare || global.melt == 0.0)))
            .map(
                |(z, ((((wetness, snow), (track, fill)), ((sky, puddle), (up, water))), still))| {
                    Row {
                        wetness,
                        snow,
                        track,
                        fill,
                        sky,
                        puddle,
                        up,
                        water,
                        rates: match regional {
                            true => &self.rates[z * cells..(z + 1) * cells],
                            false => &[],
                        },
                        still,
                    }
                },
            )
            .collect();
        let stepped = !rows.is_empty();
        ackee_core::tasks::par_chunks_mut(&mut rows, STEP_ROWS, |_, rows| {
            for row in rows {
                row.step(&rules, global);
            }
        });
        drop(rows);
        if stepped {
            self.touch();
        }
        // Phase 53f's planes, a pass of their own so the loop above is the one it was.
        if self.details.is_some() {
            self.integrate_details(weather, step, global, regional, steep, gentle);
        }
    }

    /// The details' half of [`SurfaceGrid::integrate`]: out of line, so the grid's own loop is
    /// compiled as it was before there were any.
    #[inline(never)]
    fn integrate_details(
        &mut self,
        weather: &Precipitation,
        step: f32,
        global: Rates,
        regional: bool,
        steep: f32,
        gentle: f32,
    ) {
        let s = self.settings;
        let Some(details) = self.details.as_mut() else {
            return;
        };
        let rates = &self.rates;
        let wetting = s.wetting_rate.max(1e-6);
        let of = |index: usize| {
            let r = if regional { rates[index] } else { global };
            (r.wetting / wetting, r.snowfall, r.melt)
        };
        let settle: Vec<f32> = if details.lee.is_empty() {
            Vec::new()
        } else {
            self.up
                .iter()
                .map(|up| ((up - steep) / (gentle - steep).max(1e-4)).clamp(0.0, 1.0))
                .collect()
        };
        details.integrate(
            step,
            weather.wind,
            &of,
            &settle,
            &self.sky,
            &self.water,
            &mut self.snow,
        );
    }

    /// Phase 53f's half of a fixed step, after [`SurfaceGrid::advance`]: casts the tops of the
    /// world that are due, works out a band of the drifts' lee, and moves the deep snow onto
    /// the camera and fills its trenches with what is falling. `top(x, z, from_y)` is the
    /// height of the topmost static surface over a point, cast down from above `from_y`.
    pub fn advance_details(
        &mut self,
        weather: &Precipitation,
        step: f32,
        camera: Vec3,
        top: &dyn Fn(f32, f32, f32) -> Option<f32>,
    ) {
        let Some(mut details) = self.details.take() else {
            return;
        };
        self.touch();
        let cells = self.cells;
        let cell = self.cell_size;
        let origin = self.origin();
        let centre = move |index: u32| {
            (
                origin[0] + ((index % cells) as f32 + 0.5) * cell,
                origin[1] + ((index / cells) as f32 + 0.5) * cell,
            )
        };
        details.cast_tops(cells, &centre, &self.height, camera.y, top);
        let rows = cells.div_ceil(REFRESH_BANDS).max(1);
        // The band the grid's own refresh read last.
        let band = (self.band + REFRESH_BANDS - 1) % REFRESH_BANDS;
        details.lee_rows(
            cells,
            band * rows,
            rows,
            cell,
            &self.height,
            weather.wind_direction,
        );
        if let Some(deep) = details.deep.as_mut() {
            deep.follow(camera);
            let snowfall = self.settings.snowfall_rate * weather.snow.clamp(0.0, 1.0);
            deep.refill(snowfall, step.max(0.0));
        }
        self.details = Some(details);
    }

    /// Ploughs the deep snow from `from` to `to`, `radius` metres either side (Phase 53f):
    /// nothing without deep snow, or where the snow is shallower than a plough cuts.
    pub fn plough(&mut self, from: Vec3, to: Vec3, radius: f32) {
        let Some(mut details) = self.details.take() else {
            return;
        };
        if let Some(deep) = details.deep.as_mut() {
            self.touch();
            let coarse = |x: f32, z: f32| (self.snow_depth_at(x, z), None);
            deep.plough(from, to, radius, &coarse);
        }
        self.details = Some(details);
    }

    /// The deep snow's surface above the ground at a point, metres (Phase 53f): the plain
    /// cover where there is no deep snow.
    pub fn deep_snow_at(&self, x: f32, z: f32) -> f32 {
        let coarse = |x: f32, z: f32| (self.snow_depth_at(x, z), None);
        match self.details.as_ref().and_then(|d| d.deep.as_ref()) {
            Some(deep) => deep.surface_at(x, z, &coarse),
            None => self.snow_depth_at(x, z),
        }
    }

    /// How hard the snow at a point holds back something wading through it, 0 to 1 (Phase
    /// 53f): 0 without deep snow. What gameplay scales a character's or a vehicle's speed by.
    pub fn deep_snow_resistance_at(&self, x: f32, z: f32) -> f32 {
        let coarse = |x: f32, z: f32| (self.snow_depth_at(x, z), None);
        self.details
            .as_ref()
            .and_then(|d| d.deep.as_ref())
            .map_or(0.0, |deep| deep.resistance_at(x, z, &coarse))
    }

    /// The mud's rut at a point, 0 to 1 (Phase 53f).
    pub fn mud_at(&self, x: f32, z: f32) -> f32 {
        match self.details.as_ref().filter(|d| !d.mud.is_empty()) {
            Some(d) => self.sample(&d.mud, x, z),
            None => 0.0,
        }
    }

    /// The snow on open-sky faces at a point, metres (Phase 53f): the ground's where meshes do
    /// not take snow of their own.
    pub fn open_snow_at(&self, x: f32, z: f32) -> f32 {
        match self.details.as_ref().filter(|d| !d.open.is_empty()) {
            Some(d) => self.sample(&d.open, x, z),
            None => self.snow_depth_at(x, z),
        }
    }

    /// The topmost static surface over the cell at a point (Phase 53f): `None` where it has not
    /// been cast or nothing is there.
    pub fn top_at(&self, x: f32, z: f32) -> Option<f32> {
        let d = self.details.as_ref().filter(|d| !d.top.is_empty())?;
        let index = self.bilinear(x, z).corners[0];
        let top = d.top[index];
        top.is_finite().then_some(top)
    }

    /// How far into an obstacle's lee the cell at a point is, 0 to 1 (Phase 53f).
    pub fn lee_at(&self, x: f32, z: f32) -> f32 {
        match self.details.as_ref().filter(|d| !d.lee.is_empty()) {
            Some(d) => self.sample(&d.lee, x, z),
            None => 0.0,
        }
    }

    /// The deep snow's trenches for a save, where there is deep snow (Phase 53f).
    pub fn deep_snow_save(&self) -> Option<ackee_scene::weather_map::DeepSnowSaveDesc> {
        Some(self.details.as_ref()?.deep.as_ref()?.to_save())
    }

    /// Puts back the trenches a save kept.
    pub fn restore_deep_snow(&mut self, save: &ackee_scene::weather_map::DeepSnowSaveDesc) {
        if let Some(deep) = self.details.as_mut().and_then(|d| d.deep.as_mut()) {
            deep.restore(save);
            self.touch();
        }
    }

    /// Presses a track into the grid: every cell within `radius` metres of `position` takes at
    /// least `depth` (0 to 1) at the centre, fading to nothing at the edge.
    ///
    /// **A track is a depression in snow**, so a cell's share is scaled by the snow lying in
    /// it, `snow / MAX_SNOW_DEPTH` clamped to one: a boot on bare ground leaves nothing, a boot
    /// in a centimetre of snow leaves a faint mark, and a boot in a full cover leaves the whole
    /// `depth`. That is what makes the stamping in [`update_surface_tracks`] free on a summer
    /// map -- it walks a handful of cells and writes none of them -- rather than something that
    /// has to be switched off.
    ///
    /// Called each tick for grounded character controllers and resting dynamic bodies; a game
    /// may call it for anything else that should leave a mark.
    pub fn stamp_track(&mut self, position: Vec3, radius: f32, depth: f32) {
        let depth = depth.clamp(0.0, 1.0);
        // Never narrower than a cell. A boot is twenty centimetres across and a cell is two
        // metres, so a footprint taken at its own width would fall between cell centres and
        // press nothing at all; a grid this coarse records that something walked here, not the
        // shape of the sole.
        let radius = radius.max(self.cell_size);
        if depth <= 0.0 {
            return;
        }
        let [origin_x, origin_z] = self.origin();
        let cell = |p: f32, origin: f32| ((p - origin) / self.cell_size).floor() as i32;
        let reach = (radius / self.cell_size).ceil() as i32;
        let (cx, cz) = (cell(position.x, origin_x), cell(position.z, origin_z));
        // Wet ground takes a rut where it has no snow to take a track (Phase 53f).
        if let Some(details) = self.details.as_mut().filter(|d| !d.mud.is_empty()) {
            let [origin_x, origin_z] = [
                self.base[0] as f32 * self.cell_size,
                self.base[1] as f32 * self.cell_size,
            ];
            for z in (cz - reach)..=(cz + reach) {
                for x in (cx - reach)..=(cx + reach) {
                    if x < 0 || z < 0 || x >= self.cells as i32 || z >= self.cells as i32 {
                        continue;
                    }
                    let index = (z * self.cells as i32 + x) as usize;
                    let px = origin_x + (x as f32 + 0.5) * self.cell_size;
                    let pz = origin_z + (z as f32 + 0.5) * self.cell_size;
                    let distance = ((px - position.x).powi(2) + (pz - position.z).powi(2)).sqrt();
                    if distance > radius {
                        continue;
                    }
                    let pressed = depth * (1.0 - distance / radius);
                    details.press_mud(index, pressed, self.wetness[index], self.snow[index]);
                }
            }
            self.touch();
        }
        let mut marked = false;
        for z in (cz - reach)..=(cz + reach) {
            for x in (cx - reach)..=(cx + reach) {
                if x < 0 || z < 0 || x >= self.cells as i32 || z >= self.cells as i32 {
                    continue;
                }
                let index = (z * self.cells as i32 + x) as usize;
                let cover = (self.snow[index] / MAX_SNOW_DEPTH).clamp(0.0, 1.0);
                if cover <= 0.0 {
                    continue;
                }
                let (px, pz) = self.cell_centre(x as u32, z as u32);
                let distance = ((px - position.x).powi(2) + (pz - position.z).powi(2)).sqrt();
                if distance > radius {
                    continue;
                }
                let pressed = depth * cover * (1.0 - distance / radius);
                marked |= pressed > self.track[index];
                self.track[index] = self.track[index].max(pressed);
            }
        }
        if marked {
            self.touch();
        }
    }

    /// Wetness at a world point, 0 to 1, bilinear between cell centres. Points outside the
    /// window take the nearest edge cell.
    pub fn wetness_at(&self, x: f32, z: f32) -> f32 {
        self.sample(&self.wetness, x, z)
    }

    /// Snow depth in metres at a world point.
    pub fn snow_depth_at(&self, x: f32, z: f32) -> f32 {
        self.sample(&self.snow, x, z)
    }

    /// Track depression at a world point, 0 to 1.
    pub fn track_at(&self, x: f32, z: f32) -> f32 {
        self.sample(&self.track, x, z)
    }

    /// The baked sky exposure the grid is using at a world point, 0 to 1.
    pub fn sky_at(&self, x: f32, z: f32) -> f32 {
        self.sample(&self.sky, x, z)
    }

    /// The baked puddle mask at a world point, 0 to 1.
    pub fn puddle_at(&self, x: f32, z: f32) -> f32 {
        self.sample(&self.puddle, x, z)
    }

    /// How full the puddle at a point is, 0 to 1 (Phase 53f): 0 where puddles do not fill on
    /// their own.
    pub fn puddle_fill_at(&self, x: f32, z: f32) -> f32 {
        self.sample(&self.fill, x, z)
    }

    /// The mean wetness of a square of ground `half_extent` metres each way from `centre`,
    /// over a fixed four-by-four pattern of samples. What a terrain tile's friction is scaled
    /// by: one number for the tile, cheap enough to ask for every tile every tick.
    pub fn mean_wetness_over(&self, centre: Vec3, half_extent: f32) -> f32 {
        let mut total = 0.0;
        for row in 0..4 {
            for column in 0..4 {
                let offset = |i: u32| (i as f32 / 3.0 - 0.5) * 2.0 * half_extent;
                total += self.wetness_at(centre.x + offset(column), centre.z + offset(row));
            }
        }
        total / 16.0
    }

    /// The window as one `Rgba8` image of `resolution` texels a side over a square
    /// `extent_m` metres across, centred on `center`.
    ///
    /// The renderer uploads it and nothing else: every number in it was decided here.
    pub fn pack(&self, center: Vec3, extent_m: f32, resolution: u32) -> SurfaceImage {
        self.pack_planes(center, extent_m, resolution, false).0
    }

    /// [`SurfaceGrid::pack`] and [`SurfaceGrid::pack_exposure`] of it in one walk, each the
    /// same bytes the call of its own makes: what the renderer is fed every fourth frame.
    pub fn pack_with_exposure(
        &self,
        center: Vec3,
        extent_m: f32,
        resolution: u32,
    ) -> (SurfaceImage, Vec<u8>) {
        self.pack_planes(center, extent_m, resolution, true)
    }

    /// The pack's one walk. Each texel's place among the cells -- the four cells and the two
    /// fractions [`SurfaceGrid::sample`] works out -- is found once and every plane read
    /// through it, where the pack used to find it again for each of the six reads it makes.
    /// The arithmetic is `sample`'s, step for step, so the bytes are too.
    ///
    /// The rows go out in bands of [`PACK_BAND_ROWS`] across the engine's threads and come back
    /// in order. A texel reads the grid and writes only its own bytes, so the image is the same
    /// on one thread or many.
    fn pack_planes(
        &self,
        center: Vec3,
        extent_m: f32,
        resolution: u32,
        exposure: bool,
    ) -> (SurfaceImage, Vec<u8>) {
        let resolution = resolution.max(1);
        let extent = extent_m.max(self.cell_size);
        let texel = extent / resolution as f32;
        let origin = [center.x - extent / 2.0, center.z - extent / 2.0];
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let rows: Vec<u32> = (0..resolution).collect();
        let bands = ackee_core::tasks::par_chunks(&rows, PACK_BAND_ROWS, |_, rows| {
            let texels = rows.len() * resolution as usize;
            let mut rgba = Vec::with_capacity(texels * 4);
            let mut sky = Vec::with_capacity(if exposure { texels } else { 0 });
            for &z in rows {
                for x in 0..resolution {
                    let px = origin[0] + (x as f32 + 0.5) * texel;
                    let pz = origin[1] + (z as f32 + 0.5) * texel;
                    let at = self.bilinear(px, pz);
                    let wetness = at.of(&self.wetness);
                    rgba.push(byte(wetness));
                    rgba.push(byte(at.of(&self.snow) / MAX_SNOW_DEPTH));
                    rgba.push(byte(at.of(&self.track)));
                    // The puddle as the shader reads it: the baked mask, or where puddles fill
                    // on their own the mask shifted so the water spreads from the deepest part
                    // of the hollow (mask 1) to its edge as the puddle fills, whatever the
                    // wetness says.
                    let mask = at.of(&self.puddle);
                    let level = if !self.dynamic || mask <= 0.0 {
                        mask
                    } else {
                        (mask + at.of(&self.fill) - wetness).clamp(0.0, 1.0)
                    };
                    rgba.push(byte(level));
                    if exposure {
                        sky.push(byte(at.of(&self.sky)));
                    }
                }
            }
            (rgba, sky)
        });
        let texels = (resolution * resolution) as usize;
        let mut rgba = Vec::with_capacity(texels * 4);
        let mut sky = Vec::with_capacity(if exposure { texels } else { 0 });
        for (band, band_sky) in bands {
            rgba.extend_from_slice(&band);
            sky.extend_from_slice(&band_sky);
        }
        let (detail, deep) = self.pack_details(center, origin, texel, resolution);
        let image = SurfaceImage {
            origin,
            cell_size: texel,
            resolution,
            rgba,
            detail,
            deep,
        };
        (image, sky)
    }

    /// Phase 53f's two layers over the same square the image covers (the deep one over the
    /// square of its own cell size centred where the image is), or nothing where the scene has
    /// no `surfaces`. Bands of rows across the threads, as the image's own are.
    fn pack_details(
        &self,
        center: Vec3,
        origin: [f32; 2],
        texel: f32,
        resolution: u32,
    ) -> (Vec<u8>, Vec<u8>) {
        let Some(details) = &self.details else {
            return (Vec::new(), Vec::new());
        };
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let rows: Vec<u32> = (0..resolution).collect();
        let bands = ackee_core::tasks::par_chunks(&rows, PACK_BAND_ROWS, |_, rows| {
            let mut rgba = Vec::with_capacity(rows.len() * resolution as usize * 4);
            for &z in rows {
                for x in 0..resolution {
                    let px = origin[0] + (x as f32 + 0.5) * texel;
                    let pz = origin[1] + (z as f32 + 0.5) * texel;
                    let at = self.bilinear(px, pz);
                    let open = if details.open.is_empty() {
                        0.0
                    } else {
                        at.of(&details.open)
                    };
                    rgba.push(byte(open / MAX_SNOW_DEPTH));
                    let mud = if details.mud.is_empty() {
                        0.0
                    } else {
                        at.of(&details.mud)
                    };
                    rgba.push(byte(mud));
                    // The cell the texel's centre is in, unfiltered: a height is not blended.
                    let top = if details.top.is_empty() || details.open.is_empty() {
                        f32::NAN
                    } else {
                        self.cell_value(&details.top, px, pz)
                    };
                    rgba.extend_from_slice(&encode_top(top));
                }
            }
            rgba
        });
        let detail = bands.concat();
        let deep = match &details.deep {
            Some(deep) => {
                let half = crate::surface_details::DEEP_CELLS as f32
                    * crate::surface_details::DEEP_CELL_SIZE
                    / 2.0;
                let coarse = |x: f32, z: f32| (self.snow_depth_at(x, z), None);
                deep.pack([center.x - half, center.z - half], resolution, &coarse)
            }
            None => Vec::new(),
        };
        (detail, deep)
    }

    /// The value of the cell a world point is in, unfiltered; the nearest edge cell outside.
    fn cell_value(&self, plane: &[f32], x: f32, z: f32) -> f32 {
        let [origin_x, origin_z] = self.origin();
        let last = self.cells as i32 - 1;
        let cx = (((x - origin_x) / self.cell_size).floor() as i32).clamp(0, last);
        let cz = (((z - origin_z) / self.cell_size).floor() as i32).clamp(0, last);
        plane[(cz * self.cells as i32 + cx) as usize]
    }

    /// The baked sky exposure over the same square an image covers, one byte a texel.
    ///
    /// A plane of its own rather than a fifth channel: the four the image has are all spent,
    /// and nothing shades from the exposure -- the grid has already spent it on the wetness and
    /// the snow it decided. It is here so that `DebugView::SkyExposure` has something to show,
    /// which is how a barn missing from the cook is found.
    pub fn pack_exposure(&self, image: &SurfaceImage) -> Vec<u8> {
        let resolution = image.resolution.max(1);
        let mut bytes = Vec::with_capacity((resolution * resolution) as usize);
        for z in 0..resolution {
            for x in 0..resolution {
                let px = image.origin[0] + (x as f32 + 0.5) * image.cell_size;
                let pz = image.origin[1] + (z as f32 + 0.5) * image.cell_size;
                bytes.push((self.sky_at(px, pz).clamp(0.0, 1.0) * 255.0).round() as u8);
            }
        }
        bytes
    }

    /// A hash of the whole window: where it is and every cell's wetness, snow and tracks, bit
    /// for bit. [`crate::game::GameReport`] carries it, so a run that surfaces differently
    /// fails parity rather than merely looking different.
    ///
    /// The ground (exposure, puddles, slope) is left out on purpose: it is read from the world
    /// rather than simulated, and a machine that has streamed fewer tiles has read less of it
    /// without having simulated anything differently.
    pub fn hash(&self) -> u64 {
        let mut bytes = Vec::with_capacity(self.wetness.len() * 12 + 16);
        bytes.extend_from_slice(&self.base[0].to_le_bytes());
        bytes.extend_from_slice(&self.base[1].to_le_bytes());
        bytes.extend_from_slice(&self.cells.to_le_bytes());
        bytes.extend_from_slice(&self.cell_size.to_le_bytes());
        for plane in [&self.wetness, &self.snow, &self.track] {
            for value in plane {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        if self.dynamic {
            for value in &self.fill {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        if let Some(details) = &self.details {
            details.hash_into(&mut bytes);
        }
        ackee_vfs::content_hash(&bytes)
    }

    /// Loads the baked map for each terrain that has one, once. A file that is not there is
    /// remembered as missing, so a game that never baked does not stat a file every tick.
    pub fn load_maps(&mut self, files: &[PathBuf]) {
        for file in files {
            if self.maps.iter().any(|(path, _)| path == file) {
                continue;
            }
            let map = match ackee_asset::load_sky_exposure(file) {
                Ok(map) => Some(map),
                Err(error) => {
                    // Not an error the game can do anything about mid-frame: an unbaked
                    // terrain is simply out in the open.
                    ackee_core::log::debug!(%error, "no sky-exposure map for a terrain");
                    None
                }
            };
            self.maps.push((file.clone(), map));
            self.read = 0;
        }
    }

    /// The maps loaded so far, for the ground probe to sample.
    pub fn maps(&self) -> impl Iterator<Item = &SkyExposure> {
        self.maps.iter().filter_map(|(_, map)| map.as_ref())
    }

    /// Puts a map in directly, for tests and for tools that bake in memory.
    pub fn insert_map(&mut self, file: PathBuf, map: SkyExposure) {
        self.read = 0;
        match self.maps.iter_mut().find(|(path, _)| *path == file) {
            Some(slot) => slot.1 = Some(map),
            None => self.maps.push((file, Some(map))),
        }
    }

    fn cell_centre(&self, x: u32, z: u32) -> (f32, f32) {
        let [origin_x, origin_z] = self.origin();
        (
            origin_x + (x as f32 + 0.5) * self.cell_size,
            origin_z + (z as f32 + 0.5) * self.cell_size,
        )
    }

    fn sample(&self, plane: &[f32], x: f32, z: f32) -> f32 {
        self.bilinear(x, z).of(plane)
    }

    /// Where a world point falls among the cell centres, for [`SurfaceGrid::sample`]. Points
    /// outside the window take the nearest edge cell.
    fn bilinear(&self, x: f32, z: f32) -> Bilinear {
        let [origin_x, origin_z] = self.origin();
        let u = (x - origin_x) / self.cell_size - 0.5;
        let v = (z - origin_z) / self.cell_size - 0.5;
        let last = self.cells as i32 - 1;
        let x0 = (u.floor() as i32).clamp(0, last);
        let z0 = (v.floor() as i32).clamp(0, last);
        let x1 = (x0 + 1).min(last);
        let z1 = (z0 + 1).min(last);
        let fx = (u - x0 as f32).clamp(0.0, 1.0);
        let fz = (v - z0 as f32).clamp(0.0, 1.0);
        let cells = self.cells as i32;
        let index = |x: i32, z: i32| (z * cells + x) as usize;
        Bilinear {
            corners: [index(x0, z0), index(x1, z0), index(x0, z1), index(x1, z1)],
            fx,
            fz,
        }
    }
}

/// A point's four cells and its place between them: [`SurfaceGrid::bilinear`].
#[derive(Debug, Clone, Copy)]
struct Bilinear {
    /// (x0, z0), (x1, z0), (x0, z1), (x1, z1).
    corners: [usize; 4],
    fx: f32,
    fz: f32,
}

impl Bilinear {
    /// The plane at the point, blended along X and then Z.
    fn of(&self, plane: &[f32]) -> f32 {
        let [a, b, c, d] = self.corners.map(|i| plane[i]);
        let top = a + (b - a) * self.fx;
        let bottom = c + (d - c) * self.fx;
        top + (bottom - top) * self.fz
    }
}

/// Moves one plane of the window by `shift` whole cells -- cell `(x, z)` takes what was at
/// `(x + shift[0], z + shift[1])` -- and fills what has just entered the window with `fill`.
///
/// In place, a row at a time, in the order that reads every source row before it is written:
/// rows whose source lies further on are done first when the window moves on, last when it moves
/// back. Within a row the copy is a `memmove`, so a shift along X alone overlaps safely.
pub(crate) fn shift_plane<T: Copy>(plane: &mut [T], cells: i32, shift: [i32; 2], fill: T) {
    let [sx, sz] = shift;
    if sx.abs() >= cells || sz.abs() >= cells {
        plane.fill(fill);
        return;
    }
    let n = cells as usize;
    let width = n - sx.unsigned_abs() as usize;
    // Source and destination columns of the part of a row that stays in the window.
    let (from, to) = if sx >= 0 {
        (sx as usize, 0)
    } else {
        (0, sx.unsigned_abs() as usize)
    };
    let mut row = |z: i32| {
        let dst = z as usize * n;
        let old_z = z + sz;
        if !(0..cells).contains(&old_z) {
            plane[dst..dst + n].fill(fill);
            return;
        }
        let src = old_z as usize * n;
        plane.copy_within(src + from..src + from + width, dst + to);
        if sx >= 0 {
            plane[dst + width..dst + n].fill(fill);
        } else {
            plane[dst..dst + to].fill(fill);
        }
    };
    if sz > 0 {
        (0..cells).for_each(&mut row);
    } else {
        (0..cells).rev().for_each(&mut row);
    }
}

/// The `.expo` file beside a terrain manifest.
pub fn exposure_path(manifest: &Path) -> PathBuf {
    let name = manifest.to_string_lossy().replace('\\', "/");
    PathBuf::from(ackee_asset::cooked::sky_exposure_name(&name))
}

/// What the fixed-step surface system touches.
///
/// It is a parallel system for the same reason the weather's is: everything it reads is
/// declared, nothing else in the fixed step writes the grid, and the terrain it reads is read
/// by the collider system in the same stage rather than written.
pub fn surface_access() -> SystemAccess {
    SystemAccess::new()
        .reads::<Transform>()
        .reads::<ackee_scene::Parent>()
        .reads::<Camera>()
        .reads::<Terrain>()
        .reads::<TerrainStream>()
        .resource::<FixedTime>()
        .resource::<Weather>()
        .resource::<crate::weather_map::WeatherMap>()
        .resource::<ackee_physics::Physics>()
        // What is not a roof, for the tops Phase 53f casts.
        .reads::<ackee_physics::CharacterController>()
        .reads::<ackee_physics::RigidBody>()
        .resource_mut::<SurfaceGrid>()
}

/// Advances the surface grid one fixed step, after the weather.
pub fn update_surface(view: &mut (impl WorldView + Hierarchy)) {
    let Some(fixed) = view.resource::<FixedTime>() else {
        return;
    };
    let step = fixed.step_secs();
    let Some(weather) = view.resource::<Weather>().map(Precipitation::from_weather) else {
        return;
    };
    if view.resource::<SurfaceGrid>().is_none() {
        return;
    }
    let camera = view
        .query::<(&Transform, &Camera)>()
        .find(|(_, camera)| camera.active)
        .map_or(Vec3::ZERO, |(transform, _)| transform.translation);

    // Which terrains there are and where they stand: composing a world transform reads
    // entities the query never yielded, so it cannot run inside one.
    let entities: Vec<Entity> = view
        .query::<(Entity, &Terrain, &TerrainStream)>()
        .map(|(entity, _, _)| entity)
        .collect();
    let terrains: Vec<(Entity, Vec3)> = entities
        .into_iter()
        .filter_map(|entity| Some((entity, world_transform(view, entity)?.translation)))
        .collect();
    let files: Vec<PathBuf> = terrains
        .iter()
        .filter_map(|(entity, _)| view.get::<Terrain>(*entity))
        .map(|terrain| exposure_path(&terrain.asset))
        .collect();
    let water = view
        .resource::<ackee_physics::Physics>()
        .map(ackee_physics::Physics::water_shared)
        .filter(|field| !field.bodies.is_empty());
    let state = GroundState {
        terrains: terrains
            .iter()
            .filter_map(|&(entity, origin)| {
                let stream = view.get::<TerrainStream>(entity)?;
                Some((entity, origin, stream.0.revision()))
            })
            .collect(),
        water: water.clone(),
    };
    if let Some(grid) = view.resource_mut::<SurfaceGrid>() {
        grid.load_maps(&files);
        grid.ground_from(state);
    }

    view.with_resource_mut::<SurfaceGrid, _>(|grid, view| {
        // Out of the grid for the length of the step, so the probe below can read the maps
        // while the grid itself is being written.
        let maps = std::mem::take(&mut grid.maps);
        // Each terrain's stream looked up once a tick rather than once a cell.
        let queries: Vec<(TerrainQuery<'_, ackee_terrain::TerrainStreamer>, Vec3)> = terrains
            .iter()
            .filter_map(|(entity, origin)| {
                let stream = view.get::<TerrainStream>(*entity)?;
                Some((TerrainQuery::new(*stream.0.layout(), &stream.0), *origin))
            })
            .collect();
        let probe = |x: f32, z: f32| {
            let mut ground = Ground::default();
            for (path, map) in &maps {
                let _ = path;
                if let Some(map) = map
                    && map.contains(x, z)
                {
                    ground.sky = map.exposure_at(x, z);
                    ground.puddle = map.puddle_at(x, z);
                    break;
                }
            }
            for (query, origin) in &queries {
                let (lx, lz) = ackee_terrain::local_xz(x, z, *origin);
                if let Some((height, normal)) = query.height_and_normal_at_local(lx, lz) {
                    ground.up = normal.y;
                    let height = origin.y + height;
                    ground.height = Some(height);
                    if let Some(water) = &water {
                        ground.water = crate::water::ground_water(water, x, z, height);
                    }
                    break;
                }
            }
            ground
        };
        // Where the weather map varies, each cell has its own weather (Phase 53).
        let regional = view
            .resource::<crate::weather_map::WeatherMap>()
            .filter(|map| map.varies())
            .zip(view.resource::<Weather>());
        match regional {
            Some((map, global)) => {
                let sampler = map.sampler(global);
                let pulse = global.rain_pulse();
                let field = |point: Vec3| CellWeather::from_sample(&sampler.at(point), pulse);
                grid.advance_regional(&weather, step, camera, &probe, &field);
            }
            None => grid.advance(&weather, step, camera, &probe),
        }
        grid.maps = maps;
        // Phase 53f: the tops of the static world, cast down through the physics world. A
        // body that moves or a character is not a roof: the ray goes on through it.
        if grid.details.is_some() {
            let physics = view.resource::<ackee_physics::Physics>();
            let solid = |entity: Entity| {
                view.get::<ackee_physics::CharacterController>(entity)
                    .is_none()
                    && view
                        .get::<ackee_physics::RigidBody>(entity)
                        .is_none_or(|body| body.0.kind != ackee_scene::format::BodyKind::Dynamic)
            };
            let top = |x: f32, z: f32, from: f32| -> Option<f32> {
                let physics = physics?;
                let mut origin = Vec3::new(x, from + crate::surface_details::TOP_PROBE_ABOVE, z);
                let mut reach = crate::surface_details::TOP_PROBE_REACH;
                for _ in 0..4 {
                    let hit = physics.raycast(origin, Vec3::NEG_Y, reach, None)?;
                    if solid(hit.entity) {
                        return Some(hit.point.y);
                    }
                    let below = hit.point.y - 0.05;
                    reach -= origin.y - below;
                    origin.y = below;
                    if reach <= 0.0 {
                        return None;
                    }
                }
                None
            };
            grid.advance_details(&weather, step, camera, &top);
        }
    });
}

/// Writes the frame's global surface parameters to the renderer.
///
/// A post-update system of its own rather than a line in whatever else pushes per-frame
/// renderer state, because there is no such place for material parameters: the scene's are
/// pushed once at load and the volumes' when the blend changes, and the weather's change every
/// frame. It is a no-op without weather, so a scene from before Phase 21 never sets the
/// parameter and the shaders go on seeing the zero they always saw.
pub fn feed_surface_parameters(world: &mut ackee_ecs::World) {
    let Some(weather) = world.resource::<Weather>() else {
        return;
    };
    let value = [
        weather.wetness().clamp(0.0, 1.0),
        weather.snow_cover().clamp(0.0, 1.0),
        weather.temperature(),
        0.0,
    ];
    if let Some(renderer) = world.resource_mut::<Renderer>()
        && renderer.material_parameter(WETNESS_PARAMETER) != Some(value)
    {
        renderer.set_material_parameter(WETNESS_PARAMETER, value);
    }
}

/// How deep a walking character presses the snow, as a share of a full cover: 0.6, scaled by
/// nothing else.
///
/// A constant rather than a figure worked out from the character's mass, because a character
/// controller is kinematic and has no mass to work it out from -- it is a capsule that is told
/// where to go. Six tenths is a boot print: deep enough to read against the cover around it and
/// shallow enough that walking twice over the same ground does not dig a trench (the grid takes
/// the deeper of the two rather than adding them).
pub const CHARACTER_TRACK_DEPTH: f32 = 0.6;
/// The capsule radius a character with no collider of its own is stamped at, in metres.
pub const DEFAULT_CHARACTER_RADIUS: f32 = 0.3;
/// The footprint radius a dynamic body with no collider of its own is stamped at, in metres.
pub const DEFAULT_BODY_RADIUS: f32 = 0.5;
/// Kilograms of body mass that press a full-depth track. A crate at 200 kg or more leaves the
/// deepest mark the grid can hold; a bucket at 20 kg leaves a tenth of it.
pub const TRACK_MASS_FOR_FULL_DEPTH: f32 = 200.0;
/// The shallowest track a dynamic body leaves, however light it is. Something resting in snow
/// has made a mark, and a mark that rounds to nothing would flicker in and out as the cover
/// drifted.
pub const MIN_BODY_TRACK_DEPTH: f32 = 0.1;
/// Metres a second of *vertical* speed above which a dynamic body is falling or bouncing rather
/// than resting on the snow, and leaves nothing.
pub const TRACK_RESTING_SPEED: f32 = 0.5;
/// How far below a dynamic body's origin the ground may be for it to count as standing on it,
/// in metres, on top of its own footprint radius.
pub const TRACK_GROUND_PROBE: f32 = 0.25;
/// Metres an entity must travel before it stamps again.
///
/// Without it a character walking at 3 m/s stamps sixty times over five centimetres of ground
/// and the trail is one smeared band; with it the trail is a line of prints half a metre apart,
/// which at a two-metre cell is one print a cell. It is measured on the XZ plane, so a lift
/// does not count as travel.
pub const TRACK_STRIDE: f32 = 0.5;

/// Where each entity last pressed a track, so that a thing standing still stamps once and a
/// thing walking stamps a print a stride.
///
/// A [`BTreeMap`](std::collections::BTreeMap) and not a hash map: the iteration order reaches
/// the grid through the order the stamps are applied, and an order that depended on a hash seed
/// would be an order that changed between runs. The key is [`Entity::to_bits`] rather than the
/// entity, because that is the ordering the rest of the engine sorts entities by and
/// [`Entity`] is not itself ordered. Entities that are no longer stamping are dropped each
/// tick, so a level that spawns and despawns for an hour does not grow it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackStamps(pub std::collections::BTreeMap<u64, Vec3>);

/// An entity's gameplay tags through a view: what [`ackee_scene::gameplay::tags_of`] answers
/// for a world.
fn tags_in_view(
    view: &impl WorldView,
    entity: Entity,
) -> ackee_scene::gameplay::rules::tags::TagSet {
    let mut tags = view
        .get::<ackee_scene::gameplay::GameplayTags>(entity)
        .map(|t| t.0.clone())
        .unwrap_or_default();
    if let Some(state) = view.get::<ackee_scene::gameplay::GameplayAttributes>(entity) {
        for tag in state.effects.granted_tags().iter() {
            tags.add(tag);
        }
    }
    tags
}

/// What the fixed-step track system touches.
pub fn surface_tracks_access() -> SystemAccess {
    SystemAccess::new()
        .reads::<Transform>()
        .reads::<ackee_scene::Parent>()
        .reads::<ackee_physics::CharacterController>()
        .reads::<ackee_physics::Collider>()
        .reads::<ackee_physics::RigidBody>()
        .reads::<ackee_scene::gameplay::GameplayTags>()
        .reads::<ackee_scene::gameplay::GameplayAttributes>()
        .resource::<ackee_physics::Physics>()
        .resource::<Weather>()
        .resource_mut::<SurfaceGrid>()
        .resource_mut::<TrackStamps>()
}

/// Presses this tick's tracks into the grid, straight after [`update_surface`].
///
/// **Who stamps.** A character controller stamps while it is `grounded`, at its collider's
/// capsule radius and [`CHARACTER_TRACK_DEPTH`]. A rigid body stamps while it is dynamic, awake,
/// moving slower than [`TRACK_RESTING_SPEED`] up or down, and standing within
/// [`TRACK_GROUND_PROBE`] metres of something below it, at its collider's footprint radius and
/// a depth of `clamp(mass / `[`TRACK_MASS_FOR_FULL_DEPTH`]`, `[`MIN_BODY_TRACK_DEPTH`]`, 1)`.
/// A body in the air leaves nothing, and nor does one still bouncing: a crate that has come to
/// rest has pressed the snow, a crate mid-flight has not.
///
/// **Where.** The entity's world XZ, and only into cells that have snow in them --
/// [`SurfaceGrid::stamp_track`] scales each cell by its own cover, so this is a walk of a dozen
/// cells and no writes at all on ground with no snow on it.
///
/// **Whose.** Every candidate whose gameplay tags match the weather's `tracks` query (Phase
/// 54a; [`Weather::tracks`]): all of them when it is empty, as before.
///
/// **How often.** Once per [`TRACK_STRIDE`] metres travelled, remembered per entity in
/// [`TrackStamps`], so a walk is a line of prints rather than a smear and a thing standing still
/// presses its mark once.
pub fn update_surface_tracks(view: &mut (impl WorldView + Hierarchy)) {
    if view.resource::<SurfaceGrid>().is_none() {
        return;
    }
    if view.resource::<TrackStamps>().is_none() {
        // Nothing to remember into yet. The grid is inserted with the weather and this is its
        // companion, so this only happens in a world assembled by hand.
        return;
    }

    // Who is a candidate, in entity order: the query is walked first because composing a world
    // transform reads entities the query never yielded, and because the grid wants its stamps
    // applied in an order that does not depend on the archetype walk.
    let mut candidates: Vec<Entity> = view
        .query_filtered::<Entity, ackee_ecs::With<ackee_physics::CharacterController>>()
        .collect();
    candidates.extend(view.query_filtered::<Entity, ackee_ecs::With<ackee_physics::RigidBody>>());
    candidates.sort_unstable_by_key(|entity| entity.to_bits());
    candidates.dedup();
    // Only those whose tags the weather's `tracks` lets press (Phase 54a).
    if let Some(filter) = view
        .resource::<Weather>()
        .map(|w| w.tracks().clone())
        .filter(|q| !q.is_empty())
    {
        candidates.retain(|&entity| filter.matches(&tags_in_view(view, entity)));
    }
    if candidates.is_empty() {
        if let Some(stamps) = view.resource_mut::<TrackStamps>() {
            stamps.0.clear();
        }
        return;
    }

    // What each of them would press, worked out before the grid is borrowed.
    let mut wanted: Vec<(Entity, Vec3, f32, f32)> = Vec::new();
    for entity in candidates {
        let Some(placed) = world_transform(view, entity) else {
            continue;
        };
        let spread = placed.scale.x.abs().max(placed.scale.z.abs()).max(1e-3);
        let collider = view.get::<ackee_physics::Collider>(entity).cloned();
        if let Some(controller) = view.get::<ackee_physics::CharacterController>(entity) {
            if !controller.grounded {
                continue;
            }
            let radius = collider
                .as_ref()
                .map_or(DEFAULT_CHARACTER_RADIUS, |c| footprint_radius(&c.0));
            wanted.push((
                entity,
                placed.translation,
                radius * spread,
                CHARACTER_TRACK_DEPTH,
            ));
            continue;
        }
        let Some(body) = view.get::<ackee_physics::RigidBody>(entity) else {
            continue;
        };
        if body.0.kind != ackee_scene::format::BodyKind::Dynamic {
            continue;
        }
        let Some(physics) = view.resource::<ackee_physics::Physics>() else {
            continue;
        };
        if physics.is_sleeping(entity) != Some(false) {
            continue;
        }
        if physics
            .linear_velocity(entity)
            .is_none_or(|velocity| velocity.y.abs() > TRACK_RESTING_SPEED)
        {
            continue;
        }
        let radius = collider
            .as_ref()
            .map_or(DEFAULT_BODY_RADIUS, |c| footprint_radius(&c.0))
            * spread;
        // A short ray straight down from inside the body: a crate held in the air by a crane is
        // resting and still leaves nothing.
        let reach = radius + TRACK_GROUND_PROBE;
        if physics
            .raycast(placed.translation, Vec3::NEG_Y, reach, Some(entity))
            .is_none()
        {
            continue;
        }
        let depth = (physics.mass(entity).unwrap_or(0.0) / TRACK_MASS_FOR_FULL_DEPTH)
            .clamp(MIN_BODY_TRACK_DEPTH, 1.0);
        wanted.push((entity, placed.translation, radius, depth));
    }

    let stride = TRACK_STRIDE * TRACK_STRIDE;
    let mut stamped: std::collections::BTreeMap<u64, Vec3> = Default::default();
    let previous = view
        .resource::<TrackStamps>()
        .map(|stamps| stamps.0.clone())
        .unwrap_or_default();
    if let Some(grid) = view.resource_mut::<SurfaceGrid>() {
        for (entity, position, radius, depth) in wanted {
            let bits = entity.to_bits();
            let moved = previous.get(&bits).is_none_or(|last| {
                let (dx, dz) = (position.x - last.x, position.z - last.z);
                dx * dx + dz * dz >= stride
            });
            if moved {
                grid.stamp_track(position, radius, depth);
                // And through deep snow, a trench from the last print to this one (Phase 53f).
                let from = previous.get(&bits).copied().unwrap_or(position);
                grid.plough(from, position, radius);
                stamped.insert(bits, position);
            } else if let Some(last) = previous.get(&bits) {
                stamped.insert(bits, *last);
            }
        }
    }
    if let Some(stamps) = view.resource_mut::<TrackStamps>() {
        stamps.0 = stamped;
    }
}

/// How wide a mark a collider makes on the ground it stands on, in metres.
///
/// The round shapes give their radius and the boxes the mean of their two horizontal half
/// extents, which is the radius of a circle of about the same footprint; a mesh or a height
/// field is not a thing that stands on snow and takes the default.
fn footprint_radius(collider: &ackee_physics::ColliderDesc) -> f32 {
    use ackee_physics::ShapeDesc;
    match &collider.shape {
        ShapeDesc::Ball { radius }
        | ShapeDesc::Capsule { radius, .. }
        | ShapeDesc::Cylinder { radius, .. }
        | ShapeDesc::Cone { radius, .. } => radius.abs(),
        ShapeDesc::Cuboid { half_extents } => (half_extents[0].abs() + half_extents[2].abs()) * 0.5,
        ShapeDesc::RoundCuboid {
            half_extents,
            border_radius,
        } => (half_extents[0].abs() + half_extents[2].abs()) * 0.5 + border_radius.abs(),
        _ => DEFAULT_BODY_RADIUS,
    }
}

/// Puts a surface grid in the world, seeded from the weather already there.
pub fn insert_surface_grid(world: &mut ackee_ecs::World) {
    let weather = world
        .resource::<Weather>()
        .map(Precipitation::from_weather)
        .unwrap_or_default();
    let mut grid = SurfaceGrid::new(&weather, SurfaceSettings::default());
    let features = world.resource::<Weather>().and_then(Weather::surfaces);
    if features.is_some() {
        grid.set_features(features);
        // A save's trenches (Phase 53f), from the scene it was written as.
        let save = world
            .resource::<crate::game::SceneEnvironment>()
            .and_then(|e| e.0.weather.as_ref())
            .and_then(|w| w.deep_snow_save.clone());
        if let Some(save) = save {
            grid.restore_deep_snow(&save);
        }
    }
    world.insert_resource(grid);
    world.insert_resource(TrackStamps::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: f32 = 1.0 / 60.0;

    fn open(_x: f32, _z: f32) -> Ground {
        Ground::default()
    }

    fn rain() -> Precipitation {
        Precipitation {
            rain: 1.0,
            temperature: 15.0,
            wind: 3.0,
            ..Default::default()
        }
    }

    /// A window that already has a full cover of snow on it. A track is a depression *in* snow,
    /// so anything that stamps has to start from ground that has some.
    fn snowed() -> SurfaceGrid {
        SurfaceGrid::new(
            &Precipitation {
                global_snow: 1.0,
                ..Default::default()
            },
            SurfaceSettings::default(),
        )
    }

    /// Phase 53f: under a climate a puddle fills from rain and then empties at the rate its
    /// temperature and wind give, whatever the wetness does; without one it follows the
    /// wetness, and the hash is the hash it always was.
    #[test]
    fn a_puddle_fills_and_empties_at_its_rate() {
        let hollow = |_x: f32, _z: f32| Ground {
            puddle: 1.0,
            ..Ground::default()
        };
        let settings = SurfaceSettings::default();
        let mut grid = SurfaceGrid::new(&Precipitation::default(), settings);
        let downpour = Precipitation {
            dynamic: true,
            sun: 1.0,
            ..rain()
        };
        // Fifty seconds of rain fills it at 0.02 a second, less what evaporates meanwhile. The
        // rain is at 15 degrees in a 3 m/s wind, which nearly doubles the evaporation, so the
        // puddle is about 0.80 full rather than nearly brim-full.
        for _ in 0..3000 {
            grid.advance(&downpour, STEP, Vec3::ZERO, &hollow);
        }
        let full = grid.puddle_fill_at(0.0, 0.0);
        let wet_evaporation = settings.puddle_evaporation
            * (1.0 + 15.0 * settings.drying_per_degree + 3.0 * settings.drying_per_wind);
        let filled = (settings.puddle_fill_rate - wet_evaporation) * 50.0;
        assert!((full - filled).abs() < 1e-3, "{full}, expected {filled}");
        // Then dry and warm: it loses exactly evaporation × (1 + warmth + wind) a second.
        let dry = Precipitation {
            rain: 0.0,
            temperature: 20.0,
            wind: 5.0,
            dynamic: true,
            sun: 1.0,
            ..Default::default()
        };
        let before = grid.puddle_fill_at(0.0, 0.0);
        for _ in 0..600 {
            grid.advance(&dry, STEP, Vec3::ZERO, &hollow);
        }
        let after = grid.puddle_fill_at(0.0, 0.0);
        let rate = settings.puddle_evaporation
            * (1.0 + 20.0 * settings.drying_per_degree + 5.0 * settings.drying_per_wind);
        assert!(
            ((before - after) - rate * 10.0).abs() < 1e-3,
            "{before} → {after}, expected {}",
            rate * 10.0
        );

        // Without a climate nothing fills and the hash leaves the fill out.
        let mut plain = SurfaceGrid::new(&Precipitation::default(), settings);
        let mut same = SurfaceGrid::new(&Precipitation::default(), settings);
        for _ in 0..60 {
            plain.advance(&rain(), STEP, Vec3::ZERO, &hollow);
            same.advance(&rain(), STEP, Vec3::ZERO, &hollow);
        }
        assert_eq!(plain.puddle_fill_at(0.0, 0.0), 0.0);
        assert_eq!(plain.hash(), same.hash());
    }

    #[test]
    fn open_ground_soaks_and_shaded_ground_does_not() {
        let mut grid = SurfaceGrid::default();
        let shaded = |x: f32, z: f32| {
            if x.abs() < 4.0 && z.abs() < 4.0 {
                Ground {
                    sky: 0.0,
                    ..Default::default()
                }
            } else {
                Ground::default()
            }
        };
        for _ in 0..1800 {
            grid.advance(&rain(), STEP, Vec3::ZERO, &shaded);
        }
        assert!(
            grid.wetness_at(0.0, 0.0) < 0.05,
            "{}",
            grid.wetness_at(0.0, 0.0)
        );
        assert!(grid.wetness_at(60.0, 60.0) > 0.95);
    }

    #[test]
    fn snow_settles_on_the_flat_and_not_on_a_cliff() {
        let mut grid = SurfaceGrid::default();
        let cliff = |x: f32, _z: f32| Ground {
            // A sixty-degree slope on one side of the world.
            up: if x > 0.0 {
                60.0_f32.to_radians().cos()
            } else {
                1.0
            },
            ..Default::default()
        };
        let snowing = Precipitation {
            snow: 1.0,
            temperature: -5.0,
            ..Default::default()
        };
        for _ in 0..1800 {
            grid.advance(&snowing, STEP, Vec3::ZERO, &cliff);
        }
        assert!(grid.snow_depth_at(-40.0, 0.0) > 0.2);
        assert_eq!(grid.snow_depth_at(40.0, 0.0), 0.0);
    }

    #[test]
    fn a_cover_melts_away_in_the_documented_time() {
        let mut grid = SurfaceGrid::new(
            &Precipitation {
                global_snow: 1.0,
                ..Default::default()
            },
            SurfaceSettings::default(),
        );
        assert_eq!(grid.snow_depth_at(0.0, 0.0), MAX_SNOW_DEPTH);
        let thaw = Precipitation {
            temperature: 5.0,
            ..Default::default()
        };
        let ticks = (grid.settings().melt_seconds / STEP).ceil() as u32;
        for _ in 0..ticks / 2 {
            grid.advance(&thaw, STEP, Vec3::ZERO, &open);
        }
        assert!(grid.snow_depth_at(0.0, 0.0) > 0.0);
        for _ in 0..ticks / 2 + 1 {
            grid.advance(&thaw, STEP, Vec3::ZERO, &open);
        }
        assert_eq!(grid.snow_depth_at(0.0, 0.0), 0.0);
    }

    #[test]
    fn a_track_is_stamped_and_snowfall_fills_it_in() {
        let mut grid = snowed();
        grid.stamp_track(Vec3::new(1.0, 0.0, 1.0), 1.0, 1.0);
        assert!(grid.track_at(1.0, 1.0) > 0.4, "{}", grid.track_at(1.0, 1.0));
        assert_eq!(grid.track_at(40.0, 40.0), 0.0);
        let snowing = Precipitation {
            snow: 1.0,
            temperature: -5.0,
            ..Default::default()
        };
        let ticks = (grid.settings().track_refill_seconds / STEP).ceil() as u32 + 1;
        for _ in 0..ticks {
            grid.advance(&snowing, STEP, Vec3::ZERO, &open);
        }
        assert_eq!(grid.track_at(1.0, 1.0), 0.0);
    }

    #[test]
    fn the_window_follows_the_camera_and_keeps_its_overlap() {
        let mut grid = SurfaceGrid::default();
        for _ in 0..600 {
            grid.advance(&rain(), STEP, Vec3::ZERO, &open);
        }
        let before = grid.wetness_at(100.0, 0.0);
        assert!(before > 0.9);
        // Half the window along X: the ground at 100 m is still inside and keeps its state.
        grid.advance(&rain(), STEP, Vec3::new(256.0, 0.0, 0.0), &open);
        assert!((grid.wetness_at(100.0, 0.0) - before).abs() < 0.02);
        assert_eq!(grid.origin()[0], 256.0 - grid.extent() / 2.0);
    }

    #[test]
    fn packing_writes_the_channels_the_renderer_expects() {
        // Sleet at freezing: wet ground that keeps its snow, which is the one weather in which
        // all three of the first channels have something to say at once.
        let mut grid = snowed();
        let sleet = Precipitation {
            rain: 1.0,
            temperature: 0.0,
            wind: 3.0,
            ..Default::default()
        };
        for _ in 0..1800 {
            grid.advance(&sleet, STEP, Vec3::ZERO, &open);
        }
        grid.stamp_track(Vec3::ZERO, 4.0, 1.0);
        let image = grid.pack(Vec3::ZERO, 64.0, 32);
        assert_eq!(image.rgba.len(), 32 * 32 * 4);
        assert_eq!(image.cell_size, 2.0);
        assert_eq!(image.origin, [-32.0, -32.0]);
        let middle = ((16 * 32) + 16) * 4;
        assert!(image.rgba[middle] > 240, "wetness {}", image.rgba[middle]);
        assert!(
            image.rgba[middle + 1] > 240,
            "snow {}",
            image.rgba[middle + 1]
        );
        assert!(image.rgba[middle + 2] > 0);
        // No baked map, so the puddle channel is empty rather than full: an unbaked game has
        // no hollows, not hollows everywhere.
        assert_eq!(image.rgba[middle + 3], 0);
    }

    /// The pack works out each texel's cells once and reads every plane through them, in bands
    /// across threads; this is the pack it replaced, a sample a channel, which it has to match
    /// byte for byte -- off the cell centres, past the window's edge, with puddles that fill.
    #[test]
    fn the_pack_is_the_bytes_the_per_sample_pack_made() {
        let hollows = |x: f32, z: f32| Ground {
            sky: (0.5 + 0.5 * (x * 0.07).sin()).clamp(0.0, 1.0),
            puddle: (0.5 + 0.5 * (z * 0.11).cos()).clamp(0.0, 1.0),
            up: 0.8 + 0.2 * (x * 0.03 + z * 0.05).sin(),
            ..Ground::default()
        };
        let weather = Precipitation {
            rain: 0.6,
            snow: 0.4,
            temperature: -1.0,
            wind: 4.0,
            dynamic: true,
            sun: 0.7,
            ..Default::default()
        };
        let mut grid = SurfaceGrid::new(&weather, SurfaceSettings::default());
        for tick in 0..90 {
            let camera = Vec3::new(tick as f32 * 0.7, 0.0, tick as f32 * -0.3);
            grid.advance(&weather, STEP, camera, &hollows);
            grid.stamp_track(camera, 1.5, 0.8);
        }
        let reference = |center: Vec3, extent_m: f32, resolution: u32| {
            let extent = extent_m.max(grid.cell_size);
            let texel = extent / resolution as f32;
            let origin = [center.x - extent / 2.0, center.z - extent / 2.0];
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            let (mut rgba, mut sky) = (Vec::new(), Vec::new());
            for z in 0..resolution {
                for x in 0..resolution {
                    let px = origin[0] + (x as f32 + 0.5) * texel;
                    let pz = origin[1] + (z as f32 + 0.5) * texel;
                    rgba.push(byte(grid.wetness_at(px, pz)));
                    rgba.push(byte(grid.snow_depth_at(px, pz) / MAX_SNOW_DEPTH));
                    rgba.push(byte(grid.track_at(px, pz)));
                    let mask = grid.puddle_at(px, pz);
                    let level = if !grid.dynamic || mask <= 0.0 {
                        mask
                    } else {
                        (mask + grid.puddle_fill_at(px, pz) - grid.wetness_at(px, pz))
                            .clamp(0.0, 1.0)
                    };
                    rgba.push(byte(level));
                    sky.push(byte(grid.sky_at(px, pz)));
                }
            }
            (rgba, sky)
        };
        for (center, extent, resolution) in [
            (Vec3::new(63.0, 0.0, -27.0), 512.0, 256),
            (Vec3::new(63.3, 0.0, -26.9), 512.0, 256),
            (Vec3::new(10.7, 0.0, 4.2), 300.0, 97),
            (Vec3::new(-900.0, 0.0, 40.0), 64.0, 17),
        ] {
            let (image, exposure) = grid.pack_with_exposure(center, extent, resolution);
            let (rgba, sky) = reference(center, extent, resolution);
            assert!(image.rgba == rgba, "{center} {extent} {resolution}: rgba");
            assert!(exposure == sky, "{center} {extent} {resolution}: exposure");
            assert_eq!(grid.pack(center, extent, resolution), image);
            assert_eq!(grid.pack_exposure(&image), exposure);
        }
    }

    /// A version is new whenever the planes may have changed and the same while they have not.
    /// The grid that leaves out what cannot change anything is the grid that does it all: the
    /// same bits through dry days, rain, snow, frost, a thaw, a walking camera, footprints, a
    /// lake and a swash, whether or not it is told what its ground is read from.
    #[test]
    fn leaving_out_idle_work_changes_no_bit() {
        // A hill for slopes, sky under half of it, a lake and its shore, hollows.
        let ground = |lake: f32| {
            move |x: f32, z: f32| Ground {
                up: (1.0 - (x * 0.01).sin().abs() * 0.5).clamp(0.0, 1.0),
                sky: if z > 20.0 { 0.0 } else { 0.9 },
                puddle: if (x as i32 / 8) % 3 == 0 { 0.6 } else { 0.0 },
                water: (lake - x.hypot(z)).clamp(0.0, 4.0) / 4.0,
                height: Some(x * 0.1),
            }
        };
        let day = |rain: f32, snow: f32, temperature: f32, wind: f32| Precipitation {
            rain,
            snow,
            temperature,
            wind,
            dynamic: true,
            sun: 0.4,
            ..Default::default()
        };
        // What it did before any of it was left out: every row, every tick.
        let mut plain = SurfaceGrid::new(&Precipitation::default(), SurfaceSettings::default());
        let mut idle = plain.clone();
        let mut skipped = 0;
        for tick in 0..900u32 {
            let gust = (tick as f32 * 0.7).sin() * 3.0 + 4.0;
            let weather = match tick / 100 {
                0 | 1 => day(0.0, 0.0, 12.0, gust),
                2 => day(0.8, 0.0, 12.0, gust),
                3 => day(0.0, 0.0, 30.0, gust),
                4 => day(0.0, 1.0, -4.0, gust),
                5 | 6 => day(0.0, 0.0, -4.0, gust),
                _ => day(0.0, 0.0, 90.0, gust),
            };
            let camera = match tick {
                150..400 => Vec3::new(tick as f32 * 0.3, 2.0, 0.0),
                _ => Vec3::new(40.0, 2.0, 0.0),
            };
            // The lake rises once, which the ground's state says.
            let rises = tick >= 60;
            let ground = ground(if rises { 60.0 } else { 40.0 });
            let state = GroundState {
                terrains: vec![(Entity::from_bits(1), Vec3::ZERO, u64::from(rises))],
                water: None,
            };
            let before = idle.version();
            plain.still.fill(Still::default());
            plain.advance(&weather, 1.0 / 60.0, camera, &ground);
            idle.ground_from(state);
            idle.advance(&weather, 1.0 / 60.0, camera, &ground);
            if tick % 37 == 0 {
                for grid in [&mut plain, &mut idle] {
                    grid.stamp_track(Vec3::new(44.0, 0.0, -6.0), 1.0, 0.8);
                }
            }
            assert_eq!(plain.hash(), idle.hash(), "tick {tick}");
            for (a, b) in [(&plain.fill, &idle.fill), (&plain.height, &idle.height)] {
                assert!(a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits()));
            }
            skipped += u32::from(idle.version() == before);
        }
        assert!(skipped > 100, "and it did rest: {skipped} ticks");
    }

    #[test]
    fn the_version_moves_with_the_state() {
        let mut grid = snowed();
        let first = grid.version();
        assert_eq!(grid.version(), first);
        grid.advance(&rain(), STEP, Vec3::ZERO, &open);
        let ticked = grid.version();
        assert_ne!(ticked, first);
        grid.stamp_track(Vec3::ZERO, 2.0, 0.5);
        assert_ne!(grid.version(), ticked);
        // Two grids never share one.
        assert_ne!(snowed().version(), snowed().version());
    }

    /// The window moves its planes in place; this is the copy into fresh planes it replaced,
    /// for every shift up to one past the window's width each way.
    #[test]
    fn shifting_in_place_is_shifting_into_a_new_plane() {
        let cells = 7i32;
        let original: Vec<u32> = (0..(cells * cells) as u32).map(|i| i + 1).collect();
        for sz in -(cells + 1)..=cells + 1 {
            for sx in -(cells + 1)..=cells + 1 {
                let mut expected = vec![0u32; original.len()];
                for z in 0..cells {
                    for x in 0..cells {
                        let (old_x, old_z) = (x + sx, z + sz);
                        if (0..cells).contains(&old_x) && (0..cells).contains(&old_z) {
                            expected[(z * cells + x) as usize] =
                                original[(old_z * cells + old_x) as usize];
                        }
                    }
                }
                let mut plane = original.clone();
                shift_plane(&mut plane, cells, [sx, sz], 0);
                assert_eq!(plane, expected, "shift ({sx}, {sz})");
            }
        }
    }

    #[test]
    fn the_hash_follows_the_state_and_not_the_ground() {
        let mut a = snowed();
        let mut b = snowed();
        for _ in 0..120 {
            a.advance(&rain(), STEP, Vec3::ZERO, &open);
            b.advance(&rain(), STEP, Vec3::ZERO, &open);
        }
        assert_eq!(a.hash(), b.hash());
        b.stamp_track(Vec3::ZERO, 2.0, 0.5);
        assert_ne!(a.hash(), b.hash());
    }
}
