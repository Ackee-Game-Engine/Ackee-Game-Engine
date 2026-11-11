//! A camera-centred 3D wind texture (Phase 53d): the wind field sampled on a lattice round the
//! camera, for what the GPU moves every frame -- grass and trees, cloth and hair, particles and
//! precipitation -- to read where each of them is rather than once for the whole frame.
//!
//! **What is in it.** [`WindField::at`] at every lattice point: the weather map's wind where it
//! varies (its volumes, its storms, the gust fronts that travel with the wind), the scene's wind
//! zones, and its wind motors. `w` is the frame's gust, 0 to 1, as the uniform wind has it.
//!
//! **Where.** [`VOLUME_CELLS`] points along X, Y and Z at [`VOLUME_SPACING`] metres, 128 m
//! across and 32 m tall, snapped to whole cells round the camera (a quarter of it below the
//! eye) so it slides under the world rather than swimming. Beyond it the GPU reads the nearest
//! edge, which is the uniform wind's neighbourhood.
//!
//! **When.** Once a fixed tick on the Full tier, when the tick has moved on; a field that is one
//! wind everywhere fills the lattice with that wind without sampling it. The Downlevel tier
//! keeps the uniform wind, per object, as before, and is never given a volume.
//!
//! **Not where nothing has set a wind.** A world with no [`Wind`](crate::simulation::Wind) --
//! no weather, no script, nothing in the scene's environment -- is drawn in the renderer's
//! default wind rather than in still air ([`feed_wind`](crate::terrain_foliage::feed_wind)),
//! and the field knows nothing of that default: its lattice would be still air, which grass and
//! trees read as no sway at all. So such a world is given no volume ([`WindVolume::wanted`])
//! and every reader keeps the frame's one wind, which is the frame it drew before there was a
//! volume. Zones and motors still make one: they are winds the scene asked for.
//!
//! **Determinism.** Nothing the simulation reads comes from here: the CPU's own users (physics,
//! gameplay, the CPU cloth and hair the reports hash) sample [`WindField`] directly. This is a
//! picture of that field for the GPU, as the surface image is of the surface grid.

use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::Renderer;

use crate::wind::WindField;

/// Lattice points along X, Y and Z.
pub const VOLUME_CELLS: [u32; 3] = ackee_render::WIND_VOLUME_CELLS;
/// Metres between lattice points.
pub const VOLUME_SPACING: f32 = ackee_render::WIND_VOLUME_SPACING;
/// Lattice points below the camera's: a quarter of the volume, the rest above, because what
/// sways is on the ground and in the air above it.
pub const BELOW: u32 = 2;

/// The wind on the lattice round one camera position.
#[derive(Debug, Clone, PartialEq)]
pub struct WindVolume {
    /// World position of lattice point (0, 0, 0).
    pub origin: Vec3,
    /// `VOLUME_CELLS` product texels, X fastest, then Z, then Y: the wind in metres a second
    /// and the gust.
    pub texels: Vec<[f32; 4]>,
    /// The fixed tick it was sampled on.
    pub tick: u64,
}

/// Lattice points between the columns [`WindVolume::refresh`] samples the weather map's wind
/// at: 32 m.
pub const BASE_STRIDE: u32 = 8;

impl Default for WindVolume {
    fn default() -> Self {
        Self {
            origin: Vec3::NAN,
            texels: Vec::new(),
            tick: 0,
        }
    }
}

impl WindVolume {
    /// Whether a world is given a volume at all: one where a wind has been set (`wind_set`,
    /// the [`Wind`](crate::simulation::Wind) resource being there, whatever it says), or whose
    /// field has zones or motors in it.
    ///
    /// A world where nothing has set a wind and nothing varies is not: the renderer draws it
    /// in [`WindFrame::default`](ackee_render::WindFrame::default), the wind every scene was
    /// drawn in before there was weather, and a lattice of the field's still air would take
    /// that sway away from its grass and trees.
    pub fn wanted(wind_set: bool, field: &WindField) -> bool {
        wind_set || !field.is_uniform()
    }

    /// The lattice's corner for a camera: whole cells, the camera `BELOW` cells from the bottom
    /// and in the middle across.
    pub fn origin_for(camera: Vec3) -> Vec3 {
        let snap = |v: f32| (v / VOLUME_SPACING).floor() * VOLUME_SPACING;
        Vec3::new(
            snap(camera.x) - VOLUME_SPACING * (VOLUME_CELLS[0] / 2) as f32,
            snap(camera.y) - VOLUME_SPACING * BELOW as f32,
            snap(camera.z) - VOLUME_SPACING * (VOLUME_CELLS[2] / 2) as f32,
        )
    }

