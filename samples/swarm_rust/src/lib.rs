//! Phase 26 sample in Rust: a swarm of flocking agents written entirely as data and systems,
//! with a player written as a behaviour flying through them. `samples/swarm_cpp` implements the
//! same in C++20; both run the shared scene in `samples/swarm_assets` and must agree number for
//! number, so the arithmetic is written out in the same order in both.
//!
//! - **Hives** (`Hive`) hatch agents through commands, a few a frame: an agent is a `Transform`
//!   and a `Boid`, nothing else.
//! - `bin` sums the agents into a grid (`Grid`), `steer` turns each agent towards its
//!   neighbourhood's centre and heading, away from crowding and from the player, in pieces
//!   across the workers, and `fly` moves it.
//! - `catch` despawns the agents the player flies into, through commands; `draw` draws each
//!   agent as a streak along its velocity.
//! - The player is a behaviour (`Pilot`) on an entity that also carries a data component
//!   (`Repeller`), which `steer` and `catch` read: both styles on one entity.
//!
//! `BoidBehaviour` and `Flockmaster` are the same flocking written as behaviours, for the
//! comparison in `docs/perf.md`; the scene uses the systems.

use ackee::OwnedValue;
use ackee::prelude::*;

/// Half the side of the square the swarm keeps to, in metres.
const HALF_EXTENT: f32 = 40.0;
/// Cells along each side of the grid.
const CELLS: usize = 32;
const CELL_COUNT: usize = CELLS * CELLS;
/// The grid's cell size: the square split into `CELLS` across.
const CELL_SIZE: f32 = HALF_EXTENT * 2.0 / CELLS as f32;
/// The height band the swarm flies in.
const LOW: f32 = 1.5;
const HIGH: f32 = 7.5;
/// How hard the edges push back, per metre out.
const BOUNDS: f32 = 6.0;

// ----- Arithmetic, the same in both languages -----------------------------------------------

fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

/// A number in [0, 1) from a hash.
fn unit(x: u32) -> f32 {
    (hash(x) >> 8) as f32 / 16_777_216.0
}

fn dot(a: Vec3, b: Vec3) -> f32 {
    a.x * b.x + a.y * b.y + a.z * b.z
}

fn length(a: Vec3) -> f32 {
    dot(a, a).sqrt()
}

/// The grid cell of a point, clamped into the grid.
fn cell_of(p: Vec3) -> (usize, usize) {
    let fx = (p.x + HALF_EXTENT) / CELL_SIZE;
    let fz = (p.z + HALF_EXTENT) / CELL_SIZE;
    let clamp = |f: f32| -> usize {
        if f < 0.0 {
            0
        } else if f >= CELLS as f32 {
            CELLS - 1
        } else {
            f as usize
        }
    };
    let (x, z) = (clamp(fx), clamp(fz));
    (x, z)
}

/// A repeller as `steer` and `catch` see it.
#[derive(Clone, Copy)]
struct Repel {
    at: Vec3,
    radius: f32,
    strength: f32,
}

