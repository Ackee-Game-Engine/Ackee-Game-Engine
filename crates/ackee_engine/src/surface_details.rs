//! Surfaces that change (Phase 53f): what the surface grid does beyond wetting, puddling and
//! snowing over the ground, where a scene's weather section asks for it with `surfaces`.
//!
//! - **Mud.** A grounded character or a resting body presses a rut into wet ground that has no
//!   snow on it, as it presses a track into snow; rain smooths a rut back out over
//!   `mud_smoothing_seconds` of full rain, and drying does not, so a path walked in the rain
//!   is still there when it has dried.
//! - **Snow on meshes.** Snow settles on whatever is topmost under the open sky -- a roof, the
//!   top of a wall, a crate -- not only on the ground. Each cell keeps the snow open sky would
//!   have gathered (`open`) and the height of the topmost static surface over it (`top`, cast
//!   down through the physics world); the shading puts the open-sky snow on up-facing faces at
//!   that height and the ground's own (which the sky exposure has already sheltered) below it.
//! - **Drifts.** Falling snow is carried by the wind into the lee of whatever stands above the
//!   ground (`top` above the cell's ground height) and off open ground in front of it: each
//!   cell's snowfall is scaled by how far into an obstacle's lee it lies, up to `drift_reach`
//!   times the obstacle's height downwind.
//! - **Deep snow.** A heightfield of the snow's surface at a quarter of a metre around the
//!   camera, [`DeepSnow`], which a plough -- a character, a body -- cuts a trench through,
//!   packing what is left under it and piling what it pushed aside beside it. Snowfall fills
//!   the trench back in.
//!
//! **Bit for bit where none of it is on.** Every plane here is empty, and every pass skipped,
//! without the section; the hash takes a plane only while its feature is on. The main loop of
//! [`crate::surface::SurfaceGrid`] is untouched by any of it: these are passes of their own
//! after it, so the per-cell rates, the in-place shift and the parallel pack cost what they
//! cost before (ADR 0090, *Surfaces that change*).

use ackee_core::math::Vec3;
use ackee_scene::weather_map::{DeepSnowDesc, SurfaceFeaturesDesc};

use crate::surface::{MAX_SNOW_DEPTH, shift_plane};

/// Metres of a full rut: what a full mud value lowers the terrain by and tilts a mesh by.
pub const MUD_DEPTH: f32 = 0.08;
/// How wet ground has to be before it takes a rut at all, and how wet it is when it takes a
/// full one.
pub const MUD_WET_FROM: f32 = 0.35;
pub const MUD_WET_FULL: f32 = 0.85;
/// The least height above the ground that counts as an obstacle for drifting, metres.
pub const DRIFT_MIN_OBSTACLE: f32 = 0.5;
/// Cells upwind a drift looks for an obstacle in.
pub const DRIFT_SEARCH_CELLS: i32 = 12;
/// How much more snow a cell full in an obstacle's lee gathers in a full wind, and how much
/// less open ground does.
pub const DRIFT_GAIN: f32 = 2.0;
pub const DRIFT_SCOUR: f32 = 0.3;
/// The wind, metres a second, at which drifting is at its full strength.
pub const DRIFT_FULL_WIND: f32 = 8.0;
/// How far above the cell the top of the world is looked for from, and how far down.
pub const TOP_PROBE_ABOVE: f32 = 80.0;
pub const TOP_PROBE_REACH: f32 = 200.0;
/// Rays cast a tick for cells the window has just taken in; the rest wait for the next tick.
pub const TOP_RAYS_PER_TICK: usize = 2048;
/// Cells along a side of the deep-snow heightfield, and metres a cell: 64 m round the camera.
pub const DEEP_CELLS: u32 = 256;
pub const DEEP_CELL_SIZE: f32 = 0.25;
/// What the deep-snow layer of the surface image is quoted against: a byte of 255 is this
/// many metres of snow above the ground.
pub const DEEP_PACK_MAX: f32 = 2.0;
/// Metres at the edge of the deep-snow window over which its height fades to the plain cover,
/// so the terrain does not step where the window ends.
pub const DEEP_EDGE_FADE: f32 = 8.0;
/// How deep snow has to be before a plough cuts it, metres: below this it is a track.
pub const DEEP_FROM: f32 = 0.15;

