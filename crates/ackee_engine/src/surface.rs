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
//! sampled from the terrain and the cooked `.expo` map; the weather is the same everywhere.
//!
//! **The window.** [`WINDOW_CELLS`] squared cells of [`CELL_SIZE`] metres, so 512 m around the
//! active camera, shifted by whole cells as the camera moves so the overlap keeps its state
//! and only the newly entered strip is initialised -- from the weather's own `wetness` and
//! `snow_cover`, so the edge of the window agrees with the global parameter rather than
//! stepping at it. Ground beyond the window answers from those globals too.
//!
//! **Determinism.** Flat `Vec<f32>`, fixed loop order, no hash maps and no clock: the state
//! after N ticks is a pure function of the weather and the camera path, so
//! [`SurfaceGrid::hash`] goes in the report beside the weather's and two runs on any number of
//! threads agree. The grid is stepped by one system, [`update_surface`], and nothing else
//! writes it.
//!
//! **What is still owed** (milestone 21g): [`SurfaceGrid::stamp_track`] is here and works, but
//! nothing calls it yet. Character controllers and dynamic bodies should stamp their own
//! tracks by mass and radius each tick, which needs the grounded flag and the contact the
//! character controller already computes; that is 21g's, along with the shading of the snow
//! and of the tracks.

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
use crate::weather::{PrecipitationKind, Weather};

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
}