/// One agent's new velocity: the flocking rule both versions run.
fn steer_one(
    p: Vec3,
    v: Vec3,
    seed: u32,
    dt: f32,
    flock: &Flock,
    grid: &Grid,
    repellers: &[Repel],
) -> Vec3 {
    let (cx, cz) = cell_of(p);
    // The neighbourhood: this cell and the eight around it.
    let mut count: u32 = 0;
    let mut centre = Vec3::ZERO;
    let mut heading = Vec3::ZERO;
    let x0 = cx.saturating_sub(1);
    let z0 = cz.saturating_sub(1);
    let x1 = (cx + 1).min(CELLS - 1);
    let z1 = (cz + 1).min(CELLS - 1);
    for z in z0..=z1 {
        for x in x0..=x1 {
            let i = z * CELLS + x;
            count += grid.counts[i];
            centre += grid.centres[i];
            heading += grid.headings[i];
        }
    }
    let mut accel = Vec3::ZERO;
    if count > 1 {
        let n = count as f32;
        let to_centre = centre / n - p;
        let match_heading = heading / n - v;
        accel += to_centre * flock.cohesion + match_heading * flock.alignment;
        // Crowding: away from the own cell's centre, the more the fuller it is.
        let own = cz * CELLS + cx;
        let own_count = grid.counts[own];
        if own_count > 1 {
            let away = p - grid.centres[own] / own_count as f32;
            let crowd = own_count as f32 / 8.0;
            accel += away * (flock.separation * crowd);
        }
    }
    for r in repellers {
        let away = p - r.at;
        let d = length(away);
        if d < r.radius && d > 0.0001 {
            accel += away * (r.strength * (1.0 - d / r.radius) / d);
        }
    }
    // Back into the square and the height band, harder the further out.
    let edge = HALF_EXTENT - 6.0;
    if p.x > edge {
        accel.x -= (p.x - edge) * BOUNDS;
    }
    if p.x < -edge {
        accel.x -= (p.x + edge) * BOUNDS;
    }
    if p.z > edge {
        accel.z -= (p.z - edge) * BOUNDS;
    }
    if p.z < -edge {
        accel.z -= (p.z + edge) * BOUNDS;
    }
    if p.y > HIGH {
        accel.y -= (p.y - HIGH) * BOUNDS;
    }
    if p.y < LOW {
        accel.y -= (p.y - LOW) * BOUNDS;
    }
    // Each agent's own small lean, so the swarm does not settle into one lump.
    let lean = Vec3::new(
        unit(seed) - 0.5,
        (unit(seed ^ 0x5bd1) - 0.5) * 0.25,
        unit(seed ^ 0x9e37) - 0.5,
    );
    accel += lean * flock.wander;
    let mut next = v + accel * dt;
    let speed = length(next);
    if speed > flock.max_speed {
        next *= flock.max_speed / speed;
    }
    next
}

// ----- Data and resources --------------------------------------------------------------------

/// One agent: its velocity and the number it was hatched as.
#[derive(Data, Clone, Copy, Default, Debug, PartialEq)]
#[repr(C)]
pub struct Boid {
    pub velocity: Vec3,
    pub seed: u32,
}

/// Hatches agents, `per_frame` at a time, until `remaining` is spent.
#[derive(Data, Clone, Copy, Default, Debug, PartialEq)]
#[repr(C)]
pub struct Hive {
    pub remaining: u32,
    pub per_frame: u32,
    pub hatched: u32,
}

/// Pushes agents away within `radius`, and catches the ones that get within half of it.
#[derive(Data, Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Repeller {
    pub radius: f32,
    pub strength: f32,
}

impl Default for Repeller {
    fn default() -> Self {
        Self {
            radius: 4.0,
            strength: 30.0,
        }
    }
}

/// The flocking rule's weights, and what the swarm has done.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Flock {
    pub cohesion: f32,
    pub alignment: f32,
    pub separation: f32,
    pub wander: f32,
    pub max_speed: f32,
    pub alive: u32,
    pub hatched: u32,
    pub caught: u32,
}

impl Default for Flock {
    fn default() -> Self {
        Self {
            cohesion: 0.4,
            alignment: 0.8,
            separation: 2.0,
            wander: 2.0,
            max_speed: 7.0,
            alive: 0,
            hatched: 0,
            caught: 0,
        }
    }
}

/// The swarm summed per cell, rebuilt every frame: no need to save it or show it.
#[derive(Resource, Clone, Copy, Debug)]
#[repr(C)]
pub struct Grid {
    #[property(transient, hidden)]
    pub counts: [u32; CELL_COUNT],
    #[property(transient, hidden)]
    pub centres: [Vec3; CELL_COUNT],
    #[property(transient, hidden)]
    pub headings: [Vec3; CELL_COUNT],
}

impl Default for Grid {
    fn default() -> Self {
        Self {
            counts: [0; CELL_COUNT],
            centres: [Vec3::ZERO; CELL_COUNT],
            headings: [Vec3::ZERO; CELL_COUNT],
        }
    }
}

// ----- Systems ---------------------------------------------------------------------------------

