//! The runtime terraforming sample (ABI 1.55) in Rust: a city builder's road over hills.
//!
//! `RoadWorks` lays a road along a curve across the island, the way a city builder does when
//! the player draws one:
//!
//! 1. It samples the ground along the curve ([`Context::terrain_height_at`]) and works out a
//!    road profile that follows it but never climbs steeper than [`MAX_GRADE`]
//!    ([`grade_limited`]), so the road cuts into the hills and fills the dips.
//! 2. It levels that profile into the ground ([`Context::terrain_flatten_path`]): the road's
//!    width takes the profile's height, the shoulders ease back to the hillside, and trees and
//!    grass on it are cleared.
//! 3. It paints the verges dirt ([`Context::terrain_paint`]) and lays the asphalt on top as a
//!    runtime mesh (ABI 1.54).
//! 4. It flattens a building plot beside the road ([`Sculpt::flatten`]) and stands a block on
//!    it, and later raises a mound across the way ([`Sculpt::raise`]), a frame at a time.

use ackee::prelude::*;

/// The steepest the road climbs: 8 metres a hundred.
pub const MAX_GRADE: f32 = 0.08;
/// Points sampled along the road.
const SAMPLES: usize = 96;

/// Lays the road, the plot and the mound.
#[derive(Component, Debug)]
pub struct RoadWorks {
    /// The road's asphalt width, in metres.
    #[property]
    width: f32,
    /// How far either side the ground eases back to the hillside, in metres.
    #[property]
    shoulder: f32,
    /// Seconds after the road before the mound starts to rise.
    #[property]
    mound_after: f32,
    stage: Stage,
    since: f32,
    profile: Vec<Vec3>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Stage {
    /// Waiting for the ground under the whole road to stream in.
    #[default]
    Waiting,
    /// The road and plot are made; the mound is to come.
    Built,
    /// The mound is rising, a little each frame.
    Raising(u32),
    Done,
}

impl Default for RoadWorks {
    fn default() -> Self {
        Self {
            width: 8.0,
            shoulder: 14.0,
            mound_after: 1.0,
            stage: Stage::Waiting,
            since: 0.0,
            profile: Vec::new(),
        }
    }
}

/// The road's centre line on the ground plane, `t` from 0 to 1: a curve over the island's
/// hills behind the beach.
pub fn road_curve(t: f32) -> Vec3 {
    let p0 = Vec3::new(-300.0, 0.0, 300.0);
    let p1 = Vec3::new(0.0, 0.0, -20.0);
    let p2 = Vec3::new(300.0, 0.0, 280.0);
    let u = 1.0 - t;
    p0 * (u * u) + p1 * (2.0 * u * t) + p2 * (t * t)
}

/// The heights of a road over `ground` (heights at points `spacing` metres apart): smoothed,
/// then held to `max_grade` both ways, so it climbs no steeper than that and stays as near the
/// ground as it can.
pub fn grade_limited(ground: &[f32], spacing: f32, max_grade: f32) -> Vec<f32> {
    let mut heights = ground.to_vec();
    // Three passes of a five-point mean take the bumps out.
    for _ in 0..3 {
        let before = heights.clone();
        for (i, h) in heights.iter_mut().enumerate() {
            let window = &before[i.saturating_sub(2)..(i + 3).min(before.len())];
            *h = window.iter().sum::<f32>() / window.len() as f32;
        }
    }
    let step = spacing * max_grade;
    // Forward then back: a point can be no more than `step` above or below its neighbour.
    for i in 1..heights.len() {
        let previous = heights[i - 1];
        heights[i] = heights[i].clamp(previous - step, previous + step);
    }
    for i in (0..heights.len().saturating_sub(1)).rev() {
        let next = heights[i + 1];
        heights[i] = heights[i].clamp(next - step, next + step);
    }
    heights
}

/// A flat strip of `width` along `profile`, lifted `lift` above it, as one submesh.
pub fn strip(profile: &[Vec3], width: f32, lift: f32) -> MeshData {
    let mut data = MeshData::default();
    let mut along = 0.0;
    for (i, &point) in profile.iter().enumerate() {
        let forward = match (profile.get(i + 1), i.checked_sub(1).map(|j| profile[j])) {
            (Some(&next), _) => next - point,
            (None, Some(previous)) => point - previous,
            (None, None) => Vec3::X,
        };
        let flat = Vec3::new(forward.x, 0.0, forward.z).normalize_or_zero();
        let right = Vec3::new(-flat.z, 0.0, flat.x);
        if i > 0 {
            along += (point - profile[i - 1]).length();
        }
        let up = [0.0, 1.0, 0.0];
        let centre = point + Vec3::Y * lift;
        data.push_vertex((centre - right * width * 0.5).to_array(), up, [0.0, along]);
        data.push_vertex(
            (centre + right * width * 0.5).to_array(),
            up,
            [width, along],
        );
    }
    for i in 0..profile.len().saturating_sub(1) as u32 {
        let a = 2 * i;
        data.push_triangle(a, a + 1, a + 2);
        data.push_triangle(a + 1, a + 3, a + 2);
    }
    data.end_submesh(0);
    data
}

impl RoadWorks {
    /// Samples the ground and works the road's profile out; `None` until every point has
    /// ground under it.
    fn survey(ctx: &Context<'_>) -> Option<Vec<Vec3>> {
        let points: Vec<Vec3> = (0..SAMPLES)
            .map(|i| road_curve(i as f32 / (SAMPLES - 1) as f32))
            .collect();
        let ground: Vec<f32> = points
            .iter()
            .map(|p| ctx.terrain_height_at(p.x, p.z))
            .collect::<Option<_>>()?;
        let spacing = (points[1] - points[0]).length();
        let heights = grade_limited(&ground, spacing, MAX_GRADE);
        Some(
            points
                .iter()
                .zip(heights)
                .map(|(p, h)| Vec3::new(p.x, h, p.z))
                .collect(),
        )
    }

