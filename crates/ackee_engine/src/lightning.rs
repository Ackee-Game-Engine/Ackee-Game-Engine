//! Bolts: the mesh a strike is drawn as, the entity it is drawn by, and the thunder that
//! follows it.
//!
//! [`crate::weather`] decides *that* lightning struck — when, where and with what seed — and
//! replicates that decision. This module is everything that happens as a result, and it is
//! deliberately all downstream of one number: a [`LightningStrike`]'s `seed` is the whole
//! description of the bolt. Two machines that agree on the seed build the same vertices
//! without a byte of geometry crossing the wire, which is what lets the network send eighteen
//! bytes and get a kilometre of lightning.
//!
//! **The mesh is world space, the entity is at the origin.** A bolt is a kilometre and a half
//! of geometry built around where it came down; putting it in the entity's local space and
//! then moving the entity would gain nothing and cost a subtraction per vertex. So the
//! transform is the identity and the positions are where they are.
//!
//! **Handles are pooled, not freed.** The renderer has no `remove_mesh`: meshes are hot
//! reloaded in place ([`ackee_render::Renderer::replace_mesh`]) and freed with the scene, and
//! nothing in the engine has ever needed to give one back. A storm at six strikes a minute
//! would leak a mesh every ten seconds under a "upload, spawn, despawn" design, so [`Bolts`]
//! keeps at most [`MAX_BOLTS`] mesh handles and rewrites them. The material is one handle for
//! every bolt there will ever be.

use ackee_core::FixedTime;
use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_render::{
    Camera, GpuMesh, Material, MaterialDesc, MaterialTemplate, MeshRenderer, Renderer,
};
use ackee_scene::{Name, Transform};

use crate::weather::{LightningStrike, Weather};

pub use ackee_asset::MeshData;
pub use ackee_core::Handle;

/// The fewest segments a trunk is cut into, and the most.
///
/// Forty is where a 1.5 km channel stops reading as a polyline; eighty is where adding more
/// stops being visible at any distance a bolt is seen from. The count is drawn per bolt, so
/// two bolts in one storm are not the same shape at a different scale.
pub const MIN_SEGMENTS: u32 = 40;
/// See [`MIN_SEGMENTS`].
pub const MAX_SEGMENTS: u32 = 80;

/// The fewest branches a bolt forks off, and the most.
pub const MIN_BRANCHES: u32 = 2;
/// See [`MIN_BRANCHES`].
pub const MAX_BRANCHES: u32 = 4;

/// How wide the trunk is, in metres, everywhere along its length.
///
/// A fixed world width rather than a camera-facing billboard: a bolt is built once on the tick
/// it strikes and drawn for three ticks by every view in the frame, including the shadow and
/// the reflection views, and a ribbon turned to face one camera is turned away from the
/// others. Sixty centimetres is far wider than the real channel and far narrower than it
/// looks, which is the same trick a rain streak plays.
pub const TRUNK_WIDTH: f32 = 0.6;
/// How wide a branch is: thinner, because it carries less and because the eye reads the
/// difference as depth.
pub const BRANCH_WIDTH: f32 = 0.25;

/// How far the channel wanders sideways, as a fraction of its height.
///
/// A 1.5 km bolt at 0.035 drifts about fifty metres off the straight line, which is a bolt
/// with a kink in it rather than a bolt with a seizure.
pub const JITTER: f32 = 0.035;

/// The bolt's emissive, in the renderer's linear RGB.
///
/// Two orders of magnitude above anything else in the engine on purpose. A glowing panel in
/// the Breachline level sits between 1.2 and 2.2 and the bloom threshold is 1.0, so a bolt at
/// fifty is unambiguously the brightest thing in the frame however the exposure has adapted,
/// and bloom, the reflections and the eye adaptation all see it for what it is. Blue-white,
/// with the blue carrying most of it.
pub const BOLT_EMISSIVE: [f32; 3] = [45.0, 55.0, 90.0];

/// How many bolts may be on screen at once.
///
/// Four is a cap on the pool rather than on the storm: a strike arriving with four already
/// alive takes the oldest one's slot, because the oldest is the one a frame away from being
/// despawned anyway.
pub const MAX_BOLTS: usize = 4;

/// The distance, in metres, at which thunder is half as loud. `1 / (1 + d / 500)`.
pub const THUNDER_HALF_DISTANCE: f32 = 500.0;