/// Hatches a few agents a frame from each hive, around it, each heading off its own way.
#[system(stage = update)]
fn hatch(
    mut commands: Commands,
    mut flock: ResMut<Flock>,
    mut hives: Query<(&mut Hive, &Transform)>,
) {
    for (hive, at) in hives.iter() {
        let n = hive.per_frame.min(hive.remaining);
        for _ in 0..n {
            let seed = hash(hive.hatched.wrapping_add(at.translation.x.to_bits()));
            let offset = Vec3::new(
                unit(seed) * 4.0 - 2.0,
                unit(seed ^ 1) * 2.0,
                unit(seed ^ 2) * 4.0 - 2.0,
            );
            let velocity = Vec3::new(unit(seed ^ 3) * 6.0 - 3.0, 0.0, unit(seed ^ 4) * 6.0 - 3.0);
            commands.spawn((
                Transform::from_translation(at.translation + offset),
                Boid { velocity, seed },
            ));
            hive.hatched += 1;
            hive.remaining -= 1;
            flock.hatched += 1;
        }
    }
}

/// Sums the swarm into the grid, in the order the engine walks it.
#[system(stage = update, after = "hatch")]
fn bin(mut grid: ResMut<Grid>, mut flock: ResMut<Flock>, mut boids: Query<(&Transform, &Boid)>) {
    grid.counts = [0; CELL_COUNT];
    grid.centres = [Vec3::ZERO; CELL_COUNT];
    grid.headings = [Vec3::ZERO; CELL_COUNT];
    let mut alive = 0u32;
    for (at, boid) in boids.iter() {
        let (x, z) = cell_of(at.translation);
        let i = z * CELLS + x;
        grid.counts[i] += 1;
        grid.centres[i] += at.translation;
        grid.headings[i] += boid.velocity;
        alive += 1;
    }
    flock.alive = alive;
}

/// Turns every agent, in pieces across the workers: each reads the grid and the repellers and
/// writes only its own velocity.
#[system(stage = update, parallel, after = "bin")]
fn steer(
    ctx: &SystemCtx,
    mut boids: Query<(&mut Boid, &Transform)>,
    mut repellers: Query<(&Transform, &Repeller)>,
    grid: Res<Grid>,
    flock: Res<Flock>,
) {
    let dt = ctx.delta_seconds();
    let repel: Vec<Repel> = repellers
        .iter()
        .map(|(at, r)| Repel {
            at: at.translation,
            radius: r.radius,
            strength: r.strength,
        })
        .collect();
    for (boid, at) in boids.iter() {
        boid.velocity = steer_one(
            at.translation,
            boid.velocity,
            boid.seed,
            dt,
            &flock,
            &grid,
            &repel,
        );
    }
}

/// Moves every agent along its velocity.
#[system(stage = update, parallel, after = "steer")]
fn fly(ctx: &SystemCtx, mut boids: Query<(&mut Transform, &Boid)>) {
    let dt = ctx.delta_seconds();
    for (at, boid) in boids.iter() {
        at.translation += boid.velocity * dt;
    }
}

/// Despawns the agents that got within half a repeller's radius.
#[system(stage = update, after = "fly")]
fn catch(
    mut commands: Commands,
    mut flock: ResMut<Flock>,
    mut boids: Query<(Entity, &Transform), With<Boid>>,
    mut repellers: Query<(&Transform, &Repeller)>,
) {
    let repel: Vec<(Vec3, f32)> = repellers
        .iter()
        .map(|(at, r)| (at.translation, r.radius * 0.5))
        .collect();
    for (entity, at) in boids.iter() {
        for &(centre, reach) in &repel {
            if length(at.translation - centre) < reach {
                commands.despawn(entity);
                flock.caught += 1;
                break;
            }
        }
    }
}

/// Draws each agent as a streak behind it, warmer the faster it goes.
#[system(stage = post_update, main_thread)]
fn draw(ctx: &SystemCtx, mut boids: Query<(&Transform, &Boid)>, flock: Res<Flock>) {
    let mut engine = ctx.engine();
    for (at, boid) in boids.iter() {
        let speed = length(boid.velocity) / flock.max_speed;
        let tail = at.translation - boid.velocity * 0.22;
        let color = Color::rgba(
            0.35 + speed * 0.65,
            0.55 + speed * 0.25,
            1.0 - speed * 0.7,
            1.0,
        );
        engine.debug_line(at.translation, tail, color, false);
    }
}