    fn build(&mut self, ctx: &mut Context<'_>, profile: Vec<Vec3>) {
        if !ctx.terrain_flatten_path(&profile, self.width + 2.0, self.shoulder, TerrainClear::ALL) {
            ctx.log(LogLevel::Warn, "the road missed the terrain");
        }
        for point in &profile {
            ctx.terrain_paint("dirt", *point, self.width * 0.5 + 4.0, 0.6, 0.8);
        }
        // The plot: level ground beside the middle of the road, at the road's height.
        let middle = profile[profile.len() / 2];
        let plot = middle + Vec3::new(0.0, 0.0, -34.0);
        ctx.terrain_sculpt(&Sculpt {
            hardness: 0.7,
            clear: TerrainClear::ALL,
            ..Sculpt::flatten(plot, 18.0, middle.y)
        });
        ctx.terrain_paint("dirt", plot, 15.0, 0.8, 1.0);

        let asphalt = ctx.create_material(&RuntimeMaterial {
            base_color: Color::rgb(0.18, 0.18, 0.2),
            roughness: 0.85,
            ..Default::default()
        });
        let concrete = ctx.create_material(&RuntimeMaterial {
            base_color: Color::rgb(0.78, 0.76, 0.72),
            roughness: 0.7,
            ..Default::default()
        });
        let road = strip(&profile, self.width, 0.06);
        if let (Some(mesh), Some(asphalt)) = (ctx.create_mesh(&road), asphalt) {
            ctx.spawn_mesh(mesh, &[asphalt], &Transform::default(), MeshFlags::COLLIDER);
        }
        // A block on the plot, standing on the levelled ground.
        let block = strip(&[plot - Vec3::Z * 6.0, plot + Vec3::Z * 6.0], 12.0, 0.0);
        if let (Some(mesh), Some(concrete)) = (ctx.create_mesh(&block), concrete) {
            let lifted = Transform::from_xyz(0.0, 0.05, 0.0);
            ctx.spawn_mesh(mesh, &[concrete], &lifted, MeshFlags::NONE);
        }
        self.profile = profile;
    }
}

impl Behaviour for RoadWorks {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !ctx.has_terraforming() || !ctx.has_runtime_meshes() {
            if self.stage == Stage::Waiting {
                ctx.log(LogLevel::Warn, "this host has no terraforming (ABI 1.55)");
                self.stage = Stage::Done;
            }
            return;
        }
        self.since += dt;
        match self.stage {
            Stage::Waiting => {
                if let Some(profile) = Self::survey(ctx) {
                    self.build(ctx, profile);
                    self.stage = Stage::Built;
                    self.since = 0.0;
                }
            }
            Stage::Built if self.since >= self.mound_after => self.stage = Stage::Raising(0),
            Stage::Raising(frame) if frame < 60 => {
                // Across the road from the plot: half a metre a frame for a second.
                let middle = self.profile[self.profile.len() / 2];
                let mound = middle + Vec3::new(0.0, 0.0, 40.0);
                ctx.terrain_sculpt(&Sculpt {
                    hardness: 0.2,
                    clear: TerrainClear::TREES,
                    ..Sculpt::raise(mound, 22.0, 0.25)
                });
                self.stage = Stage::Raising(frame + 1);
            }
            Stage::Raising(_) => self.stage = Stage::Done,
            Stage::Built | Stage::Done => {}
        }
    }
}

ackee::module!("terraform_rust", [RoadWorks]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_road_never_climbs_steeper_than_its_grade() {
        // A hill 30 m high in 100 m, then a 20 m dip.
        let ground: Vec<f32> = (0..60)
            .map(|i| match i {
                0..20 => i as f32 * 1.5,
                20..40 => 30.0 - (i - 20) as f32,
                _ => 10.0,
            })
            .collect();
        let heights = grade_limited(&ground, 5.0, MAX_GRADE);
        for pair in heights.windows(2) {
            assert!(
                (pair[1] - pair[0]).abs() <= 5.0 * MAX_GRADE + 1e-4,
                "{pair:?}"
            );
        }
        // It cut the hilltop.
        assert!(heights[20] < 30.0 - 5.0);
    }

    #[test]
    fn the_strip_has_two_vertices_a_point_and_faces_up() {
        let profile = [
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(10.0, 1.5, 0.0),
            Vec3::new(20.0, 2.0, 5.0),
        ];
        let data = strip(&profile, 8.0, 0.0);
        assert_eq!(data.positions.len(), 6);
        assert_eq!(data.indices.len(), 12);
        let p = |i: u32| Vec3::from_array(data.positions[i as usize]);
        for tri in data.indices.chunks(3) {
            let normal = (p(tri[1]) - p(tri[0])).cross(p(tri[2]) - p(tri[0]));
            assert!(normal.y > 0.0, "a triangle faces down: {tri:?}");
        }
    }
}