    /// Samples `field` on the lattice round `camera`. Rows of the lattice go across the
    /// engine's threads; each texel is its own sample, so the answer is the same on any
    /// number of them.
    pub fn sample(field: &WindField, camera: Vec3, gust: f32, tick: u64) -> Self {
        let origin = Self::origin_for(camera);
        let [nx, ny, nz] = VOLUME_CELLS;
        let count = (nx * ny * nz) as usize;
        let texels = if field.is_uniform() {
            let wind = field.global();
            vec![[wind.x, wind.y, wind.z, gust]; count]
        } else {
            let rows: Vec<u32> = (0..ny * nz).collect();
            ackee_core::tasks::par_chunks(&rows, 8, |_, rows| {
                let mut out = Vec::with_capacity(rows.len() * nx as usize);
                for &row in rows {
                    let (y, z) = (row / nz, row % nz);
                    for x in 0..nx {
                        let point =
                            origin + Vec3::new(x as f32, y as f32, z as f32) * VOLUME_SPACING;
                        let wind = field.at(point);
                        out.push([wind.x, wind.y, wind.z, gust]);
                    }
                }
                out
            })
            .concat()
        };
        Self {
            origin,
            texels,
            tick,
        }
    }

    /// Samples `field` on the lattice round `camera`, the cheap way: what [`WindVolume::sample`]
    /// does, with the weather map's part of the wind -- the expensive part, its volumes, storms
    /// and gust fronts -- sampled only on a coarse grid of columns [`BASE_STRIDE`] lattice points
    /// apart, at the bottom and the top of each, and blended between; the zones and the motors,
    /// where there are any, are added at every point. The map's wind changes over hundreds of
    /// metres, not the thirty-two its coarse grid is apart, so the blend is the field to within
    /// what a gust front does across one cell of it. A tick costs fifty samples of the map
    /// rather than eight thousand.
    pub fn refresh(&mut self, field: &WindField, camera: Vec3, gust: f32, tick: u64) {
        let origin = Self::origin_for(camera);
        let [nx, ny, nz] = VOLUME_CELLS;
        let count = (nx * ny * nz) as usize;
        self.origin = origin;
        self.tick = tick;
        if field.is_uniform() {
            let wind = field.global();
            self.texels.clear();
            self.texels.resize(count, [wind.x, wind.y, wind.z, gust]);
            return;
        }
        // The coarse grid: columns every BASE_STRIDE points along X and Z, the last at the far
        // edge, at the lattice's bottom and top.
        let (gx, gz) = ((nx - 1) / BASE_STRIDE + 1, (nz - 1) / BASE_STRIDE + 1);
        let point = |x: u32, y: u32, z: u32| {
            origin + Vec3::new(x as f32, y as f32, z as f32) * VOLUME_SPACING
        };
        let mut base = Vec::with_capacity((gx * gz * 2) as usize);
        for level in [0, ny - 1] {
            for j in 0..gz {
                for i in 0..gx {
                    base.push(field.base_at(point(i * BASE_STRIDE, level, j * BASE_STRIDE)));
                }
            }
        }
        let coarse = |level: usize, x: u32, z: u32| {
            let (u, v) = (x as f32 / BASE_STRIDE as f32, z as f32 / BASE_STRIDE as f32);
            let (i0, j0) = (
                (u.floor() as u32).min(gx - 2),
                (v.floor() as u32).min(gz - 2),
            );
            let (fu, fv) = (u - i0 as f32, v - j0 as f32);
            let at = |i: u32, j: u32| base[level * (gx * gz) as usize + (j * gx + i) as usize];
            let near = at(i0, j0).lerp(at(i0 + 1, j0), fu);
            let far = at(i0, j0 + 1).lerp(at(i0 + 1, j0 + 1), fu);
            near.lerp(far, fv)
        };
        // Zones and motors only where one reaches: everywhere else the point is its base. A
        // column is tested against them once, top to bottom, before any of its points is.
        let bounds = field.local_bounds();
        self.texels.clear();
        self.texels.resize(count, [0.0, 0.0, 0.0, gust]);
        let (bottom, top) = (point(0, 0, 0).y, point(0, ny - 1, 0).y);
        for z in 0..nz {
            for x in 0..nx {
                let (low, high) = (coarse(0, x, z), coarse(1, x, z));
                let column = point(x, 0, z);
                let touched: Vec<&(Vec3, Vec3)> = bounds
                    .iter()
                    .filter(|(lo, hi)| {
                        column.x >= lo.x
                            && column.x <= hi.x
                            && column.z >= lo.z
                            && column.z <= hi.z
                            && top >= lo.y
                            && bottom <= hi.y
                    })
                    .collect();
                for y in 0..ny {
                    let under = low.lerp(high, y as f32 / (ny - 1) as f32);
                    let at = point(x, y, z);
                    let reached = touched.iter().any(|(lo, hi)| at.y >= lo.y && at.y <= hi.y);
                    let wind = if reached {
                        field.at_over(at, under)
                    } else {
                        under
                    };
                    self.texels[((y * nz + z) * nx + x) as usize] = [wind.x, wind.y, wind.z, gust];
                }
            }
        }
    }