// ----- The player: a behaviour on an entity with a data component ----------------------------

/// Flies the player over the field with the input's axes; holding Boost widens its repeller.
/// It writes the swarm's counts to globals, which the game's report carries.
#[derive(Component, Debug)]
pub struct Pilot {
    #[property]
    pub speed: f32,
    #[property]
    pub boost_radius: f32,
}

impl Default for Pilot {
    fn default() -> Self {
        Self {
            speed: 9.0,
            boost_radius: 8.0,
        }
    }
}

impl Behaviour for Pilot {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let turn = ctx.axis("Strafe");
        let thrust = ctx.axis("Thrust");
        let boost = ctx.action_down("Boost");
        let me = ctx.entity();
        let speed = self.speed;
        {
            let mut t = ctx.transform_mut();
            t.translation.x += turn * speed * dt;
            t.translation.z -= thrust * speed * dt;
        }
        let radius = if boost { self.boost_radius } else { 4.0 };
        if let Some(repeller) = ctx.get_mut::<Repeller>(me) {
            repeller.radius = radius;
        }
        let counts = ctx
            .resource::<Flock>()
            .map(|f| (f.alive, f.hatched, f.caught));
        if let Some((alive, hatched, caught)) = counts {
            ctx.set_global("alive", f64::from(alive));
            ctx.set_global("hatched", f64::from(hatched));
            ctx.set_global("caught", f64::from(caught));
        }
    }
}

// ----- The same flocking as behaviours, for the comparison ------------------------------------

/// One agent as a behaviour: its velocity is a property, and each tick it steers by the grid
/// `Flockmaster` keeps and moves its own transform. A behaviour that reads a resource ticks on
/// the main thread (a parallel tick may not reach one), which is the comparison's point as much
/// as the calls per agent are.
#[derive(Component, Debug, Default)]
pub struct BoidBehaviour {
    #[property]
    pub velocity: Vec3,
    #[property]
    pub seed: u32,
}

impl Behaviour for BoidBehaviour {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let (Some(flock), Some(grid)) = (
            ctx.resource::<Flock>().copied(),
            ctx.resource::<Grid>().copied(),
        ) else {
            return;
        };
        let p = ctx.transform().translation;
        self.velocity = steer_one(p, self.velocity, self.seed, dt, &flock, &grid, &[]);
        let velocity = self.velocity;
        ctx.transform_mut().translation += velocity * dt;
    }
}

/// The grid the behaviour version builds: one behaviour walks every agent through the engine
/// API, a few calls per agent, which is what a behaviour has to do without queries.
#[derive(Component, Debug, Default)]
pub struct Flockmaster {
    #[property]
    pub agents: u32,
}

impl Behaviour for Flockmaster {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let mut counts = [0u32; CELL_COUNT];
        let mut centres = [Vec3::ZERO; CELL_COUNT];
        let mut headings = [Vec3::ZERO; CELL_COUNT];
        let agents = ctx.entities_with("BoidBehaviour");
        self.agents = agents.len() as u32;
        for entity in agents {
            let Some(t) = ctx.transform_of(entity) else {
                continue;
            };
            let velocity = match ctx.field(entity, "BoidBehaviour", "velocity") {
                Some(OwnedValue::Value(Value::Vec3(v))) => v,
                _ => Vec3::ZERO,
            };
            let (x, z) = cell_of(t.translation);
            let i = z * CELLS + x;
            counts[i] += 1;
            centres[i] += t.translation;
            headings[i] += velocity;
        }
        if let Some(grid) = ctx.resource_mut::<Grid>() {
            grid.counts = counts;
            grid.centres = centres;
            grid.headings = headings;
        }
    }
}

ackee::module!(
    "swarm_rust",
    [Pilot, BoidBehaviour, Flockmaster],
    data: [Boid, Hive, Repeller],
    resources: [Flock, Grid],
    systems: [hatch, bin, steer, fly, catch, draw],
);