/// The snow and the ground's height under a deep-snow cell, as the coarse grid has them: what
/// a plough needs to know.
pub type CoarseSample<'a> = &'a dyn Fn(f32, f32) -> (f32, Option<f32>);

/// The extra planes of the surface grid, beside its own and the same size, shifted with them.
#[derive(Debug, Clone)]
pub struct Details {
    pub features: SurfaceFeaturesDesc,
    /// Rut depth, 0 to 1 of [`MUD_DEPTH`]. Empty without mud.
    pub mud: Vec<f32>,
    /// Snow depth on open-sky faces, metres. Empty without mesh snow.
    pub open: Vec<f32>,
    /// The height of the topmost static surface over each cell; NaN where it has not been
    /// cast yet, -∞ where nothing is there. Empty without mesh snow or drifts.
    pub top: Vec<f32>,
    /// How far each cell is into an obstacle's lee, 0 to 1. Empty without drifts.
    pub lee: Vec<f32>,
    /// Cells taken in since the tops were last cast for them, oldest first.
    pending: Vec<u32>,
    /// The row of tops cast again this tick, so a door opening reaches the grid in time.
    top_row: u32,
    warmed: bool,
    pub deep: Option<DeepSnow>,
}

impl Details {
    /// The planes the features need, every cell at `seed_snow` metres of open snow.
    pub fn new(features: SurfaceFeaturesDesc, cells: u32, seed_snow: f32) -> Self {
        let count = (cells * cells) as usize;
        let plane = |on: bool, fill: f32| if on { vec![fill; count] } else { Vec::new() };
        Self {
            features,
            mud: plane(features.mud, 0.0),
            open: plane(features.mesh_snow, seed_snow),
            top: plane(features.mesh_snow || features.drifts, f32::NAN),
            lee: plane(features.drifts, 0.0),
            pending: Vec::new(),
            top_row: 0,
            warmed: false,
            deep: features.deep_snow.map(DeepSnow::new),
        }
    }

    /// Whether the tops are cast at all.
    pub fn casts_tops(&self) -> bool {
        !self.top.is_empty()
    }

    /// Moves every plane with the grid's own by `shift` cells.
    pub fn shift(&mut self, cells: i32, shift: [i32; 2], seed_snow: f32) {
        if !self.mud.is_empty() {
            shift_plane(&mut self.mud, cells, shift, 0.0);
        }
        if !self.open.is_empty() {
            shift_plane(&mut self.open, cells, shift, seed_snow);
        }
        if !self.lee.is_empty() {
            shift_plane(&mut self.lee, cells, shift, 0.0);
        }
        if self.top.is_empty() {
            return;
        }
        shift_plane(&mut self.top, cells, shift, f32::NAN);
        // What came in is cast for as soon as the rays allow, and what was waiting has moved.
        self.pending.clear();
        for (index, top) in self.top.iter().enumerate() {
            if top.is_nan() {
                self.pending.push(index as u32);
            }
        }
    }

    /// Casts the tops due this tick: every cell the first time, then the cells taken in (up
    /// to [`TOP_RAYS_PER_TICK`]) and one row. `probe(x, z, ground)` answers the topmost static
    /// surface over a point, `None` where there is nothing.
    pub fn cast_tops(
        &mut self,
        cells: u32,
        centre: &dyn Fn(u32) -> (f32, f32),
        ground: &[f32],
        camera_y: f32,
        probe: &dyn Fn(f32, f32, f32) -> Option<f32>,
    ) {
        if self.top.is_empty() {
            return;
        }
        let count = self.top.len();
        let top = &mut self.top;
        let mut cast = |index: usize| {
            let (x, z) = centre(index as u32);
            let from = if ground[index].is_nan() {
                camera_y
            } else {
                ground[index]
            };
            top[index] = probe(x, z, from).unwrap_or(f32::NEG_INFINITY);
        };
        if !self.warmed {
            for index in 0..count {
                cast(index);
            }
            self.warmed = true;
            self.pending.clear();
            return;
        }
        let take = self.pending.len().min(TOP_RAYS_PER_TICK);
        for index in self.pending.drain(..take) {
            cast(index as usize);
        }
        let row = self.top_row % cells;
        self.top_row = (row + 1) % cells;
        for x in 0..cells {
            cast((row * cells + x) as usize);
        }
    }