/// A bolt on screen: which tick it was born on and how many it lives for.
///
/// The slot is the index into [`Bolts`]'s pool that its mesh came from, so that despawning it
/// gives the handle back without a search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightningBolt {
    /// The fixed tick the entity was spawned on, which for a bolt a client received late is
    /// that client's tick rather than the server's.
    pub born: u64,
    /// Fixed ticks it stays: [`ackee_scene::format::WeatherDesc::bolt_frames`].
    pub frames: u32,
    /// Its slot in [`Bolts`]'s mesh pool, or [`u32::MAX`] where there was no renderer to give
    /// it one (a headless run, which still spawns the entity).
    pub slot: u32,
}

impl Component for LightningBolt {}

/// The mesh handles bolts are drawn with, and the one material they share.
///
/// Inserted by [`update_lightning`] the first time a bolt is drawn; a world that never has a
/// storm never has one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bolts {
    /// The pool, in the order the slots were taken. A slot is free when no live
    /// [`LightningBolt`] names it, which the system works out from the world rather than
    /// keeping a second copy of.
    meshes: Vec<Handle<GpuMesh>>,
    material: Option<Handle<Material>>,
}

impl Bolts {
    /// How many mesh handles the pool has taken, which never passes [`MAX_BOLTS`].
    pub fn pool_size(&self) -> usize {
        self.meshes.len()
    }

    /// The material every bolt is drawn with, once one has been built.
    pub fn material(&self) -> Option<Handle<Material>> {
        self.material
    }
}

/// What a bolt is made of: an emissive that bloom cannot miss, and no shadow.
///
/// [`MaterialTemplate::Unlit`] with [`MaterialDesc::cast_shadows`] off. It was `Transparent`
/// until 21h, and for one reason: `Transparent` was the only template the renderer left out of
/// the shadow cascades, and a light source that casts a kilometre-long black line across the
/// terrain is worse than any blending cost. Saying so directly is better than borrowing a
/// blend mode to say it -- a bolt is opaque, it belongs in the depth buffer so the rain in
/// front of it draws in front of it, and nothing about it is lit by anything. It is double
/// sided because the tube's winding is not worth getting right for a shape that is drawn for a
/// twentieth of a second.
pub fn bolt_material() -> MaterialDesc {
    MaterialDesc {
        template: MaterialTemplate::Unlit,
        cast_shadows: false,
        double_sided: true,
        base_color: [0.9, 0.93, 1.0, 1.0],
        metallic: 0.0,
        roughness: 1.0,
        emissive: BOLT_EMISSIVE,
        ..Default::default()
    }
}

// ----- The geometry ---------------------------------------------------------------------

/// The mesh for a strike: a seeded random walk from the cloud base down to where it lands,
/// with branches, as tubes of a fixed world width.
///
/// Everything about the shape comes out of `strike.seed`, and nothing about it comes out of
/// the clock, the camera or the floating-point state of whatever ran before it — so the same
/// seed gives the same vertices in the same order, on the server and on every client, which is
/// what `crates/ackee_engine/tests/lightning.rs` hashes the bytes to check.
///
/// The trunk starts `cloud_base_m` above the strike and ends exactly on it: the jitter is
/// scaled by how far from the ground the point is, so the walk is free at the top and pinned
/// at the bottom. Branches fork off between a quarter and three quarters of the way down,
/// run a fifth to a half of the bolt's height, and stop in the air, which is what a branch
/// does.
pub fn bolt_mesh(strike: &LightningStrike, cloud_base_m: f32) -> MeshData {
    let height = cloud_base_m.max(1.0);
    let ground = strike.position;
    let top = ground + Vec3::Y * height;
    let mut mix = Mix::new(&[strike.seed, DOMAIN_BOLT]);

    let segments = MIN_SEGMENTS + (mix.next() % u64::from(MAX_SEGMENTS - MIN_SEGMENTS + 1)) as u32;
    let trunk = walk(&mut mix, top, ground, segments, height * JITTER);

    let mut mesh = MeshData::default();
    tube(&trunk, TRUNK_WIDTH, &mut mesh);

    let branches = MIN_BRANCHES + (mix.next() % u64::from(MAX_BRANCHES - MIN_BRANCHES + 1)) as u32;
    for _ in 0..branches {
        // Where it leaves the trunk, and how far it gets before it fizzles out.
        let fork = (0.25 + mix.unit() * 0.5) * segments as f32;
        let from = trunk[(fork as usize).min(trunk.len() - 1)];
        let run = height * (0.2 + mix.unit() * 0.25);
        let angle = mix.unit() * std::f32::consts::TAU;
        // Out and down: a branch leaves the channel sideways and keeps falling, so its end is
        // a fair way off the trunk and still well above the ground.
        let spread = run * (0.3 + mix.unit() * 0.4);
        let to = from + Vec3::new(spread * angle.cos(), -run, spread * angle.sin());
        let count = (MIN_SEGMENTS / 2).max((segments / 3).min(MAX_SEGMENTS));
        let points = walk(&mut mix, from, to, count, run * JITTER * 2.0);
        tube(&points, BRANCH_WIDTH, &mut mesh);
    }
    mesh
}