    /// The wind at a world point, trilinear between lattice points and the nearest edge outside.
    pub fn at(&self, point: Vec3) -> Vec3 {
        let [nx, ny, nz] = VOLUME_CELLS.map(|n| n as i32);
        let local = (point - self.origin) / VOLUME_SPACING;
        let clamp = |v: f32, n: i32| v.clamp(0.0, (n - 1) as f32);
        let (u, v, w) = (clamp(local.x, nx), clamp(local.y, ny), clamp(local.z, nz));
        let (x0, y0, z0) = (u.floor() as i32, v.floor() as i32, w.floor() as i32);
        let (x1, y1, z1) = (
            (x0 + 1).min(nx - 1),
            (y0 + 1).min(ny - 1),
            (z0 + 1).min(nz - 1),
        );
        let (fx, fy, fz) = (u - x0 as f32, v - y0 as f32, w - z0 as f32);
        let texel = |x: i32, y: i32, z: i32| {
            let t = self.texels[((y * nz + z) * nx + x) as usize];
            Vec3::new(t[0], t[1], t[2])
        };
        let lerp = |a: Vec3, b: Vec3, t: f32| a + (b - a) * t;
        let bottom = lerp(
            lerp(texel(x0, y0, z0), texel(x1, y0, z0), fx),
            lerp(texel(x0, y0, z1), texel(x1, y0, z1), fx),
            fz,
        );
        let top = lerp(
            lerp(texel(x0, y1, z0), texel(x1, y1, z0), fx),
            lerp(texel(x0, y1, z1), texel(x1, y1, z1), fx),
            fz,
        );
        lerp(bottom, top, fy)
    }
}

/// Builds the volume round the camera and gives it to the renderer, on the Full tier, once a
/// fixed tick; on the Downlevel tier, or with no renderer, it takes nothing away. A world where
/// nothing has set a wind is given none, and loses the one it had ([`WindVolume::wanted`]).
pub fn feed_wind_volume(world: &mut World) {
    let full = world
        .resource::<Renderer>()
        .is_some_and(|r| r.info().tier == ackee_render::Tier::Full);
    if !full {
        return;
    }
    ackee_core::profile_scope!("wind volume");
    let wind_set = world.resource::<crate::simulation::Wind>().is_some();
    let wanted = match world.resource::<WindField>() {
        Some(field) => WindVolume::wanted(wind_set, field),
        None => WindVolume::wanted(wind_set, &WindField::from_world(world)),
    };
    if !wanted {
        world.remove_resource::<WindVolume>();
        if let Some(renderer) = world.resource_mut::<Renderer>() {
            renderer.set_wind_volume(None);
        }
        return;
    }
    let tick = world
        .resource::<ackee_core::FixedTime>()
        .map_or(0, ackee_core::FixedTime::tick);
    if world
        .resource::<WindVolume>()
        .is_some_and(|volume| volume.tick == tick && tick != 0)
    {
        return;
    }
    let camera = world
        .query_ref::<(&ackee_scene::Transform, &ackee_render::Camera)>()
        .find(|(_, camera)| camera.active)
        .map_or(Vec3::ZERO, |(t, _)| t.translation);
    let gust = world
        .resource::<crate::weather::Weather>()
        .map_or(0.0, |weather| {
            let steady = weather.wind_speed();
            if steady > 1e-3 {
                (weather.gust() / steady).clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
    let mut volume = world.remove_resource::<WindVolume>().unwrap_or_default();
    match world.resource::<WindField>() {
        Some(field) => volume.refresh(field, camera, gust, tick),
        None => volume.refresh(&crate::wind::field(world), camera, gust, tick),
    }
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        renderer.set_wind_volume(Some(ackee_render::WindVolumeFrame {
            origin: volume.origin,
            texels: &volume.texels,
            version: tick,
        }));
    }
    world.insert_resource(volume);
}