    /// Works out the lee of one band of rows from the tops, for wind blowing along `wind`
    /// (unit, X and Z). `cell` is metres a cell.
    pub fn lee_rows(
        &mut self,
        cells: u32,
        first: u32,
        rows: u32,
        cell: f32,
        ground: &[f32],
        wind: [f32; 2],
    ) {
        if self.lee.is_empty() {
            return;
        }
        let n = cells as i32;
        let reach = self.features.drift_reach.max(0.0);
        let calm = wind[0] == 0.0 && wind[1] == 0.0;
        for z in first..(first + rows).min(cells) {
            for x in 0..cells {
                let index = (z * cells + x) as usize;
                if calm {
                    self.lee[index] = 0.0;
                    continue;
                }
                let here = ground[index];
                let mut lee = 0.0f32;
                for k in 1..=DRIFT_SEARCH_CELLS {
                    // Upwind is where the wind comes from.
                    let ux = x as i32 - (wind[0] * k as f32).round() as i32;
                    let uz = z as i32 - (wind[1] * k as f32).round() as i32;
                    if !(0..n).contains(&ux) || !(0..n).contains(&uz) {
                        break;
                    }
                    let j = (uz * n + ux) as usize;
                    let base = if ground[j].is_nan() { here } else { ground[j] };
                    let height = self.top[j] - base;
                    if !height.is_finite() || height < DRIFT_MIN_OBSTACLE {
                        continue;
                    }
                    let distance = k as f32 * cell;
                    lee = lee.max((1.0 - distance / (reach * height).max(1e-3)).clamp(0.0, 1.0));
                }
                // A cell that is itself under the obstacle (its top well above its ground) is
                // the wall, not its lee.
                let own = self.top[index] - here;
                if own.is_finite() && own >= DRIFT_MIN_OBSTACLE {
                    lee = 0.0;
                }
                self.lee[index] = lee;
            }
        }
    }

    /// One fixed step of the planes that move on their own: ruts smoothed by the rain, open-sky
    /// snow gathered and melted, and the drift's share of the ground's snowfall. `rates(i)`
    /// is cell `i`'s (rain, snowfall in metres a second, melt in metres a second); `settle(i)`
    /// is how much of the snowfall the ground's slope holds there and `sky(i)` its exposure.
    #[allow(clippy::too_many_arguments)]
    pub fn integrate(
        &mut self,
        step: f32,
        wind: f32,
        rates: &dyn Fn(usize) -> (f32, f32, f32),
        settle: &[f32],
        sky: &[f32],
        water: &[f32],
        snow: &mut [f32],
    ) {
        if !self.mud.is_empty() {
            let smoothing = 1.0 / self.features.mud_smoothing_seconds.max(1e-3);
            for (index, (mud, water)) in self.mud.iter_mut().zip(water).enumerate() {
                let (rain, _, _) = rates(index);
                if *mud > 0.0 {
                    *mud = (*mud - rain * smoothing * step).max(0.0);
                }
                if *water >= 1.0 {
                    *mud = 0.0;
                }
            }
        }
        if !self.open.is_empty() {
            for (index, (open, water)) in self.open.iter_mut().zip(water).enumerate() {
                let (_, snowfall, melt) = rates(index);
                let depth = *open + (snowfall - melt) * step;
                *open = if *water >= 1.0 { 0.0 } else { depth.max(0.0) };
            }
        }
        if !self.lee.is_empty() {
            let strength = (wind / DRIFT_FULL_WIND).clamp(0.0, 1.0);
            if strength > 0.0 {
                for index in 0..self.lee.len() {
                    if water[index] >= 1.0 {
                        continue;
                    }
                    let (_, snowfall, _) = rates(index);
                    if snowfall <= 0.0 {
                        continue;
                    }
                    let lee = self.lee[index];
                    let share = DRIFT_GAIN * lee - DRIFT_SCOUR * (1.0 - lee);
                    let extra = snowfall * sky[index] * settle[index] * share * strength * step;
                    snow[index] = (snow[index] + extra).max(0.0);
                }
            }
        }
    }