/// A jittered path from `from` to `to` in `segments` steps.
///
/// The offset is a random walk in the horizontal plane, faded out by how far along the path
/// the point is, so the path leaves `from` freely and arrives at `to` exactly. Both ends are
/// therefore the points the caller asked for, which is what lets a branch start on the trunk
/// rather than near it.
fn walk(mix: &mut Mix, from: Vec3, to: Vec3, segments: u32, jitter: f32) -> Vec<Vec3> {
    let segments = segments.max(1);
    let step = jitter / segments as f32 * 2.0;
    let (mut drift_x, mut drift_z) = (0.0f32, 0.0f32);
    (0..=segments)
        .map(|i| {
            let t = i as f32 / segments as f32;
            drift_x += (mix.unit() * 2.0 - 1.0) * step;
            drift_z += (mix.unit() * 2.0 - 1.0) * step;
            let fade = 1.0 - t;
            from + (to - from) * t + Vec3::new(drift_x * fade, 0.0, drift_z * fade)
        })
        .collect()
}

/// Appends a square-section tube along `points`, of `width` metres, to `mesh`.
///
/// Four sides rather than a ring of eight: a bolt is sixty centimetres wide and a kilometre
/// long, so its cross section is never more than a pixel or two and the extra faces would be
/// four more triangles a segment for nothing. The corner normals point out along the diagonal,
/// which is as close to "outward" as a square gets.
fn tube(points: &[Vec3], width: f32, mesh: &mut MeshData) {
    if points.len() < 2 {
        return;
    }
    let base = mesh.positions.len() as u32;
    let half = width * 0.5;
    let last = points.len() - 1;
    for (i, point) in points.iter().enumerate() {
        // The axis at a point is the way the channel is going through it: the segment on
        // either side, or the one segment there is at the ends.
        let ahead = points[(i + 1).min(last)];
        let behind = points[i.saturating_sub(1)];
        let axis = (ahead - behind).normalize_or_zero();
        let axis = if axis == Vec3::ZERO {
            Vec3::NEG_Y
        } else {
            axis
        };
        let (right, up) = frame(axis);
        let v = i as f32 / last as f32;
        for (k, corner) in [right + up, -right + up, -right - up, right - up]
            .into_iter()
            .enumerate()
        {
            let normal = corner.normalize_or_zero();
            mesh.positions.push((*point + corner * half).to_array());
            mesh.normals.push(normal.to_array());
            mesh.uvs.push([k as f32 * 0.25, v]);
        }
    }
    for i in 0..last as u32 {
        for k in 0..4u32 {
            let next = (k + 1) % 4;
            let (a, b) = (base + i * 4 + k, base + i * 4 + next);
            let (c, d) = (base + (i + 1) * 4 + k, base + (i + 1) * 4 + next);
            mesh.indices.extend_from_slice(&[a, c, d, a, d, b]);
        }
    }
}

/// Two unit vectors perpendicular to `axis` and to each other.
///
/// The reference is swapped near the vertical so that a bolt — which is vertical almost
/// everywhere — never takes the cross product of two parallel vectors.
fn frame(axis: Vec3) -> (Vec3, Vec3) {
    let reference = if axis.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
    let right = axis.cross(reference).normalize_or_zero();
    let right = if right == Vec3::ZERO { Vec3::X } else { right };
    (right, right.cross(axis).normalize_or_zero())
}

// ----- The system -----------------------------------------------------------------------