impl Precipitation {
    /// Reads the weather. Rain and snow are the one precipitation intensity put in whichever
    /// slot the kind says, so a change of kind crossfades rather than falling twice.
    pub fn from_weather(weather: &Weather) -> Self {
        let intensity = weather.precipitation_intensity().clamp(0.0, 1.0);
        let (rain, snow) = match weather.precipitation_kind {
            PrecipitationKind::Rain => (intensity, 0.0),
            PrecipitationKind::Snow => (0.0, intensity),
        };
        Self {
            rain,
            snow,
            temperature: weather.temperature(),
            wind: weather.wind_speed(),
            global_wetness: weather.wetness().clamp(0.0, 1.0),
            global_snow: weather.snow_cover().clamp(0.0, 1.0),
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
}

impl Default for Ground {
    fn default() -> Self {
        Self {
            up: 1.0,
            sky: 1.0,
            puddle: 0.0,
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
    /// The band of rows the next tick re-reads from the terrain.
    band: u32,
    /// Whether the ground has been read at all yet. The first step reads the whole window
    /// rather than a band of it: a grid whose first eight ticks thought the barn floor was
    /// open sky would have wet it before it found out.
    warmed: bool,
    settings: SurfaceSettings,
    /// The baked maps, by the file they came from. `None` records a file that is not there, so
    /// a missing map is looked for once rather than every tick.
    maps: Vec<(PathBuf, Option<SkyExposure>)>,
}

impl Default for SurfaceGrid {
    fn default() -> Self {
        Self::new(&Precipitation::default(), SurfaceSettings::default())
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
            band: 0,
            warmed: false,
            settings,
            maps: Vec::new(),
        }
    }

    pub fn settings(&self) -> &SurfaceSettings {
        &self.settings
    }

    pub fn set_settings(&mut self, settings: SurfaceSettings) {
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
        self.shift_to(camera, weather, ground);
        if self.warmed {
            self.refresh_band(ground);
        } else {
            self.refresh_rows(0, self.cells, ground);
            self.warmed = true;
        }
        self.integrate(weather, step.max(0.0));
    }

    /// Moves the window so the camera is in the middle of it, keeping the overlap.
    fn shift_to(
        &mut self,
        camera: Vec3,
        weather: &Precipitation,
        ground: &impl Fn(f32, f32) -> Ground,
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
        let cells = self.cells as i32;
        let count = (self.cells * self.cells) as usize;
        let new_wetness_seed = weather.global_wetness.clamp(0.0, 1.0);
        let new_snow_seed = weather.global_snow.clamp(0.0, 1.0) * MAX_SNOW_DEPTH;
        let mut wetness = vec![new_wetness_seed; count];
        let mut snow = vec![new_snow_seed; count];
        let mut track = vec![0.0; count];
        let mut sky = vec![1.0; count];
        let mut puddle = vec![0.0; count];
        let mut up = vec![1.0; count];
        for z in 0..cells {
            for x in 0..cells {
                let index = (z * cells + x) as usize;
                let (old_x, old_z) = (x + shift[0], z + shift[1]);
                if (0..cells).contains(&old_x) && (0..cells).contains(&old_z) {
                    let old = (old_z * cells + old_x) as usize;
                    wetness[index] = self.wetness[old];
                    snow[index] = self.snow[old];
                    track[index] = self.track[old];
                    sky[index] = self.sky[old];
                    puddle[index] = self.puddle[old];
                    up[index] = self.up[old];
                } else {
                    // Newly entered: the global state, and its ground read at once rather than
                    // waiting for its band to come round.
                    let (px, pz) = (
                        (wanted[0] + x) as f32 * self.cell_size + self.cell_size / 2.0,
                        (wanted[1] + z) as f32 * self.cell_size + self.cell_size / 2.0,
                    );
                    let read = ground(px, pz);
                    sky[index] = read.sky;
                    puddle[index] = read.puddle;
                    up[index] = read.up;
                }
            }
        }
        self.base = wanted;
        self.wetness = wetness;
        self.snow = snow;
        self.track = track;
        self.sky = sky;
        self.puddle = puddle;
        self.up = up;
    }

    /// Re-reads one band of rows from the world, so tiles that streamed in and maps that
    /// loaded reach the grid without a sweep of the whole window every tick.
    fn refresh_band(&mut self, ground: &impl Fn(f32, f32) -> Ground) {
        let rows = self.cells.div_ceil(REFRESH_BANDS).max(1);
        let first = self.band * rows;
        self.band = (self.band + 1) % REFRESH_BANDS;
        self.refresh_rows(first, rows, ground);
    }

    fn refresh_rows(&mut self, first: u32, rows: u32, ground: &impl Fn(f32, f32) -> Ground) {
        for z in first..(first + rows).min(self.cells) {
            for x in 0..self.cells {
                let index = (z * self.cells + x) as usize;
                let (px, pz) = self.cell_centre(x, z);
                let read = ground(px, pz);
                self.sky[index] = read.sky;
                self.puddle[index] = read.puddle;
                self.up[index] = read.up;
            }
        }
    }

    /// The rules, per cell. See the module docs and [`SurfaceSettings`].
    fn integrate(&mut self, weather: &Precipitation, step: f32) {
        let s = &self.settings;
        let warmth = weather.temperature.max(0.0);
        let drying = s.drying_rate
            * (1.0 + warmth * s.drying_per_degree + weather.wind.max(0.0) * s.drying_per_wind);
        let wetting = s.wetting_rate * weather.rain.clamp(0.0, 1.0);
        let falling = weather.snow.clamp(0.0, 1.0);
        let snowfall = s.snowfall_rate * falling;
        let melt = if weather.temperature > 0.0 {
            MAX_SNOW_DEPTH / s.melt_seconds.max(1e-3)
                * (weather.temperature / s.melt_reference_temperature.max(1e-3))
        } else {
            0.0
        };
        let refill = if falling > 0.0 {
            falling / s.track_refill_seconds.max(1e-3)
        } else {
            0.0
        };
        let steep = s.settle_slope_degrees.to_radians().cos();
        let gentle = (s.settle_slope_degrees - s.settle_fade_degrees.max(0.0))
            .max(0.0)
            .to_radians()
            .cos();
        for index in 0..self.wetness.len() {
            let sky = self.sky[index];
            let wet = self.wetness[index];
            // Rain only reaches ground that can see the sky; drying is slower in the shade.
            let dry = drying * (s.shade_drying + (1.0 - s.shade_drying) * sky);
            self.wetness[index] =
                (wet + ((1.0 - wet) * wetting * sky - wet * dry) * step).clamp(0.0, 1.0);

            // Snow settles on ground flat enough to hold it and melts above freezing.
            let settle = ((self.up[index] - steep) / (gentle - steep).max(1e-4)).clamp(0.0, 1.0);
            let depth = self.snow[index] + (snowfall * sky * settle - melt) * step;
            self.snow[index] = depth.max(0.0);

            // Snowfall fills tracks back in; nothing else does.
            self.track[index] = (self.track[index] - refill * step).max(0.0);
        }
    }

    /// Presses a track into the grid: every cell within `radius` metres of `position` takes at
    /// least `depth` (0 to 1) at the centre, fading to nothing at the edge.
    ///
    /// Called by 21g for character controllers and dynamic bodies; a game may call it for
    /// anything that should leave a mark.
    pub fn stamp_track(&mut self, position: Vec3, radius: f32, depth: f32) {
        let depth = depth.clamp(0.0, 1.0);
        let radius = radius.max(self.cell_size / 2.0);
        if depth <= 0.0 {
            return;
        }
        let [origin_x, origin_z] = self.origin();
        let cell = |p: f32, origin: f32| ((p - origin) / self.cell_size).floor() as i32;
        let reach = (radius / self.cell_size).ceil() as i32;
        let (cx, cz) = (cell(position.x, origin_x), cell(position.z, origin_z));
        for z in (cz - reach)..=(cz + reach) {
            for x in (cx - reach)..=(cx + reach) {
                if x < 0 || z < 0 || x >= self.cells as i32 || z >= self.cells as i32 {
                    continue;
                }
                let (px, pz) = self.cell_centre(x as u32, z as u32);
                let distance = ((px - position.x).powi(2) + (pz - position.z).powi(2)).sqrt();
                if distance > radius {
                    continue;
                }
                let index = (z * self.cells as i32 + x) as usize;
                let pressed = depth * (1.0 - distance / radius);
                self.track[index] = self.track[index].max(pressed);
            }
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
        let resolution = resolution.max(1);
        let extent = extent_m.max(self.cell_size);
        let texel = extent / resolution as f32;
        let origin = [center.x - extent / 2.0, center.z - extent / 2.0];
        let mut rgba = Vec::with_capacity((resolution * resolution) as usize * 4);
        for z in 0..resolution {
            for x in 0..resolution {
                let px = origin[0] + (x as f32 + 0.5) * texel;
                let pz = origin[1] + (z as f32 + 0.5) * texel;
                let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                rgba.push(byte(self.wetness_at(px, pz)));
                rgba.push(byte(self.snow_depth_at(px, pz) / MAX_SNOW_DEPTH));
                rgba.push(byte(self.track_at(px, pz)));
                rgba.push(byte(self.puddle_at(px, pz)));
            }
        }
        SurfaceImage {
            origin,
            cell_size: texel,
            resolution,
            rgba,
        }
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
        }
    }

    /// The maps loaded so far, for the ground probe to sample.
    pub fn maps(&self) -> impl Iterator<Item = &SkyExposure> {
        self.maps.iter().filter_map(|(_, map)| map.as_ref())
    }

    /// Puts a map in directly, for tests and for tools that bake in memory.
    pub fn insert_map(&mut self, file: PathBuf, map: SkyExposure) {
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
        let at = |x: i32, z: i32| plane[(z * self.cells as i32 + x) as usize];
        let top = at(x0, z0) + (at(x1, z0) - at(x0, z0)) * fx;
        let bottom = at(x0, z1) + (at(x1, z1) - at(x0, z1)) * fx;
        top + (bottom - top) * fz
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
    if let Some(grid) = view.resource_mut::<SurfaceGrid>() {
        grid.load_maps(&files);
    }

    view.with_resource_mut::<SurfaceGrid, _>(|grid, view| {
        // Out of the grid for the length of the step, so the probe below can read the maps
        // while the grid itself is being written.
        let maps = std::mem::take(&mut grid.maps);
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
            for (entity, origin) in &terrains {
                let Some(stream) = view.get::<TerrainStream>(*entity) else {
                    continue;
                };
                let query = TerrainQuery::new(*stream.0.layout(), &stream.0);
                if let Some(normal) = query.normal_at(x - origin.x, z - origin.z) {
                    ground.up = normal.y;
                    break;
                }
            }
            ground
        };
        grid.advance(&weather, step, camera, &probe);
        grid.maps = maps;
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

/// Puts a surface grid in the world, seeded from the weather already there.
pub fn insert_surface_grid(world: &mut ackee_ecs::World) {
    let weather = world
        .resource::<Weather>()
        .map(Precipitation::from_weather)
        .unwrap_or_default();
    world.insert_resource(SurfaceGrid::new(&weather, SurfaceSettings::default()));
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
        let mut grid = SurfaceGrid::default();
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
        let mut grid = SurfaceGrid::default();
        for _ in 0..1800 {
            grid.advance(&rain(), STEP, Vec3::ZERO, &open);
        }
        grid.stamp_track(Vec3::ZERO, 4.0, 1.0);
        let image = grid.pack(Vec3::ZERO, 64.0, 32);
        assert_eq!(image.rgba.len(), 32 * 32 * 4);
        assert_eq!(image.cell_size, 2.0);
        assert_eq!(image.origin, [-32.0, -32.0]);
        let middle = ((16 * 32) + 16) * 4;
        assert!(image.rgba[middle] > 240, "wetness {}", image.rgba[middle]);
        assert_eq!(image.rgba[middle + 1], 0);
        assert!(image.rgba[middle + 2] > 0);
        // No baked map, so the puddle channel is empty rather than full: an unbaked game has
        // no hollows, not hollows everywhere.
        assert_eq!(image.rgba[middle + 3], 0);
    }

    #[test]
    fn the_hash_follows_the_state_and_not_the_ground() {
        let mut a = SurfaceGrid::default();
        let mut b = SurfaceGrid::default();
        for _ in 0..120 {
            a.advance(&rain(), STEP, Vec3::ZERO, &open);
            b.advance(&rain(), STEP, Vec3::ZERO, &open);
        }
        assert_eq!(a.hash(), b.hash());
        b.stamp_track(Vec3::ZERO, 2.0, 0.5);
        assert_ne!(a.hash(), b.hash());
    }
}