    /// Bytes for the hash: every plane whose feature is on, and the deep snow's.
    pub fn hash_into(&self, bytes: &mut Vec<u8>) {
        for plane in [&self.mud, &self.open, &self.lee] {
            for value in plane {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        if let Some(deep) = &self.deep {
            deep.hash_into(bytes);
        }
    }

    /// Presses a rut into wet ground at cell `index` with share `pressed` (0 to 1 of a full
    /// rut at the stamp's centre), scaled by how wet it is and how little snow lies on it.
    pub fn press_mud(&mut self, index: usize, pressed: f32, wetness: f32, snow: f32) {
        if self.mud.is_empty() {
            return;
        }
        let wet = ((wetness - MUD_WET_FROM) / (MUD_WET_FULL - MUD_WET_FROM)).clamp(0.0, 1.0);
        let bare = 1.0 - (snow / MAX_SNOW_DEPTH * 4.0).clamp(0.0, 1.0);
        let rut = pressed * wet * bare;
        if rut > self.mud[index] {
            self.mud[index] = rut;
        }
    }
}

/// A heightfield of deep snow around the camera (Phase 53f): what has been ploughed out of the
/// snow the coarse grid says lies there, and what has been piled up beside the trench, a
/// quarter of a metre a cell. The surface of the snow at a point is the coarse depth less the
/// plough plus the berm, never below the packed floor and never above `max_depth`.
#[derive(Debug, Clone)]
pub struct DeepSnow {
    pub desc: DeepSnowDesc,
    /// The integer cell of cell (0, 0).
    base: [i32; 2],
    /// Metres taken out, per cell.
    plough: Vec<f32>,
    /// Metres piled up, per cell.
    berm: Vec<f32>,
    /// Whether anything has been ploughed since the window last moved off it: an untouched
    /// field costs nothing a tick.
    touched: bool,
}

impl DeepSnow {
    pub fn new(desc: DeepSnowDesc) -> Self {
        let count = (DEEP_CELLS * DEEP_CELLS) as usize;
        let half = DEEP_CELLS as i32 / 2;
        Self {
            desc,
            base: [-half, -half],
            plough: vec![0.0; count],
            berm: vec![0.0; count],
            touched: false,
        }
    }

    /// World X and Z of the window's (−X, −Z) corner.
    pub fn origin(&self) -> [f32; 2] {
        [
            self.base[0] as f32 * DEEP_CELL_SIZE,
            self.base[1] as f32 * DEEP_CELL_SIZE,
        ]
    }

    /// Moves the window onto the camera by whole cells, keeping the overlap.
    pub fn follow(&mut self, camera: Vec3) {
        let half = DEEP_CELLS as i32 / 2;
        let wanted = [
            (camera.x / DEEP_CELL_SIZE).floor() as i32 - half,
            (camera.z / DEEP_CELL_SIZE).floor() as i32 - half,
        ];
        let shift = [wanted[0] - self.base[0], wanted[1] - self.base[1]];
        if shift == [0, 0] {
            return;
        }
        let cells = DEEP_CELLS as i32;
        if self.touched {
            shift_plane(&mut self.plough, cells, shift, 0.0);
            shift_plane(&mut self.berm, cells, shift, 0.0);
            self.touched =
                self.plough.iter().any(|v| *v != 0.0) || self.berm.iter().any(|v| *v != 0.0);
        }
        self.base = wanted;
    }

    /// Snowfall fills the trench and buries the berm's edge alike: both relax by `snowfall`
    /// metres a second.
    pub fn refill(&mut self, snowfall: f32, step: f32) {
        if !self.touched || snowfall <= 0.0 {
            return;
        }
        let fill = snowfall * step;
        for value in self.plough.iter_mut() {
            *value = (*value - fill).max(0.0);
        }
    }

    fn cell_of(&self, x: f32, z: f32) -> (i32, i32) {
        let [ox, oz] = self.origin();
        (
            ((x - ox) / DEEP_CELL_SIZE).floor() as i32,
            ((z - oz) / DEEP_CELL_SIZE).floor() as i32,
        )
    }

    fn centre(&self, x: i32, z: i32) -> (f32, f32) {
        let [ox, oz] = self.origin();
        (
            ox + (x as f32 + 0.5) * DEEP_CELL_SIZE,
            oz + (z as f32 + 0.5) * DEEP_CELL_SIZE,
        )
    }

    /// The snow's surface above the ground at cell `(x, z)` given `coarse` metres of cover.
    fn height(&self, index: usize, coarse: f32) -> f32 {
        let cover = coarse.min(self.desc.max_depth);
        let floor = cover * self.desc.packed;
        (cover - self.plough[index]).max(floor.min(cover)) + self.berm[index]
    }

    /// Ploughs from `from` to `to` with a blade `radius` metres wide on either side: every cell
    /// within it is cut down to the packed floor, and `berm` of what came out piles up in a
    /// ring a radius wide beside the cut. `coarse(x, z)` is the coarse grid's snow depth there.
    pub fn plough(&mut self, from: Vec3, to: Vec3, radius: f32, coarse: CoarseSample<'_>) {
        let radius = radius.max(DEEP_CELL_SIZE);
        let reach = ((radius * 2.0) / DEEP_CELL_SIZE).ceil() as i32 + 1;
        let (ax, az) = (from.x, from.z);
        let (dx, dz) = (to.x - from.x, to.z - from.z);
        let length2 = dx * dx + dz * dz;
        let distance_to = |px: f32, pz: f32| {
            let t = if length2 > 1e-8 {
                (((px - ax) * dx + (pz - az) * dz) / length2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (qx, qz) = (ax + dx * t, az + dz * t);
            ((px - qx).powi(2) + (pz - qz).powi(2)).sqrt()
        };
        let (c0x, c0z) = self.cell_of(ax.min(to.x), az.min(to.z));
        let (c1x, c1z) = self.cell_of(ax.max(to.x), az.max(to.z));
        let n = DEEP_CELLS as i32;
        let mut moved = 0.0f32;
        let mut ring: Vec<(usize, f32)> = Vec::new();
        for z in (c0z - reach)..=(c1z + reach) {
            for x in (c0x - reach)..=(c1x + reach) {
                if !(0..n).contains(&x) || !(0..n).contains(&z) {
                    continue;
                }
                let index = (z * n + x) as usize;
                let (px, pz) = self.centre(x, z);
                let distance = distance_to(px, pz);
                let (cover, _) = coarse(px, pz);
                if cover < DEEP_FROM {
                    continue;
                }
                if distance <= radius {
                    let before = self.height(index, cover);
                    let cover = cover.min(self.desc.max_depth);
                    let floor = cover * self.desc.packed;
                    // Down to the packed floor, the berm that was here pushed aside too.
                    let cut = (cover - floor).max(0.0);
                    self.plough[index] = self.plough[index].max(cut);
                    self.berm[index] = 0.0;
                    let after = self.height(index, cover);
                    moved += (before - after).max(0.0);
                } else if distance <= radius * 2.0 && self.plough[index] == 0.0 {
                    // Weighted towards the cut's edge, and never back into a trench already
                    // cut: a path walked on is not filled by its own next step.
                    let weight = 1.0 - (distance - radius) / radius;
                    ring.push((index, weight));
                }
            }
        }
        self.touched = true;
        let total: f32 = ring.iter().map(|(_, w)| w).sum();
        if total > 0.0 && moved > 0.0 {
            let piled = moved * self.desc.berm.clamp(0.0, 1.0);
            for (index, weight) in ring {
                let add = piled * weight / total;
                self.berm[index] = (self.berm[index] + add).min(self.desc.max_depth);
            }
        }
    }

    /// The snow's surface above the ground at a world point, metres, from the cell under it.
    pub fn surface_at(&self, x: f32, z: f32, coarse: CoarseSample<'_>) -> f32 {
        let (cx, cz) = self.cell_of(x, z);
        let n = DEEP_CELLS as i32;
        let (cover, _) = coarse(x, z);
        if !(0..n).contains(&cx) || !(0..n).contains(&cz) {
            return cover.min(self.desc.max_depth);
        }
        self.height((cz * n + cx) as usize, cover)
    }

    /// How hard the snow at a point holds back something wading through it, 0 to the desc's
    /// `resistance`: none below [`DEEP_FROM`], all of it at `max_depth`.
    pub fn resistance_at(&self, x: f32, z: f32, coarse: CoarseSample<'_>) -> f32 {
        let depth = self.surface_at(x, z, coarse);
        let t = ((depth - DEEP_FROM) / (self.desc.max_depth - DEEP_FROM).max(1e-3)).clamp(0.0, 1.0);
        t * self.desc.resistance
    }

    /// The deep-snow layer of the surface image: `resolution²` RGBA texels over a square
    /// `resolution * DEEP_CELL_SIZE` metres across whose (−X, −Z) corner is `origin`, R the
    /// snow's surface above the ground over [`DEEP_PACK_MAX`], faded to the plain cover over
    /// the last [`DEEP_EDGE_FADE`] metres of it.
    pub fn pack(&self, origin: [f32; 2], resolution: u32, coarse: CoarseSample<'_>) -> Vec<u8> {
        let mut rgba = vec![0u8; (resolution * resolution * 4) as usize];
        let extent = resolution as f32 * DEEP_CELL_SIZE;
        for z in 0..resolution {
            for x in 0..resolution {
                let px = origin[0] + (x as f32 + 0.5) * DEEP_CELL_SIZE;
                let pz = origin[1] + (z as f32 + 0.5) * DEEP_CELL_SIZE;
                let (cover, _) = coarse(px, pz);
                if cover < DEEP_FROM {
                    continue;
                }
                let edge = (x as f32 + 0.5)
                    .min(resolution as f32 - x as f32 - 0.5)
                    .min(z as f32 + 0.5)
                    .min(resolution as f32 - z as f32 - 0.5)
                    * DEEP_CELL_SIZE;
                let fade = (edge / DEEP_EDGE_FADE.min(extent / 2.0)).clamp(0.0, 1.0);
                let height = self.surface_at(px, pz, coarse);
                // What the terrain is raised by: the deep surface, faded at the window's edge
                // to nothing (the plain cover is drawn as a colour, not a height).
                let raised = height * fade;
                let byte = (raised / DEEP_PACK_MAX).clamp(0.0, 1.0) * 255.0;
                rgba[((z * resolution + x) * 4) as usize] = byte.round() as u8;
            }
        }
        rgba
    }

    fn hash_into(&self, bytes: &mut Vec<u8>) {
        bytes.extend_from_slice(&self.base[0].to_le_bytes());
        bytes.extend_from_slice(&self.base[1].to_le_bytes());
        for plane in [&self.plough, &self.berm] {
            for value in plane {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
    }

    /// The trench and the berm, for a save: every cell where either is not zero, as runs.
    pub fn to_save(&self) -> ackee_scene::weather_map::DeepSnowSaveDesc {
        let mut runs = Vec::new();
        let mut index = 0usize;
        let count = self.plough.len();
        while index < count {
            if self.plough[index] == 0.0 && self.berm[index] == 0.0 {
                index += 1;
                continue;
            }
            let start = index;
            let mut values = Vec::new();
            while index < count && (self.plough[index] != 0.0 || self.berm[index] != 0.0) {
                values.push([self.plough[index], self.berm[index]]);
                index += 1;
            }
            runs.push((start as u32, values));
        }
        ackee_scene::weather_map::DeepSnowSaveDesc {
            base: self.base,
            runs,
        }
    }

    /// Puts back what [`DeepSnow::to_save`] wrote.
    pub fn restore(&mut self, save: &ackee_scene::weather_map::DeepSnowSaveDesc) {
        self.base = save.base;
        self.plough.fill(0.0);
        self.berm.fill(0.0);
        for (start, values) in &save.runs {
            for (offset, [plough, berm]) in values.iter().enumerate() {
                let index = *start as usize + offset;
                if index < self.plough.len() && plough.is_finite() && berm.is_finite() {
                    self.plough[index] = plough.max(0.0);
                    self.berm[index] = berm.max(0.0);
                }
            }
        }
        self.touched = !save.runs.is_empty();
    }
}