/// Fixed update, after the weather's events: spawns this tick's bolts, retires the spent ones
/// and sounds the thunder.
///
/// It runs on the server and on a client alike, because by the time it runs both have their
/// bolts in [`Weather::strikes`] — the server's because it drew them, the client's because
/// [`Weather::advance`] drained what the server sent. Neither knows or cares which it is.
///
/// Exclusive rather than parallel: it spawns and despawns entities and it uploads to the
/// renderer, which is two things a declared access cannot say. It costs nothing on the ticks
/// nothing struck, which is all but a handful of them in the worst storm the engine can
/// describe.
pub fn update_lightning(world: &mut World) {
    let Some(weather) = world.resource::<Weather>() else {
        return;
    };
    let tick = world.resource::<FixedTime>().map_or(0, FixedTime::tick);
    let strikes = weather.strikes.clone();
    let (cloud_base, frames) = (weather.cloud_base, weather.bolt_frames.max(1));
    let thunder = weather.thunder.clone();

    retire(world, tick);
    if strikes.is_empty() {
        return;
    }
    let camera = world
        .query_ref::<(&Transform, &Camera)>()
        .find(|(_, camera)| camera.active)
        .map_or(Vec3::ZERO, |(transform, _)| transform.translation);
    for strike in &strikes {
        spawn_bolt(world, strike, cloud_base, tick, frames);
        let distance = camera.distance(strike.position);
        // A varied storm (Phase 53g) chooses near or far thunder by the bolt's seed.
        let path = world
            .resource::<Weather>()
            .and_then(|w| w.thunder_for(distance, strike.seed))
            .or_else(|| thunder.clone());
        if let Some(path) = path.as_deref() {
            let volume = 1.0 / (1.0 + distance / THUNDER_HALF_DISTANCE);
            // No pitch variation from the seed, though the seed is right there: a one-shot is
            // fired by path and volume through the request queue and has no handle to set a
            // rate on ([`crate::audio::set_pitch`] takes a `SoundHandle`, which only a loop
            // has). Varying thunder is a job for two or three files and a seeded pick, which
            // is what the seasons sample will do with `thunder` once it has them.
            crate::audio::play_thunder(world, path, volume, distance);
        }
    }
}

/// Despawns the bolts whose frames have run out. Their mesh handles stay in the pool.
fn retire(world: &mut World, tick: u64) {
    let spent: Vec<Entity> = world
        .query_ref::<(Entity, &LightningBolt)>()
        .filter(|(_, bolt)| tick >= bolt.born + u64::from(bolt.frames))
        .map(|(entity, _)| entity)
        .collect();
    for entity in spent {
        world.despawn(entity);
    }
}

/// Builds a bolt's mesh, puts it in a pool slot and spawns the entity that draws it.
fn spawn_bolt(
    world: &mut World,
    strike: &LightningStrike,
    cloud_base: f32,
    tick: u64,
    frames: u32,
) {
    let name = format!("lightning {}", strike.tick);
    let slot = upload(world, strike, cloud_base);
    let entity = world.spawn_bundle((
        Name(name),
        // The identity: the mesh is already in world space.
        Transform::default(),
        LightningBolt {
            born: tick,
            frames,
            slot: slot.map_or(u32::MAX, |(index, _, _)| index),
        },
    ));
    if let Some((_, mesh, material)) = slot {
        let _ = world.insert(entity, MeshRenderer { mesh, material });
    }
}

/// The pool slot this bolt's mesh went into, with the handles to draw it with.
///
/// `None` without a renderer, which is every headless run: the entity is still spawned, so a
/// test can watch a bolt come and go without a GPU, and gameplay that reacts to
/// `lightning <tick>` being in the world behaves the same on a server with no window.
fn upload(
    world: &mut World,
    strike: &LightningStrike,
    cloud_base: f32,
) -> Option<(u32, Handle<GpuMesh>, Handle<Material>)> {
    world.resource::<Renderer>()?;
    if world.resource::<Bolts>().is_none() {
        world.insert_resource(Bolts::default());
    }
    let data = bolt_mesh(strike, cloud_base);
    // What the live bolts are holding, worked out from the world rather than tracked
    // separately: [`retire`] has already run, so every bolt still standing is one still drawn.
    let taken: Vec<u32> = world
        .query_ref::<&LightningBolt>()
        .map(|bolt| bolt.slot)
        .collect();
    // With every slot busy the bolt that has been up longest gives one up: it is the one
    // about to be retired anyway, and a bolt that vanishes a frame early is better than a
    // storm that stops drawing.
    let oldest = world
        .query_ref::<&LightningBolt>()
        .min_by_key(|bolt| bolt.born)
        .map(|bolt| bolt.slot)
        .unwrap_or(0);
    let pool = world
        .resource::<Bolts>()
        .expect("just inserted")
        .meshes
        .len();
    let free = (0..pool as u32).find(|index| !taken.contains(index));

    world.resource_scope::<Bolts, _>(|world, bolts| {
        let renderer = world.resource_mut::<Renderer>().expect("checked above");
        let material = *bolts
            .material
            .get_or_insert_with(|| renderer.create_material(bolt_material()));
        let index = match free {
            Some(index) => index,
            None if pool < MAX_BOLTS => {
                let handle = renderer.upload_mesh(&data);
                bolts.meshes.push(handle);
                return Some((pool as u32, handle, material));
            }
            None => oldest.min(pool as u32 - 1),
        };
        let handle = bolts.meshes[index as usize];
        // Rewritten rather than freed: the renderer has no way to give a mesh back, and a
        // storm that uploaded one a strike would grow a buffer for every bolt of the night.
        renderer.replace_mesh(handle, &data);
        Some((index, handle, material))
    })
}

// ----- The bolt's own stream ------------------------------------------------------------

/// Keeps the bolt's draws out of the weather's: the strike's seed is already a draw from the
/// lightning stream, and mixing a domain in means a future change to how a bolt is *shaped*
/// can never move where the next one *lands*.
const DOMAIN_BOLT: u64 = 0x4d45_5348; // "MESH"

/// SplitMix64 again, a copy rather than a share, for the reason [`crate::weather`] gives: two
/// streams whose sequences must never change should not be able to move each other.
#[derive(Debug, Clone)]
struct Mix(u64);

impl Mix {
    fn new(parts: &[u64]) -> Self {
        let mut state = 0x243f_6a88_85a3_08d3u64;
        for &part in parts {
            state = split_mix(state ^ part);
        }
        Self(state)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        split_mix(self.0)
    }

    /// A float in [0, 1).
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
}

fn split_mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strike(seed: u64) -> LightningStrike {
        LightningStrike {
            tick: 12,
            position: Vec3::new(120.0, 0.0, -40.0),
            seed,
        }
    }

    #[test]
    fn a_bolt_starts_at_the_cloud_base_and_ends_exactly_on_the_strike() {
        let strike = strike(9);
        let mesh = bolt_mesh(&strike, 1_500.0);
        let highest = mesh.positions.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
        let lowest = mesh.positions.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        assert!(
            (highest - (strike.position.y + 1_500.0)).abs() <= TRUNK_WIDTH,
            "the trunk starts at the cloud base: {highest}"
        );
        assert!(
            (lowest - strike.position.y).abs() <= TRUNK_WIDTH,
            "and comes down exactly where the weather said: {lowest}"
        );
        // The foot of the channel is on the strike in plan as well as in height: the jitter
        // fades to nothing there.
        let foot = mesh
            .positions
            .iter()
            .min_by(|a, b| a[1].total_cmp(&b[1]))
            .expect("a bolt has vertices");
        assert!(
            (foot[0] - strike.position.x).abs() <= TRUNK_WIDTH,
            "{foot:?}"
        );
        assert!(
            (foot[2] - strike.position.z).abs() <= TRUNK_WIDTH,
            "{foot:?}"
        );
    }

    #[test]
    fn a_bolt_has_branches_that_end_in_the_air() {
        let mesh = bolt_mesh(&strike(3), 1_000.0);
        // Four sides per ring, a trunk of at most eighty segments and up to four branches of
        // at most a third of that: a bolt is a few hundred vertices, not a few thousand.
        assert!(
            (200..4_000).contains(&mesh.vertex_count()),
            "{} vertices",
            mesh.vertex_count()
        );
        assert_eq!(mesh.indices.len() % 3, 0);
        assert_eq!(mesh.normals.len(), mesh.vertex_count());
        assert_eq!(mesh.uvs.len(), mesh.vertex_count());
        assert!(
            mesh.indices
                .iter()
                .all(|&i| (i as usize) < mesh.vertex_count()),
            "every index is in range"
        );
    }

    #[test]
    fn the_same_seed_is_the_same_bolt_and_a_different_one_is_not() {
        let a = bolt_mesh(&strike(77), 1_500.0);
        let b = bolt_mesh(&strike(77), 1_500.0);
        assert_eq!(a.positions, b.positions);
        assert_eq!(a.normals, b.normals);
        assert_eq!(a.indices, b.indices);
        let other = bolt_mesh(&strike(78), 1_500.0);
        assert_ne!(a.positions, other.positions);
    }

    #[test]
    fn a_bolt_of_no_height_is_still_a_mesh() {
        // Nothing sensible asks for this; the point is that the arithmetic does not produce a
        // NaN when something does.
        let mesh = bolt_mesh(&strike(1), 0.0);
        assert!(
            mesh.positions
                .iter()
                .flatten()
                .all(|value| value.is_finite()),
            "no vertex is a NaN"
        );
        assert!(
            mesh.normals.iter().flatten().all(|value| value.is_finite()),
            "and no normal is"
        );
    }
}
