//! Particle emitters: emission (deterministic, seeded) and the billboards they draw.
//!
//! A particle's motion follows from where and how fast it was born and how old it is, so a
//! particle can be placed without stepping it: gravity accelerates it and drag slows it
//! exponentially ([`ParticleEmitter::motion`]). The CPU only ages particles, emits new ones and
//! drops dead ones. Placing them, sizing them and fading them is the work the Full tier's
//! compute pass does (`particles.wgsl`); the Downlevel tier does it on the CPU in
//! [`ParticleEmitter::instances`].
//!
//! # Curves (Phase 41a)
//!
//! Size, colour, alpha and turn over a particle's life come from curves and gradients
//! ([`ParticlesDesc::size_curve`] and the rest), baked into [`CURVE_SAMPLES`] samples a curve
//! ([`CurveTables`]). Both tiers read the same samples and interpolate them the same way
//! ([`sample_table`]), so the compute pass draws what the CPU draws. An emitter with a speed or
//! drag curve can't be placed in closed form, so its particles are **stepped** on the CPU each
//! update (in sub-steps of at most 1/120 s, so the same frame times give the same paths) and the
//! compute pass takes them where they are. An emitter without any of the new fields is drawn
//! exactly as before.

use ackee_core::Handle;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::Component;
use ackee_scene::format::{
    CollisionResponse, ParticleCollisionDesc, ParticleOrient, ParticlesDesc, SubEmitterDesc,
    SubEmitterEvent,
};
use ackee_scene::{Rng, Transform};

use crate::renderer::GpuTexture;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Particle {
    /// Where the particle was born.
    pub position: Vec3,
    /// How fast it left, before gravity and drag.
    pub velocity: Vec3,
    /// The velocity the wind adds to it for the whole of its life: the wind at the emitter
    /// when it was born, times how much this emitter's particles follow the wind
    /// ([`ParticlesDesc::wind`]). Read at birth and never again, so a gust that arrives after
    /// a puff of smoke has left does not overtake it.
    pub wind: Vec3,
    pub age: f32,
    pub lifetime: f32,
    /// The billboard's turn at birth, in radians ([`ParticlesDesc::rotation`]).
    pub rotation: f32,
    /// Where a stepped particle is and how fast it is going (Phase 41a): `None` for one placed
    /// in closed form from its birth.
    pub stepped: Option<(Vec3, Vec3)>,
    /// Where a stepped particle was before the last update: the start of the segment its
    /// collision is tested along (Phase 41c).
    pub from: Vec3,
    /// Stuck where it hit something, for the rest of its life.
    pub stuck: bool,
    /// Its number in its emitter, in the order they were born: what a depth collision read
    /// back from the GPU names it by (Phase 41c).
    pub id: u32,
    /// Its age when a collision last changed its course (`NEG_INFINITY` for never): a depth
    /// hit read back from a frame before that is already spent.
    pub collided_at: f32,
}

/// A particle that met the frame's depth in the Full tier's compute pass (Phase 41c), read back
/// from the GPU a frame or two later: which emitter of an entity's (its index in
/// [`ParticleEmitter::with_children`]), which particle, where it met the surface, the surface's
/// normal facing the camera, and how old the particle was then.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParticleDepthHit {
    pub emitter: u32,
    pub id: u32,
    pub point: Vec3,
    pub normal: Vec3,
    pub age: f32,
}

/// A surface a particle's segment hit: where, and which way it faces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParticleHit {
    pub point: Vec3,
    pub normal: Vec3,
}

/// How far off a surface a particle that hit it is put, so the next segment starts in front
/// of it.
const SURFACE_OFFSET: f32 = 0.005;

/// Samples a curve or gradient is baked into, over a particle's life from birth to death.
pub const CURVE_SAMPLES: usize = 64;

/// The value at life fraction `t` of a baked table: straight lines between its samples. The
/// compute pass reads the same samples the same way.
pub fn sample_table<const N: usize>(table: &[[f32; N]; CURVE_SAMPLES], t: f32) -> [f32; N] {
    let x = t.clamp(0.0, 1.0) * (CURVE_SAMPLES - 1) as f32;
    let i = (x.floor() as usize).min(CURVE_SAMPLES - 2);
    let f = x - i as f32;
    std::array::from_fn(|c| table[i][c] + (table[i + 1][c] - table[i][c]) * f)
}

/// An emitter's curves baked into samples: the colour (gradient or straight line, times the
/// alpha curve) and the size and the degrees of turn added over life.
#[derive(Debug, Clone, PartialEq)]
pub struct CurveTables {
    pub color: [[f32; 4]; CURVE_SAMPLES],
    /// x: size, y: degrees of turn added since birth.
    pub size_turn: [[f32; 4]; CURVE_SAMPLES],
}

impl CurveTables {
    /// The tables of `desc`, or `None` when it has no curve the drawing reads (it is drawn as
    /// it always was).
    pub fn bake(desc: &ParticlesDesc) -> Option<Self> {
        if desc.size_curve.is_none()
            && desc.color_gradient.is_none()
            && desc.alpha_curve.is_none()
            && desc.rotation_curve.is_none()
        {
            return None;
        }
        let at = |i: usize| i as f32 / (CURVE_SAMPLES - 1) as f32;
        let [size_start, size_end] = desc.size;
        let color = std::array::from_fn(|i| {
            let t = at(i);
            let mut color = match &desc.color_gradient {
                Some(gradient) => gradient.sample(t),
                None => std::array::from_fn(|c| {
                    desc.color_start[c] + (desc.color_end[c] - desc.color_start[c]) * t
                }),
            };
            if let Some(alpha) = &desc.alpha_curve {
                color[3] *= alpha.sample(t);
            }
            color
        });
        let size_turn = std::array::from_fn(|i| {
            let t = at(i);
            let size = desc
                .size_curve
                .as_ref()
                .map_or(size_start + (size_end - size_start) * t, |c| c.sample(t));
            let turn = desc.rotation_curve.as_ref().map_or(0.0, |c| c.sample(t));
            [size.max(0.0), turn, 0.0, 0.0]
        });
        Some(Self { color, size_turn })
    }
}

/// Whether particles of `desc` are stepped on the CPU rather than placed in closed form.
pub fn is_stepped(desc: &ParticlesDesc) -> bool {
    desc.speed_curve.is_some()
        || desc.drag_curve.is_some()
        || desc.collision.as_ref().is_some_and(|c| c.physics)
}

/// The longest sub-step a stepped particle takes.
const STEP: f32 = 1.0 / 120.0;

/// Emits and simulates particles at its entity's position. The engine updates it each
/// frame; the renderer draws the live particles as camera-facing quads.
#[derive(Debug, Clone)]
pub struct ParticleEmitter {
    pub desc: ParticlesDesc,
    /// `None` uses the built-in soft dot.
    pub texture: Option<Handle<GpuTexture>>,
    pub particles: Vec<Particle>,
    pub emitting: bool,
    /// Seconds since the emitter started.
    pub elapsed: f32,
    /// The wind at this emitter, in meters a second ([`ParticleEmitter::set_wind`]).
    wind: Vec3,
    spawn_debt: f32,
    pending_burst: u32,
    rng: Rng,
    /// The curves baked for the description they were baked from (Phase 41a).
    tables: Option<(ParticlesDesc, Option<CurveTables>)>,
    /// The sub-emitters this one's particles fire (Phase 41c): each one's settings and the
    /// emitter its particles live in, drawn beside this one.
    pub children: Vec<(SubEmitterDesc, ParticleEmitter)>,
    /// The mesh and material each particle is drawn as, when [`ParticlesDesc::mesh`] names
    /// one and the engine has loaded it (Phase 41d); `None` draws billboards.
    pub mesh: Option<crate::components::MeshRenderer>,
    /// Each live particle's trail, in the particles' order, when [`ParticlesDesc::trail`]
    /// asks for them (Phase 41e).
    pub trails: Vec<crate::trails::Trail>,
    /// The trails' texture; `None` draws the soft dot's middle.
    pub trail_texture: Option<Handle<GpuTexture>>,
    /// The next particle's number ([`Particle::id`]).
    next_id: u32,
    /// The entity and the index among its emitters a frame's copy was made from, so that a
    /// depth hit the GPU read back finds its way home (Phase 41c).
    pub(crate) owner: Option<(ackee_ecs::Entity, u32)>,
    /// Every particle is stepped on the CPU, whatever the description says: an effect's CPU
    /// update module moves them, so they cannot be placed in closed form (Phase 76b).
    pub scripted: bool,
}

impl Component for ParticleEmitter {}

impl ParticleEmitter {
    /// Moves the live particles and their trails by `-delta` (a floating origin's rebase,
    /// Phase 55c): each was born somewhere in the world and keeps flying from there.
    pub fn shift_origin(&mut self, delta: Vec3) {
        for particle in &mut self.particles {
            particle.position -= delta;
        }
        for trail in &mut self.trails {
            trail.shift_origin(delta);
        }
    }
}

impl ParticleEmitter {
    pub fn new(desc: ParticlesDesc, texture: Option<Handle<GpuTexture>>, seed: u64) -> Self {
        Self {
            emitting: desc.emitting,
            pending_burst: desc.burst,
            particles: Vec::new(),
            elapsed: 0.0,
            wind: Vec3::ZERO,
            spawn_debt: 0.0,
            rng: Rng::new(seed),
            tables: None,
            children: Vec::new(),
            mesh: None,
            trails: Vec::new(),
            trail_texture: None,
            texture,
            desc,
            next_id: 0,
            owner: None,
            scripted: false,
        }
    }

    /// Gives the emitter its sub-emitters: for each, its settings, the description of the
    /// emitter it fires (from its `*.particles.ron`) and that emitter's texture. A sub-emitter
    /// emits only when fired, from its own seed.
    pub fn set_sub_emitters(
        &mut self,
        subs: Vec<(SubEmitterDesc, ParticlesDesc, Option<Handle<GpuTexture>>)>,
    ) {
        self.children = subs
            .into_iter()
            .enumerate()
            .map(|(i, (sub, desc, texture))| {
                let seed = self.rng.next_u64() ^ (i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                let mut child = ParticleEmitter::new(desc, texture, seed);
                child.emitting = false;
                child.pending_burst = 0;
                (sub, child)
            })
            .collect();
    }

    /// A copy without its sub-emitters: what a frame draws of this emitter alone.
    pub fn without_children(&self) -> ParticleEmitter {
        ParticleEmitter {
            desc: self.desc.clone(),
            texture: self.texture,
            particles: self.particles.clone(),
            emitting: self.emitting,
            elapsed: self.elapsed,
            wind: self.wind,
            spawn_debt: self.spawn_debt,
            pending_burst: self.pending_burst,
            rng: self.rng,
            tables: self.tables.clone(),
            children: Vec::new(),
            mesh: self.mesh,
            trails: self.trails.clone(),
            trail_texture: self.trail_texture,
            next_id: self.next_id,
            owner: self.owner,
            scripted: self.scripted,
        }
    }

    /// Whether the `particle_density` setting leaves some of this emitter's particles undrawn
    /// under `scalability` ([ADR 0153](../../../docs/adr/0153-six-things-a-game-asked-for.md)).
    /// Not an emitter that says `keep_density`, and not one whose particles collide with the
    /// frame's depth: those hits come back into the simulation, which a graphics preset must
    /// not change.
    pub fn thinned(&self, scalability: &crate::Scalability) -> bool {
        scalability.particle_density < 1.0
            && !self.desc.keep_density
            && !self.desc.collision.as_ref().is_some_and(|c| c.depth)
    }

    /// Takes out of a frame's copy the particles `scalability` leaves undrawn, and their
    /// trails with them. The emitter the simulation steps is never thinned.
    pub(crate) fn thin(&mut self, scalability: &crate::Scalability) {
        if !self.thinned(scalability) {
            return;
        }
        let kept: Vec<bool> = self
            .particles
            .iter()
            .map(|p| scalability.keeps_particle(p.id))
            .collect();
        let mut at = kept.iter();
        self.particles.retain(|_| *at.next().unwrap_or(&true));
        if self.trails.len() == kept.len() {
            let mut at = kept.iter();
            self.trails.retain(|_| *at.next().unwrap_or(&true));
        }
    }

    /// This emitter and every sub-emitter under it, in a fixed order: what is drawn.
    pub fn with_children(&self) -> impl Iterator<Item = &ParticleEmitter> + '_ {
        let mut all = vec![self];
        let mut i = 0;
        while i < all.len() {
            let next: Vec<&ParticleEmitter> = all[i].children.iter().map(|(_, c)| c).collect();
            all.extend(next);
            i += 1;
        }
        all.into_iter()
    }

    /// Fires the sub-emitters waiting on `on` for a particle at `position` going `velocity`.
    fn fire(&mut self, on: SubEmitterEvent, position: Vec3, velocity: Vec3) {
        for (sub, child) in &mut self.children {
            if sub.on == on && sub.count > 0 {
                child.emit_at(
                    position,
                    velocity * sub.inherit_velocity.clamp(0.0, 1.0),
                    sub.count,
                );
            }
        }
    }

    /// Emits `count` particles at once at `position`, each also going `velocity`: a
    /// sub-emitter fired.
    pub fn emit_at(&mut self, position: Vec3, velocity: Vec3, count: u32) {
        self.emit_from(&Transform::from_translation(position), velocity, count);
    }

    /// Emits `count` particles at once from `at` (its rotation turns the emitter's direction),
    /// each also going `velocity`: a data channel's event (Phase 76d), or a sub-emitter fired.
    pub fn emit_from(&mut self, at: &Transform, velocity: Vec3, count: u32) {
        let room = (self.desc.max_particles as usize).saturating_sub(self.particles.len());
        for _ in 0..(count as usize).min(room) {
            let mut particle = self.spawn(at);
            particle.velocity += velocity;
            if let Some((_, v)) = particle.stepped.as_mut() {
                *v += velocity;
            }
            self.fire(SubEmitterEvent::Birth, particle.position, particle.velocity);
            self.particles.push(particle);
        }
    }

    /// Whether this emitter or a sub-emitter under it collides with the physics scene.
    pub fn collides(&self) -> bool {
        self.with_children()
            .any(|e| e.desc.collision.as_ref().is_some_and(|c| c.physics))
    }

    /// Tests each stepped particle's last segment, from where it was before the last update
    /// to where it is, with `hit` (given the emitter's collision settings), and does what the emitter's collision says where one hit:
    /// a bounce, a stick or a death, firing the collision sub-emitters (Phase 41c). Then the
    /// same for the sub-emitters. The engine calls it after every update with the physics
    /// scene.
    pub fn collide(
        &mut self,
        hit: &dyn Fn(&ParticleCollisionDesc, Vec3, Vec3) -> Option<ParticleHit>,
    ) {
        if let Some(collision) = self.desc.collision.clone().filter(|c| c.physics) {
            let mut events = Vec::new();
            for particle in &mut self.particles {
                let Some((position, velocity)) = particle.stepped else {
                    continue;
                };
                if particle.stuck || particle.age >= particle.lifetime {
                    continue;
                }
                let Some(surface) = hit(&collision, particle.from, position) else {
                    continue;
                };
                events.push(respond(&collision, particle, surface, velocity));
            }
            for (at, velocity) in events {
                self.fire(SubEmitterEvent::Collision, at, velocity);
            }
        }
        for (_, child) in &mut self.children {
            child.collide(hit);
        }
    }

    /// Applies the depth hits the Full tier's compute pass read back (Phase 41c) to this emitter
    /// and its sub-emitters, each to the emitter it names: the same bounce, stick or death as
    /// a physics hit ([`ParticleEmitter::collide`]), firing the collision sub-emitters. A hit
    /// is read back a frame or two after it happened, so a bounced particle is put back where
    /// it met the surface and stepped on from there for the time since; a hit older than the
    /// particle's last collision, or for a particle that has died, is spent.
    pub fn apply_depth_hits(&mut self, hits: &[ParticleDepthHit]) {
        if hits.is_empty() {
            return;
        }
        // The emitters in `with_children` order, as paths of child indices from this one.
        let mut paths: Vec<Vec<usize>> = vec![Vec::new()];
        let mut i = 0;
        while i < paths.len() {
            let path = paths[i].clone();
            let children = self.at_path(&path).map_or(0, |e| e.children.len());
            paths.extend((0..children).map(|c| {
                let mut child = path.clone();
                child.push(c);
                child
            }));
            i += 1;
        }
        for (index, path) in paths.iter().enumerate() {
            let own: Vec<ParticleDepthHit> = hits
                .iter()
                .filter(|hit| hit.emitter as usize == index)
                .copied()
                .collect();
            if let (false, Some(emitter)) = (own.is_empty(), self.at_path_mut(path)) {
                emitter.apply_own_depth_hits(&own);
            }
        }
    }

    fn at_path(&self, path: &[usize]) -> Option<&ParticleEmitter> {
        path.iter()
            .try_fold(self, |emitter, &c| emitter.children.get(c).map(|(_, e)| e))
    }

    fn at_path_mut(&mut self, path: &[usize]) -> Option<&mut ParticleEmitter> {
        path.iter().try_fold(self, |emitter, &c| {
            emitter.children.get_mut(c).map(|(_, e)| e)
        })
    }

    fn apply_own_depth_hits(&mut self, hits: &[ParticleDepthHit]) {
        let Some(collision) = self.desc.collision.clone().filter(|c| c.depth) else {
            return;
        };
        let mut events = Vec::new();
        for hit in hits {
            // Particles are kept in the order they were born, so by number.
            let found = match self.particles.binary_search_by_key(&hit.id, |p| p.id) {
                Ok(i) => Some(i),
                Err(_) => self.particles.iter().position(|p| p.id == hit.id),
            };
            let Some(index) = found else {
                continue;
            };
            let particle = self.particles[index];
            if particle.stuck
                || particle.age >= particle.lifetime
                || hit.age <= particle.collided_at
                || hit.age > particle.age
            {
                continue;
            }
            // How fast it was going when it met the surface.
            let velocity = match particle.stepped {
                Some((_, velocity)) => velocity,
                None => self.motion(particle.velocity, particle.wind, hit.age).1,
            };
            let since = particle.age - hit.age;
            let particle = &mut self.particles[index];
            let surface = ParticleHit {
                point: hit.point,
                normal: hit.normal,
            };
            events.push(respond(&collision, particle, surface, velocity));
            particle.collided_at = particle.age;
            // On from where it met the surface, for the time the read-back took.
            if matches!(collision.response, CollisionResponse::Bounce) && since > 0.0 {
                let age = particle.age;
                particle.age = hit.age;
                Self::step(&self.desc, particle, since);
                particle.age = age;
                particle.from = particle.stepped.map_or(particle.from, |(at, _)| at);
            }
        }
        for (at, velocity) in events {
            self.fire(SubEmitterEvent::Collision, at, velocity);
        }
    }

    /// The emitter's curves, baked again when its description has changed since.
    pub fn curve_tables(&mut self) -> Option<&CurveTables> {
        if self
            .tables
            .as_ref()
            .is_none_or(|(desc, _)| *desc != self.desc)
        {
            self.tables = Some((self.desc.clone(), CurveTables::bake(&self.desc)));
        }
        self.tables.as_ref().and_then(|(_, tables)| tables.as_ref())
    }

    /// The curves as they are, without baking: what [`ParticleEmitter::curve_tables`] last
    /// baked if the description is unchanged, else baked now.
    fn tables_now(&self) -> std::borrow::Cow<'_, Option<CurveTables>> {
        match &self.tables {
            Some((desc, tables)) if *desc == self.desc => std::borrow::Cow::Borrowed(tables),
            _ => std::borrow::Cow::Owned(CurveTables::bake(&self.desc)),
        }
    }

    /// Sets the wind at this emitter, in meters a second, world space.
    ///
    /// Particles read it when they are born and carry it for the rest of their lives, so this
    /// changes where the next ones drift and leaves the ones already in the air alone. Still
    /// air -- the default -- is what every emitter had before there was weather, and an
    /// emitter whose [`ParticlesDesc::wind`] is zero ignores it either way.
    pub fn set_wind(&mut self, wind: Vec3) {
        self.wind = wind;
    }

    /// The wind at this emitter.
    pub fn wind(&self) -> Vec3 {
        self.wind
    }

    /// Emits `count` particles on the next update.
    pub fn burst(&mut self, count: u32) {
        self.pending_burst = self.pending_burst.saturating_add(count);
    }

    /// Stopped emitting, nothing waiting to burst, and every particle has died, its
    /// sub-emitters' included.
    pub fn is_finished(&self) -> bool {
        !self.emitting
            && self.pending_burst == 0
            && self.particles.is_empty()
            && self.children.iter().all(|(_, c)| c.is_finished())
    }

    /// Where a particle born with `velocity` has moved to after `age` seconds, and how fast it
    /// is going: gravity accelerates it, and drag slows it exponentially (`v' = g - drag * v`).
    ///
    /// `wind` is the constant velocity the wind gives it ([`Particle::wind`]), which the
    /// closed form adds as `wind * age`: a drift downwind that neither gravity nor drag bends,
    /// so an emitter with [`ParticlesDesc::wind`] of 1 in a five-meter-a-second wind has moved
    /// its smoke five meters downwind a second later.
    pub fn motion(&self, velocity: Vec3, wind: Vec3, age: f32) -> (Vec3, Vec3) {
        let gravity = Vec3::from(self.desc.gravity);
        let drag = self.desc.drag.max(0.0);
        if drag <= 1e-4 {
            return (
                velocity * age + gravity * (0.5 * age * age) + wind * age,
                velocity + gravity * age + wind,
            );
        }
        // The speed drag alone would settle at, and how much of the difference is left.
        let terminal = gravity / drag;
        let decay = (-drag * age).exp();
        let difference = velocity - terminal;
        (
            terminal * age + difference * ((1.0 - decay) / drag) + wind * age,
            terminal + difference * decay + wind,
        )
    }

    /// Where a particle is now.
    pub fn position_of(&self, particle: &Particle) -> Vec3 {
        if let Some((position, _)) = particle.stepped {
            return position;
        }
        particle.position
            + self
                .motion(particle.velocity, particle.wind, particle.age)
                .0
    }

    /// How fast a particle is going now.
    pub fn velocity_of(&self, particle: &Particle) -> Vec3 {
        if let Some((_, velocity)) = particle.stepped {
            return velocity;
        }
        self.motion(particle.velocity, particle.wind, particle.age)
            .1
    }

    /// Moves a stepped particle on by `delta` seconds, in sub-steps of at most [`STEP`]:
    /// gravity and drag (times the drag curve) change its velocity, and it moves at that
    /// velocity times the speed curve, plus its wind.
    fn step(desc: &ParticlesDesc, particle: &mut Particle, delta: f32) {
        let Some((mut position, mut velocity)) = particle.stepped else {
            return;
        };
        particle.from = position;
        if particle.stuck {
            return;
        }
        let gravity = Vec3::from(desc.gravity);
        let drag = desc.drag.max(0.0);
        let steps = (delta / STEP).ceil().max(1.0) as u32;
        let h = delta / steps as f32;
        let mut age = particle.age;
        for _ in 0..steps {
            let t = (age / particle.lifetime).clamp(0.0, 1.0);
            let drag_now = drag
                * desc
                    .drag_curve
                    .as_ref()
                    .map_or(1.0, |c| c.sample(t))
                    .max(0.0);
            let speed = desc.speed_curve.as_ref().map_or(1.0, |c| c.sample(t));
            velocity += (gravity - velocity * drag_now) * h;
            position += (velocity * speed + particle.wind) * h;
            age += h;
        }
        particle.stepped = Some((position, velocity));
    }

    /// Ages the particles, drops the dead ones and emits new ones, with the emitter at
    /// `transform`. Particles are placed by their age, so nothing is stepped here.
    pub fn update(&mut self, delta: f32, transform: &Transform) {
        let delta = delta.max(0.0);
        for particle in &mut self.particles {
            Self::step(&self.desc, particle, delta);
            particle.age += delta;
        }
        // Deaths fire their sub-emitters where the particle was (Phase 41c), and so do those a
        // collision killed in the last update.
        if self
            .children
            .iter()
            .any(|(sub, _)| sub.on == SubEmitterEvent::Death)
        {
            let dying: Vec<(Vec3, Vec3)> = self
                .particles
                .iter()
                .filter(|p| p.age >= p.lifetime)
                .map(|p| (self.position_of(p), self.velocity_of(p)))
                .collect();
            for (at, velocity) in dying {
                self.fire(SubEmitterEvent::Death, at, velocity);
            }
        }
        if self.desc.trail.is_some() {
            let mut alive = self.particles.iter().map(|p| p.age < p.lifetime);
            self.trails.retain(|_| alive.next().unwrap_or(false));
        }
        self.particles.retain(|p| p.age < p.lifetime);
        for (_, child) in &mut self.children {
            child.update(delta, &Transform::IDENTITY);
        }
        // Baked here, where the emitter can be changed, so drawing never has to.
        self.curve_tables();

        self.elapsed += delta;
        if let Some(duration) = self.desc.duration
            && self.elapsed >= duration
        {
            self.emitting = false;
        }
        let mut count = std::mem::take(&mut self.pending_burst);
        if self.emitting && self.desc.rate > 0.0 {
            self.spawn_debt += self.desc.rate * delta;
            let whole = self.spawn_debt.floor();
            self.spawn_debt -= whole;
            count = count.saturating_add(whole as u32);
        }
        let room = (self.desc.max_particles as usize).saturating_sub(self.particles.len());
        for _ in 0..(count as usize).min(room) {
            let particle = self.spawn(transform);
            if !self.children.is_empty() {
                self.fire(SubEmitterEvent::Birth, particle.position, particle.velocity);
            }
            self.particles.push(particle);
        }
        self.update_trails(delta);
    }

    /// Moves each particle's trail on to where the particle is now (Phase 41e).
    fn update_trails(&mut self, delta: f32) {
        let Some(desc) = self.desc.trail.clone() else {
            self.trails.clear();
            return;
        };
        self.trails
            .resize_with(self.particles.len(), crate::trails::Trail::default);
        let heads: Vec<Vec3> = self.particles.iter().map(|p| self.position_of(p)).collect();
        for (trail, head) in self.trails.iter_mut().zip(heads) {
            trail.update(&desc, delta, head, true);
        }
    }

    /// Adds the trails of this emitter's particles to a frame's (Phase 41e), but for the
    /// particles `scalability` leaves undrawn.
    pub(crate) fn push_trails(
        &self,
        draws: &mut crate::trails::TrailDraws,
        scalability: &crate::Scalability,
    ) {
        let Some(desc) = &self.desc.trail else {
            return;
        };
        let thinned = self.thinned(scalability);
        for ((trail, instance), particle) in self
            .trails
            .iter()
            .zip(self.instances())
            .zip(&self.particles)
        {
            if thinned && !scalability.keeps_particle(particle.id) {
                continue;
            }
            let tint = if desc.inherit_color {
                instance.color
            } else {
                [1.0; 4]
            };
            draws.push(trail, desc, self.trail_texture, tint);
        }
    }

    fn spawn(&mut self, transform: &Transform) -> Particle {
        let direction = transform.rotation * Vec3::from(self.desc.direction).normalize_or(Vec3::Y);
        let spread = self.desc.spread_degrees.clamp(0.0, 180.0).to_radians();
        let heading = if self.desc.flat {
            let angle = self.rng.range(-spread, spread);
            let flat = Vec3::new(direction.x, direction.y, 0.0).normalize_or(Vec3::Y);
            Quat::from_rotation_z(angle) * flat
        } else {
            // Uniform over the spherical cap around `direction`.
            let cos_theta = self.rng.range(spread.cos(), 1.0);
            let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
            let phi = self.rng.range(0.0, std::f32::consts::TAU);
            let (tangent, bitangent) = direction.any_orthonormal_pair();
            direction * cos_theta + (tangent * phi.cos() + bitangent * phi.sin()) * sin_theta
        };
        let [min_speed, max_speed] = self.desc.speed;
        let [min_life, max_life] = self.desc.lifetime;
        let [ax, ay, az] = self.desc.area;
        let offset = Vec3::new(
            self.rng.range(-ax, ax),
            self.rng.range(-ay, ay),
            if self.desc.flat {
                0.0
            } else {
                self.rng.range(-az, az)
            },
        );
        let position = transform.translation + transform.rotation * offset;
        let velocity = heading * self.rng.range(min_speed, max_speed);
        let lifetime = self.rng.range(min_life, max_life).max(0.01);
        // Drawn only for an emitter that turns its particles, so one that does not draws from
        // its random numbers exactly what it did before there were turns.
        let [turn_min, turn_max] = self.desc.rotation;
        let rotation = if turn_min == 0.0 && turn_max == 0.0 {
            0.0
        } else {
            self.rng.range(turn_min, turn_max).to_radians()
        };
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        Particle {
            position,
            velocity,
            // Folded here rather than at every step: how much a particle follows the wind is
            // decided once, at birth, so what it carries is a velocity and not two numbers.
            wind: self.wind * self.desc.wind,
            age: 0.0,
            lifetime,
            rotation,
            stepped: (self.scripted || is_stepped(&self.desc)).then_some((position, velocity)),
            from: position,
            stuck: false,
            id,
            collided_at: f32::NEG_INFINITY,
        }
    }

    /// Position, size and color of each live particle (what `particles.wgsl` computes on the
    /// Full tier).
    pub fn instances(&self) -> impl Iterator<Item = ParticleInstance> + '_ {
        let [size_start, size_end] = self.desc.size;
        let tables = self.tables_now();
        self.particles.iter().map(move |p| {
            let t = (p.age / p.lifetime).clamp(0.0, 1.0);
            let (size, color, turn) = match tables.as_ref() {
                Some(tables) => {
                    let [size, turn, ..] = sample_table(&tables.size_turn, t);
                    (size, sample_table(&tables.color, t), turn.to_radians())
                }
                None => (
                    size_start + (size_end - size_start) * t,
                    std::array::from_fn(|i| {
                        self.desc.color_start[i]
                            + (self.desc.color_end[i] - self.desc.color_start[i]) * t
                    }),
                    0.0,
                ),
            };
            let (frame, sheet) = match &self.desc.flipbook {
                Some(book) => (book.frame(p.age, t), book.sheet()),
                None => (0.0, [0.0, 0.0]),
            };
            ParticleInstance {
                center: self.position_of(p).to_array(),
                size,
                color,
                rotation: p.rotation + turn,
                frame,
                sheet,
                soft: self.desc.soft.max(0.0),
                stretch: self.stretch_of(p).to_array(),
            }
        })
    }

    /// How far a particle's billboard stretches behind it (Phase 41d).
    fn stretch_of(&self, particle: &Particle) -> Vec3 {
        let stretch = self.desc.stretch.max(0.0);
        if stretch == 0.0 {
            return Vec3::ZERO;
        }
        self.velocity_of(particle) * stretch
    }

    /// Each live particle as a mesh (Phase 41d): its model matrix and the appearance override
    /// its colour becomes. Both tiers place these on the CPU and draw them through the vertex
    /// path, so they are the same on both. The particles `scalability` leaves undrawn are
    /// left out; the rest keep the dither they have at full density.
    pub fn mesh_instances(
        &self,
        scalability: &crate::Scalability,
    ) -> Vec<(ackee_core::math::Mat4, crate::Appearance)> {
        let thinned = self.thinned(scalability);
        let orient = self
            .desc
            .mesh
            .as_ref()
            .map(|m| m.orient)
            .unwrap_or_default();
        self.particles
            .iter()
            .zip(self.instances())
            .enumerate()
            .filter(|(_, (p, _))| !thinned || scalability.keeps_particle(p.id))
            .map(|(i, (p, instance))| {
                let turn = match orient {
                    ParticleOrient::Tumble => {
                        // Across the way it was thrown, so a piece of debris tumbles end over
                        // end as it flies.
                        let axis = p.velocity.cross(Vec3::Y);
                        let axis = if axis.length_squared() > 1e-8 {
                            axis.normalize()
                        } else {
                            Vec3::X
                        };
                        Quat::from_axis_angle(axis, instance.rotation)
                    }
                    ParticleOrient::Velocity => {
                        let velocity = self.velocity_of(p);
                        if velocity.length_squared() > 1e-8 {
                            Quat::from_rotation_arc(Vec3::Y, velocity.normalize())
                        } else {
                            Quat::IDENTITY
                        }
                    }
                };
                let model = ackee_core::math::Mat4::from_scale_rotation_translation(
                    Vec3::splat(instance.size),
                    turn,
                    Vec3::from(instance.center),
                );
                let [r, g, b, a] = instance.color;
                let look = crate::Appearance {
                    tint: [r, g, b, 0.0],
                    opacity: a,
                    // Neighbours fading together keep different pixels.
                    dither: i as u32 % 16,
                };
                (model, look)
            })
            .collect()
    }

    /// Each live particle's birth state and age, for the compute pass, with `emitter` as its
    /// index into the emitter parameters.
    pub(crate) fn states(&self, emitter: u32) -> impl Iterator<Item = ParticleState> + '_ {
        self.particles.iter().map(move |p| {
            // A stepped particle goes to the compute pass where it is, flagged to stay there.
            let (position, velocity, placed) = match p.stepped {
                Some((position, velocity)) => (position, velocity, 1),
                None => (p.position, p.velocity, 0),
            };
            ParticleState {
                position_age: position.extend(p.age).to_array(),
                velocity_lifetime: velocity.extend(p.lifetime).to_array(),
                wind: p.wind.extend(p.rotation).to_array(),
                emitter: [emitter, placed, p.id, 0],
            }
        })
    }

    /// The emitter's simulation parameters for the compute pass.
    /// `curves` is where its baked curves start in the frame's curve buffer, or `None`.
    pub(crate) fn params(&self, curves: Option<u32>) -> EmitterParams {
        let [size_start, size_end] = self.desc.size;
        EmitterParams {
            gravity_drag: Vec3::from(self.desc.gravity)
                .extend(self.desc.drag.max(0.0))
                .to_array(),
            // z: how much its particles follow the wind (Phase 53d's volume reads it).
            size: [size_start, size_end, self.desc.wind, 0.0],
            color_start: self.desc.color_start,
            color_end: self.desc.color_end,
            curves: [curves.unwrap_or(NO_CURVES), 0, 0, 0],
            flipbook: match &self.desc.flipbook {
                Some(book) => {
                    let [packed, frames] = book.sheet();
                    [packed, frames, book.fps, f32::from(u8::from(book.blend))]
                }
                None => [0.0; 4],
            },
            look: [
                self.desc.soft.max(0.0),
                // The depth collision's response (Phase 41c), 0 for none, and its bounce.
                match &self.desc.collision {
                    Some(c) if c.depth => match c.response {
                        CollisionResponse::Bounce => 1.0,
                        CollisionResponse::Stick => 2.0,
                        CollisionResponse::Die => 3.0,
                    },
                    _ => 0.0,
                },
                self.desc
                    .collision
                    .as_ref()
                    .map_or(0.0, |c| c.bounce.clamp(0.0, 1.0)),
                self.desc.stretch.max(0.0),
            ],
        }
    }

    /// The baked curves as the compute pass reads them: the colour samples, then the size and
    /// turn samples.
    pub(crate) fn curve_rows(&self) -> Option<Vec<[f32; 4]>> {
        let tables = self.tables_now();
        let tables = tables.as_ref().as_ref()?;
        Some(
            tables
                .color
                .iter()
                .chain(&tables.size_turn)
                .copied()
                .collect(),
        )
    }
}

/// A particle's birth state, age and emitter, as the compute pass reads it.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct ParticleState {
    pub position_age: [f32; 4],
    pub velocity_lifetime: [f32; 4],
    /// xyz: the velocity the wind gives it, for the whole of its life; w: its turn at birth.
    pub wind: [f32; 4],
    /// x: its emitter; y: 1 when it is already where it is drawn (stepped on the CPU); z: its
    /// number ([`Particle::id`]), which a depth hit is read back by.
    pub emitter: [u32; 4],
}

/// What a collision does to a particle that met `surface` going `velocity`: a bounce off it
/// (keeping `bounce` of the speed into it and losing `friction` of the speed along it), a stick
/// to it, or a death on it, the same for the physics test and the depth test. Returns where
/// and how fast, for the collision sub-emitters.
fn respond(
    collision: &ParticleCollisionDesc,
    particle: &mut Particle,
    surface: ParticleHit,
    velocity: Vec3,
) -> (Vec3, Vec3) {
    let normal = surface.normal.normalize_or(Vec3::Y);
    let at = surface.point + normal * SURFACE_OFFSET;
    match collision.response {
        CollisionResponse::Bounce => {
            let into = velocity.dot(normal).min(0.0);
            let along = velocity - normal * velocity.dot(normal);
            let away = -into * collision.bounce.clamp(0.0, 1.0);
            let kept = along * (1.0 - collision.friction.clamp(0.0, 1.0));
            particle.stepped = Some((at, kept + normal * away));
        }
        CollisionResponse::Stick => {
            particle.stepped = Some((at, Vec3::ZERO));
            particle.stuck = true;
        }
        CollisionResponse::Die => {
            particle.stepped = Some((at, velocity));
            particle.age = particle.lifetime;
        }
    }
    particle.from = at;
    (at, velocity)
}

/// Light from an emitter's particles (Phase 76e): point lights through the clustered lights,
/// at most `max_lights` of the emitter's particles at once, each coloured by its particle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParticleLights {
    /// Linear RGB, times the particle's colour.
    pub color: [f32; 3],
    /// Lumens of one particle at full alpha.
    pub intensity: f32,
    /// Metres the light reaches.
    pub range: f32,
    pub max_lights: u32,
    /// Scale each light by its particle's alpha.
    pub fade_with_alpha: bool,
}

impl Component for ParticleLights {}

/// The most particle lights a frame gives the clustered lights, across every emitter: the
/// nearest to the camera are kept.
pub const PARTICLE_LIGHT_BUDGET: usize = 64;

/// One particle's light.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParticleLight {
    pub position: Vec3,
    /// Linear RGB.
    pub color: [f32; 3],
    /// Lumens.
    pub intensity: f32,
    pub range: f32,
}

/// An emitter's lights: `max_lights` of its live particles spread evenly through them in birth
/// order (so a steady fire keeps lights across its whole column rather than only its newest
/// embers), each at the particle with its colour and alpha.
pub fn emitter_lights(emitter: &ParticleEmitter, lights: &ParticleLights) -> Vec<ParticleLight> {
    let live = emitter.particles.len();
    let take = (lights.max_lights as usize).min(live);
    if take == 0 || lights.intensity <= 0.0 {
        return Vec::new();
    }
    let instances: Vec<ParticleInstance> = emitter.instances().collect();
    (0..take)
        .map(|k| {
            let index = k * live / take;
            let instance = &instances[index];
            let [r, g, b, a] = instance.color;
            let fade = if lights.fade_with_alpha {
                a.clamp(0.0, 1.0)
            } else {
                1.0
            };
            ParticleLight {
                position: Vec3::from(instance.center),
                color: [
                    lights.color[0] * r.max(0.0),
                    lights.color[1] * g.max(0.0),
                    lights.color[2] * b.max(0.0),
                ],
                intensity: lights.intensity * fade,
                range: lights.range,
            }
        })
        .filter(|l| l.intensity > 0.0)
        .collect()
}

/// Every lit emitter's lights, the nearest `budget` to `camera` kept (ties by the order they
/// were found, which is entity order).
pub fn particle_lights<'a>(
    emitters: impl Iterator<Item = (&'a ParticleEmitter, &'a ParticleLights)>,
    camera: Vec3,
    budget: usize,
) -> Vec<ParticleLight> {
    let mut all: Vec<(f32, usize, ParticleLight)> = emitters
        .flat_map(|(emitter, lights)| emitter_lights(emitter, lights))
        .enumerate()
        .map(|(i, l)| (l.position.distance_squared(camera), i, l))
        .collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    all.truncate(budget);
    all.into_iter().map(|(.., l)| l).collect()
}

/// Depth hits the compute pass records in a frame at most; more wait for a later frame, where
/// the particles that made them are still behind the surface and drawn as if they were not.
pub(crate) const MAX_DEPTH_HITS: u32 = 4096;
/// Bytes of one recorded hit (`DepthHit` in particles.wgsl), and of the count before them.
const DEPTH_HIT_SIZE: u64 = 48;
const DEPTH_HITS_HEADER: u64 = 16;

/// A frame's depth hits on their way back from the GPU: the copy, which emitter of which
/// entity each emitter index in the frame was, and whether the copy has mapped.
struct HitReadback {
    buffer: wgpu::Buffer,
    owners: Vec<Option<(ackee_ecs::Entity, u32)>>,
    state: std::sync::Arc<std::sync::atomic::AtomicU8>,
}

const HITS_WAITING: u8 = 0;
const HITS_MAPPED: u8 = 1;
const HITS_FAILED: u8 = 2;

/// Depth hits read back and waiting for the engine, shared by the renderer's two halves.
pub(crate) type DepthHitQueue =
    std::sync::Arc<std::sync::Mutex<Vec<(ackee_ecs::Entity, ParticleDepthHit)>>>;

/// [`EmitterParams::curves`] for an emitter without baked curves.
pub(crate) const NO_CURVES: u32 = u32::MAX;

/// What the compute pass needs of an emitter: `xyz` gravity and `w` drag, the size at birth and
/// death, and the colors.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct EmitterParams {
    pub gravity_drag: [f32; 4],
    pub size: [f32; 4],
    pub color_start: [f32; 4],
    pub color_end: [f32; 4],
    /// x: where its curves start in the curve buffer ([`NO_CURVES`] for none).
    pub curves: [u32; 4],
    /// The flipbook (Phase 41b): x the sheet's columns and rows packed, y the frame count
    /// (negative when it loops), z frames a second, w 1 to crossfade; all 0 for none.
    pub flipbook: [f32; 4],
    /// x: the soft fade's depth in metres (Phase 41b); y: the depth collision's response (1
    /// bounce, 2 stick, 3 die; 0 none) and z its bounce (Phase 41c); w: seconds of velocity
    /// the billboard stretches along (Phase 41d).
    pub look: [f32; 4],
}

/// What the compute pass needs of the camera for depth collision (Phase 41c).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct ParticleCamera {
    pub view_proj: [[f32; 4]; 4],
    pub inverse_view_proj: [[f32; 4]; 4],
    /// x, y: the scene depth's size in texels; z: 1 when it is bound this frame.
    pub depth: [f32; 4],
    /// The wind volume's window (Phase 53d): zero for none.
    pub wind_volume: [f32; 4],
}

impl ParticleCamera {
    /// No depth this frame: nothing collides.
    pub(crate) const NONE: Self = Self {
        view_proj: [[0.0; 4]; 4],
        inverse_view_proj: [[0.0; 4]; 4],
        depth: [0.0; 4],
        wind_volume: [0.0; 4],
    };
}

/// Whether any emitter of `emitters` collides with the frame's depth.
pub(crate) fn depth_collides(emitters: &[ParticleEmitter]) -> bool {
    emitters
        .iter()
        .any(|e| e.desc.collision.as_ref().is_some_and(|c| c.depth))
}

/// Per-particle GPU data.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ParticleInstance {
    pub center: [f32; 3],
    pub size: f32,
    pub color: [f32; 4],
    /// The billboard's turn, in radians (Phase 41a).
    pub rotation: f32,
    /// The flipbook frame: whole part the frame, fraction the crossfade to the next (Phase
    /// 41b).
    pub frame: f32,
    /// The flipbook's sheet ([`ackee_scene::format::FlipbookDesc::sheet`]); 0 for none.
    pub sheet: [f32; 2],
    /// Metres of soft fade where the particle meets the scene; 0 for none.
    pub soft: f32,
    /// How far the billboard stretches behind the particle, in metres and in the world: its
    /// velocity times [`ParticlesDesc::stretch`] (Phase 41d); zero for none.
    pub stretch: [f32; 3],
}

/// The Full tier's particle simulation: a compute pass that turns every live particle's birth
/// state and age into the instance the billboard pipeline draws.
pub(crate) struct ParticleCompute {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    states: wgpu::Buffer,
    params: wgpu::Buffer,
    /// The baked curves of the frame's emitters that have them (Phase 41a).
    curves: wgpu::Buffer,
    counts: wgpu::Buffer,
    /// The camera, for depth collision (Phase 41c).
    camera: wgpu::Buffer,
    /// Stands in for the scene depth in a frame without one.
    no_depth: wgpu::TextureView,
    /// The wind volume (Phase 53d).
    wind_volume: wgpu::TextureView,
    /// This frame's bind group, made again each frame since the depth it reads may change.
    bind_group: Option<wgpu::BindGroup>,
    particles: u32,
    /// The particles that met the depth this frame (Phase 41c): a count, then the hits.
    hits: wgpu::Buffer,
    /// Copies of it on their way back, and copies free to take the next frame's.
    readbacks: Vec<HitReadback>,
    free: Vec<wgpu::Buffer>,
    /// The copy this frame records into, from `prepare` to `start_readback`.
    recording: Option<HitReadback>,
    /// Where hits read back wait for the engine.
    queue: DepthHitQueue,
}

impl ParticleCompute {
    /// The wind volume's view (Phase 53d): what the particles drift in, where they are.
    pub(crate) fn set_wind_volume(&mut self, view: &wgpu::TextureView, _window: [f32; 4]) {
        self.wind_volume = view.clone();
    }

    pub fn new(
        device: &wgpu::Device,
        shader: &str,
        cache: Option<&wgpu::PipelineCache>,
        queue: DepthHitQueue,
    ) -> Self {
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee particle simulation layout"),
            entries: &[
                storage(0, true),
                storage(1, true),
                storage(2, false),
                storage(4, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                storage(7, false),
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
        let pipeline = Self::pipeline(device, &layout, shader, cache);
        Self {
            states: storage_buffer(device, "ackee particle states", size_of::<ParticleState>()),
            params: storage_buffer(
                device,
                "ackee particle emitters",
                size_of::<EmitterParams>(),
            ),
            curves: storage_buffer(device, "ackee particle curves", 16),
            camera: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee particle camera"),
                size: size_of::<ParticleCamera>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            no_depth: device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("ackee particle no depth"),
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
                })
                .create_view(&Default::default()),
            wind_volume: crate::wind_volume::still_air(device),
            counts: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee particle counts"),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            layout,
            pipeline,
            bind_group: None,
            particles: 0,
            hits: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee particle depth hits"),
                size: DEPTH_HITS_HEADER + DEPTH_HIT_SIZE * u64::from(MAX_DEPTH_HITS),
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            readbacks: Vec::new(),
            free: Vec::new(),
            recording: None,
            queue,
        }
    }

    fn pipeline(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        shader: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) -> wgpu::ComputePipeline {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee particle shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(shader)),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee particle simulation layout"),
            bind_group_layouts: &[Some(layout)],
            immediate_size: 0,
        });
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("ackee particle simulation"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("cs_particles"),
            compilation_options: Default::default(),
            cache,
        })
    }

    pub fn rebuild_pipeline(
        &mut self,
        device: &wgpu::Device,
        shader: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        self.pipeline = Self::pipeline(device, &self.layout, shader, cache);
    }

    /// Uploads the frame's particles and emitters, ready for [`ParticleCompute::run`].
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        instances: &wgpu::Buffer,
        generation: u64,
        states: &[ParticleState],
        params: &[EmitterParams],
        curves: &[[f32; 4]],
        camera: (&ParticleCamera, Option<&wgpu::TextureView>),
        owners: &[Option<(ackee_ecs::Entity, u32)>],
        collides: bool,
    ) {
        self.particles = states.len() as u32;
        self.recording = None;
        if states.is_empty() {
            return;
        }
        let grow = |buffer: &mut wgpu::Buffer, label, needed: usize, stride: usize| {
            let capacity = (buffer.size() as usize / stride).max(1);
            if needed > capacity {
                *buffer = storage_buffer(device, label, needed.next_power_of_two() * stride);
                return true;
            }
            false
        };
        let _ = generation;
        let _grew = grow(
            &mut self.states,
            "ackee particle states",
            states.len(),
            size_of::<ParticleState>(),
        ) | grow(
            &mut self.params,
            "ackee particle emitters",
            params.len(),
            size_of::<EmitterParams>(),
        ) | grow(
            &mut self.curves,
            "ackee particle curves",
            curves.len(),
            size_of::<[f32; 4]>(),
        );
        {
            fn entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
                wgpu::BindGroupEntry {
                    binding,
                    resource: buffer.as_entire_binding(),
                }
            }
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee particle simulation"),
                layout: &self.layout,
                entries: &[
                    entry(0, &self.states),
                    entry(1, &self.params),
                    entry(2, instances),
                    entry(3, &self.counts),
                    entry(4, &self.curves),
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(
                            camera.1.unwrap_or(&self.no_depth),
                        ),
                    },
                    entry(6, &self.camera),
                    entry(7, &self.hits),
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: wgpu::BindingResource::TextureView(&self.wind_volume),
                    },
                ],
            });
            self.bind_group = Some(group);
        }
        // The hits start from none, and come back where an emitter collides with this frame's
        // depth and a copy is free (four frames may be on their way at once).
        queue.write_buffer(
            &self.hits,
            0,
            bytemuck::cast_slice(&[0u32, MAX_DEPTH_HITS, 0, 0]),
        );
        if collides && camera.1.is_some() && self.readbacks.len() < 4 {
            let buffer = self.free.pop().unwrap_or_else(|| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("ackee particle depth hits read-back"),
                    size: self.hits.size(),
                    usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            });
            self.recording = Some(HitReadback {
                buffer,
                owners: owners.to_vec(),
                state: std::sync::Arc::new(std::sync::atomic::AtomicU8::new(HITS_WAITING)),
            });
        }
        queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(camera.0));
        queue.write_buffer(&self.states, 0, bytemuck::cast_slice(states));
        queue.write_buffer(&self.params, 0, bytemuck::cast_slice(params));
        if !curves.is_empty() {
            queue.write_buffer(&self.curves, 0, bytemuck::cast_slice(curves));
        }
        queue.write_buffer(
            &self.counts,
            0,
            bytemuck::cast_slice(&[self.particles, 0, 0, 0]),
        );
    }

    /// Places, sizes and fades this frame's particles.
    pub fn run(&self, encoder: &mut wgpu::CommandEncoder) {
        let Some(group) = &self.bind_group else {
            return;
        };
        if self.particles == 0 {
            return;
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee particle simulation"),
            timestamp_writes: crate::gpu_timing::stamp().compute(),
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.dispatch_workgroups(self.particles.div_ceil(64), 1, 1);
        drop(pass);
        if let Some(recording) = &self.recording {
            encoder.copy_buffer_to_buffer(&self.hits, 0, &recording.buffer, 0, self.hits.size());
        }
    }

    /// Maps the frame's copy of its depth hits, once the frame has been submitted.
    pub fn start_readback(&mut self) {
        let Some(recording) = self.recording.take() else {
            return;
        };
        let state = recording.state.clone();
        recording
            .buffer
            .map_async(wgpu::MapMode::Read, .., move |result| {
                let to = if result.is_ok() {
                    HITS_MAPPED
                } else {
                    HITS_FAILED
                };
                state.store(to, std::sync::atomic::Ordering::Release);
            });
        self.readbacks.push(recording);
    }

    /// Takes the hits of every frame whose copy has come back, in the order the frames were
    /// drawn and, within one, by emitter and particle (the threads record them in any order),
    /// into the queue the engine takes them from.
    pub fn poll_hits(&mut self, device: &wgpu::Device) {
        if self.readbacks.is_empty() {
            return;
        }
        let _ = device.poll(wgpu::PollType::Poll);
        while let Some(first) = self.readbacks.first() {
            let state = first.state.load(std::sync::atomic::Ordering::Acquire);
            if state == HITS_WAITING {
                break;
            }
            let readback = self.readbacks.remove(0);
            if state == HITS_MAPPED {
                let mut found = Vec::new();
                if let Ok(bytes) = readback.buffer.get_mapped_range(..) {
                    found = decode_hits(&bytes, &readback.owners);
                }
                readback.buffer.unmap();
                if let Ok(mut queue) = self.queue.lock() {
                    queue.extend(found);
                }
            }
            self.free.push(readback.buffer);
        }
    }
}

/// The hits in a read-back copy, each named by the entity and emitter it came from, sorted.
fn decode_hits(
    bytes: &[u8],
    owners: &[Option<(ackee_ecs::Entity, u32)>],
) -> Vec<(ackee_ecs::Entity, ParticleDepthHit)> {
    let words: &[u32] = bytemuck::cast_slice(bytes);
    let count = words.first().copied().unwrap_or(0).min(MAX_DEPTH_HITS) as usize;
    let stride = (DEPTH_HIT_SIZE / 4) as usize;
    let first = (DEPTH_HITS_HEADER / 4) as usize;
    let mut hits: Vec<(ackee_ecs::Entity, ParticleDepthHit)> = (0..count)
        .filter_map(|i| {
            let r = words.get(first + i * stride..first + (i + 1) * stride)?;
            let f = |k: usize| f32::from_bits(r[k]);
            let (entity, emitter) = owners.get(r[8] as usize).copied().flatten()?;
            Some((
                entity,
                ParticleDepthHit {
                    emitter,
                    id: r[3],
                    point: Vec3::new(f(0), f(1), f(2)),
                    normal: Vec3::new(f(4), f(5), f(6)),
                    age: f(7),
                },
            ))
        })
        .collect();
    hits.sort_by_key(|(entity, hit)| (entity.to_bits(), hit.emitter, hit.id));
    hits
}

fn storage_buffer(device: &wgpu::Device, label: &str, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(16) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc() -> ParticlesDesc {
        ParticlesDesc {
            rate: 10.0,
            burst: 5,
            max_particles: 12,
            lifetime: [1.0, 1.0],
            speed: [2.0, 2.0],
            direction: [0.0, 1.0, 0.0],
            spread_degrees: 0.0,
            gravity: [0.0, -1.0, 0.0],
            ..Default::default()
        }
    }

    #[test]
    fn bursts_emits_at_rate_and_respects_the_cap() {
        let mut emitter = ParticleEmitter::new(desc(), None, 1);
        let at = Transform::from_xyz(0.0, 1.0, 0.0);
        emitter.update(0.0, &at);
        assert_eq!(emitter.particles.len(), 5, "the start burst");
        emitter.update(0.25, &at);
        assert_eq!(
            emitter.particles.len(),
            7,
            "2.5 per quarter second, the half carried over"
        );
        emitter.update(0.25, &at);
        assert_eq!(emitter.particles.len(), 10);
        emitter.burst(100);
        emitter.update(0.0, &at);
        assert_eq!(emitter.particles.len(), 12, "capped");
    }

    #[test]
    fn particles_move_age_and_die() {
        let mut emitter = ParticleEmitter::new(
            ParticlesDesc {
                rate: 0.0,
                ..desc()
            },
            None,
            1,
        );
        let at = Transform::from_xyz(0.0, 1.0, 0.0);
        emitter.update(0.0, &at);
        emitter.update(0.5, &at);
        let p = emitter.particles[0];
        assert!(
            (emitter.velocity_of(&p).y - 1.5).abs() < 1e-5,
            "gravity slows the rise: {p:?}"
        );
        // 1 + 2 * 0.5 - 0.5 * 1 * 0.25
        assert!((emitter.position_of(&p).y - 1.875).abs() < 1e-5, "{p:?}");
        let instance = emitter.instances().next().unwrap();
        assert!(
            (instance.size - 0.125).abs() < 1e-5,
            "halfway between 0.2 and 0.05"
        );
        assert!((instance.color[3] - 0.5).abs() < 1e-5, "halfway faded");
        emitter.emitting = false;
        emitter.update(0.6, &at);
        assert!(emitter.particles.is_empty());
        assert!(emitter.is_finished());
    }

    #[test]
    fn emission_is_seeded_and_stays_in_the_cone() {
        let wide = ParticlesDesc {
            spread_degrees: 30.0,
            burst: 50,
            max_particles: 50,
            ..desc()
        };
        let rotated = Transform::default().looking_to(Vec3::X, Vec3::Y);
        let mut a = ParticleEmitter::new(wide.clone(), None, 9);
        let mut b = ParticleEmitter::new(wide.clone(), None, 9);
        a.update(0.0, &rotated);
        b.update(0.0, &rotated);
        assert_eq!(a.particles, b.particles, "same seed, same particles");
        let axis = rotated.rotation * Vec3::Y;
        for p in &a.particles {
            let angle = p.velocity.normalize().angle_between(axis).to_degrees();
            assert_eq!(p.age, 0.0);
            assert!(angle <= 30.01, "{angle}");
        }

        let mut flat = ParticleEmitter::new(
            ParticlesDesc {
                flat: true,
                spread_degrees: 180.0,
                ..wide
            },
            None,
            3,
        );
        flat.update(0.0, &Transform::default());
        assert!(flat.particles.iter().all(|p| p.velocity.z == 0.0));
        emitter_duration_stops();
    }

    #[test]
    fn drag_settles_at_the_terminal_speed() {
        let emitter = ParticleEmitter::new(
            ParticlesDesc {
                gravity: [0.0, -10.0, 0.0],
                drag: 2.0,
                ..desc()
            },
            None,
            1,
        );
        let start = Vec3::new(4.0, 0.0, 0.0);
        // Terminal speed is gravity / drag, reached from any start.
        let (_, late) = emitter.motion(start, Vec3::ZERO, 10.0);
        assert!((late - Vec3::new(0.0, -5.0, 0.0)).length() < 1e-3, "{late}");
        // Over a short step the motion matches a small Euler integration closely.
        let (offset, _) = emitter.motion(start, Vec3::ZERO, 0.01);
        assert!((offset - start * 0.01).length() < 1e-3, "{offset}");
        let no_drag = ParticleEmitter::new(desc(), None, 1);
        assert_eq!(
            no_drag.motion(Vec3::Y, Vec3::ZERO, 0.0),
            (Vec3::ZERO, Vec3::Y)
        );
        // The wind is a constant velocity on top of all of it, in both halves of the answer:
        // a drift of its own, and a speed neither gravity nor drag bends.
        let breeze = Vec3::new(3.0, 0.0, -1.0);
        let (drifted, blown) = emitter.motion(start, breeze, 2.0);
        let (plain, calm) = emitter.motion(start, Vec3::ZERO, 2.0);
        assert!(
            (drifted - plain - breeze * 2.0).length() < 1e-5,
            "{drifted}"
        );
        assert!((blown - calm - breeze).length() < 1e-5, "{blown}");
    }

    #[test]
    fn curves_bake_and_sample_the_same_way_on_every_tier() {
        use ackee_scene::format::{CurveDesc, GradientDesc};
        assert!(CurveTables::bake(&desc()).is_none(), "no curves, no tables");
        let curved = ParticlesDesc {
            size_curve: Some(CurveDesc::new(&[(0.0, 0.1), (0.5, 0.4), (1.0, 0.0)])),
            color_gradient: Some(GradientDesc::new(&[
                (0.0, [1.0, 0.0, 0.0, 1.0]),
                (1.0, [0.0, 0.0, 1.0, 1.0]),
            ])),
            alpha_curve: Some(CurveDesc::new(&[(0.0, 1.0), (1.0, 0.0)])),
            rotation_curve: Some(CurveDesc::new(&[(0.0, 0.0), (1.0, 90.0)])),
            ..desc()
        };
        let tables = CurveTables::bake(&curved).unwrap();
        // Read at one of the table's samples, a third of the way through life (21 of 63).
        // Between samples the table is a straight line, so the size curve's peak at exactly
        // halfway, which falls between samples 31 and 32, is drawn a little under its 0.4.
        let [size, turn, ..] = sample_table(&tables.size_turn, 21.0 / 63.0);
        assert!((size - 0.3).abs() < 1e-5 && (turn - 30.0).abs() < 1e-4);
        let [peak, ..] = sample_table(&tables.size_turn, 0.5);
        assert!(peak > 0.39 && peak < 0.4, "{peak}");
        let colour = sample_table(&tables.color, 0.25);
        assert!((colour[0] - 0.75).abs() < 1e-5 && (colour[3] - 0.75).abs() < 1e-5);
        assert_eq!(sample_table(&tables.size_turn, 1.0)[0], 0.0);
        // A curve without keys is 1; keys in any order are sorted.
        assert_eq!(CurveDesc::default().sample(0.3), 1.0);
        assert_eq!(CurveDesc::new(&[(1.0, 2.0), (0.0, 0.0)]).sample(0.5), 1.0);
    }

    #[test]
    fn stepped_particles_follow_the_closed_form_when_the_curves_are_flat() {
        use ackee_scene::format::CurveDesc;
        let plain = ParticlesDesc {
            rate: 0.0,
            drag: 0.7,
            ..desc()
        };
        let flat = ParticlesDesc {
            speed_curve: Some(CurveDesc::new(&[(0.0, 1.0)])),
            ..plain.clone()
        };
        let at = Transform::from_xyz(0.0, 1.0, 0.0);
        let mut closed = ParticleEmitter::new(plain, None, 5);
        let mut stepped = ParticleEmitter::new(flat, None, 5);
        for _ in 0..30 {
            closed.update(1.0 / 60.0, &at);
            stepped.update(1.0 / 60.0, &at);
        }
        let (a, b) = (closed.particles[0], stepped.particles[0]);
        assert!(b.stepped.is_some() && a.stepped.is_none());
        let gap = closed.position_of(&a).distance(stepped.position_of(&b));
        // A sub-step moves the particle at its velocity at the end of the sub-step, which
        // drifts from the closed form by about half the acceleration (2.4 m/s/s at birth: the
        // gravity and the drag on 2 m/s) times the sub-step times the time flown. Here that
        // is half of 2.4 times 1/120 s times 29/60 s, about 4.8 mm.
        assert!(gap < 6e-3, "within a sub-step's error: {gap}");
        // A speed curve that stops the particle stops it where it is.
        let stop = ParticlesDesc {
            rate: 0.0,
            speed_curve: Some(CurveDesc::new(&[(0.0, 0.0)])),
            gravity: [0.0, -9.8, 0.0],
            ..desc()
        };
        let mut still = ParticleEmitter::new(stop, None, 5);
        still.update(0.0, &at);
        let born = still.position_of(&still.particles[0]);
        still.update(0.4, &at);
        assert_eq!(still.position_of(&still.particles[0]), born);
    }

    #[test]
    fn turns_are_drawn_only_for_an_emitter_that_turns() {
        let at = Transform::default();
        let mut plain = ParticleEmitter::new(desc(), None, 11);
        let mut turned = ParticleEmitter::new(
            ParticlesDesc {
                rotation: [0.0, 360.0],
                ..desc()
            },
            None,
            11,
        );
        plain.update(0.0, &at);
        turned.update(0.0, &at);
        assert!(plain.particles.iter().all(|p| p.rotation == 0.0));
        assert!(turned.particles.iter().any(|p| p.rotation != 0.0));
        // The first particle is born the same either way; the turn is drawn after it.
        assert_eq!(plain.particles[0].velocity, turned.particles[0].velocity);
        assert!(
            plain
                .instances()
                .all(|i| i.rotation == 0.0 && i.frame == 0.0)
        );
    }

    /// A floor at y = 0 for the collision tests.
    fn floor(
        _: &ackee_scene::format::ParticleCollisionDesc,
        from: Vec3,
        to: Vec3,
    ) -> Option<ParticleHit> {
        if from.y >= 0.0 && to.y < 0.0 {
            let t = from.y / (from.y - to.y);
            Some(ParticleHit {
                point: from + (to - from) * t,
                normal: Vec3::Y,
            })
        } else {
            None
        }
    }

    fn falling(response: CollisionResponse) -> ParticlesDesc {
        ParticlesDesc {
            rate: 0.0,
            burst: 20,
            max_particles: 20,
            lifetime: [5.0, 5.0],
            speed: [0.0, 0.0],
            area: [1.0, 0.0, 1.0],
            gravity: [0.0, -9.8, 0.0],
            collision: Some(ackee_scene::format::ParticleCollisionDesc {
                response,
                bounce: 0.5,
                friction: 0.0,
                ..Default::default()
            }),
            ..desc()
        }
    }

    fn run(emitter: &mut ParticleEmitter, frames: u32) {
        let at = Transform::from_xyz(0.0, 1.0, 0.0);
        for _ in 0..frames {
            emitter.update(1.0 / 60.0, &at);
            emitter.collide(&floor);
        }
    }

    #[test]
    fn stretch_and_mesh_particles_follow_the_velocity() {
        use ackee_scene::format::{MeshDesc, ParticleMeshDesc};
        let thrown = |stretch, orient| ParticlesDesc {
            rate: 0.0,
            burst: 4,
            max_particles: 4,
            lifetime: [5.0, 5.0],
            speed: [3.0, 3.0],
            direction: [1.0, 0.0, 0.0],
            spread_degrees: 0.0,
            gravity: [0.0, -2.0, 0.0],
            size: [0.5, 0.5],
            stretch,
            mesh: Some(ParticleMeshDesc {
                mesh: MeshDesc::Cube,
                material: None,
                orient,
            }),
            ..Default::default()
        };
        let run = |desc| {
            let mut emitter = ParticleEmitter::new(desc, None, 3);
            for _ in 0..30 {
                emitter.update(1.0 / 60.0, &Transform::default());
            }
            emitter
        };
        // Without a stretch nothing is: an emitter as it always was.
        let plain = run(thrown(0.0, ParticleOrient::Tumble));
        assert!(plain.instances().all(|i| i.stretch == [0.0; 3]));
        // With one, the velocity times it.
        let streaked = run(thrown(0.25, ParticleOrient::Tumble));
        for (p, instance) in streaked.particles.iter().zip(streaked.instances()) {
            let want = streaked.velocity_of(p) * 0.25;
            assert!((Vec3::from(instance.stretch) - want).length() < 1e-6);
        }
        // A mesh along its velocity has its +Y there, at its size, where the billboard is.
        let along = run(thrown(0.0, ParticleOrient::Velocity));
        let meshes = along.mesh_instances(&crate::Scalability::default());
        assert_eq!(meshes.len(), 4);
        for ((model, look), (p, instance)) in meshes
            .iter()
            .zip(along.particles.iter().zip(along.instances()))
        {
            let up = model.transform_vector3(Vec3::Y);
            let velocity = along.velocity_of(p);
            assert!((up.normalize() - velocity.normalize()).length() < 1e-4);
            assert!((up.length() - 0.5).abs() < 1e-5, "scaled by its size");
            assert!((model.w_axis.truncate() - Vec3::from(instance.center)).length() < 1e-6);
            assert_eq!(look.opacity, instance.color[3]);
        }
    }

    #[test]
    fn each_particle_keeps_its_own_trail_through_births_and_deaths() {
        use ackee_scene::format::TrailDesc;
        let mut emitter = ParticleEmitter::new(
            ParticlesDesc {
                rate: 40.0,
                burst: 0,
                max_particles: 100,
                lifetime: [0.2, 0.6],
                speed: [1.0, 3.0],
                spread_degrees: 40.0,
                trail: Some(TrailDesc {
                    lifetime: 0.25,
                    min_distance: 0.02,
                    ..Default::default()
                }),
                ..Default::default()
            },
            None,
            11,
        );
        let mut deaths = false;
        for _ in 0..120 {
            let before = emitter.particles.len();
            emitter.update(1.0 / 60.0, &Transform::default());
            deaths |= emitter.particles.len() < before + 1;
            assert_eq!(emitter.trails.len(), emitter.particles.len());
            for (trail, p) in emitter.trails.iter().zip(&emitter.particles) {
                let head = trail.points().next().unwrap();
                assert_eq!(head.position, emitter.position_of(p));
                // A trail is no older than its particle.
                assert!(trail.points().all(|q| q.age <= p.age + 1e-5));
            }
        }
        assert!(deaths, "particles died along the way");
        let mut draws = crate::trails::TrailDraws::default();
        emitter.push_trails(&mut draws, &crate::Scalability::default());
        assert!(!draws.segments.is_empty());
        assert_eq!(draws.batches.len(), 1, "one texture, one blend");
    }

    #[test]
    fn particles_bounce_stick_or_die_on_what_they_hit() {
        let mut bounce = ParticleEmitter::new(falling(CollisionResponse::Bounce), None, 3);
        run(&mut bounce, 120);
        assert_eq!(bounce.particles.len(), 20);
        for p in &bounce.particles {
            assert!(
                bounce.position_of(p).y >= 0.0,
                "{:?}",
                bounce.position_of(p)
            );
        }
        let mut stick = ParticleEmitter::new(falling(CollisionResponse::Stick), None, 3);
        run(&mut stick, 60);
        assert!(stick.particles.iter().all(|p| p.stuck));
        let held: Vec<Vec3> = stick
            .particles
            .iter()
            .map(|p| stick.position_of(p))
            .collect();
        run(&mut stick, 30);
        let still: Vec<Vec3> = stick
            .particles
            .iter()
            .map(|p| stick.position_of(p))
            .collect();
        assert_eq!(held, still, "stuck particles stay put");
        assert!(held.iter().all(|p| (p.y - SURFACE_OFFSET).abs() < 1e-4));
        let mut die = ParticleEmitter::new(falling(CollisionResponse::Die), None, 3);
        run(&mut die, 60);
        assert!(die.particles.is_empty(), "all fell and died on the floor");
    }

    /// Phase 41c: a depth hit read back from the GPU does to a particle what a physics hit does
    /// (the same response for both, so the CPU tier's collisions and the Full tier's depth
    /// collisions agree): a bounce, a stick or a death, with the collision sub-emitters fired;
    /// one older than the particle's last collision, or for another emitter, is spent.
    #[test]
    fn depth_hits_do_what_physics_hits_do() {
        use ackee_scene::format::{SubEmitterDesc, SubEmitterEvent};
        for response in [
            CollisionResponse::Bounce,
            CollisionResponse::Stick,
            CollisionResponse::Die,
        ] {
            let depth = |mut desc: ParticlesDesc| {
                if let Some(c) = desc.collision.as_mut() {
                    c.physics = false;
                    c.depth = true;
                }
                desc
            };
            // Two emitters alike: one hit by the physics test, one by depth hits made from the
            // same surface at the same moment.
            let mut physics = ParticleEmitter::new(falling(response), None, 5);
            let mut by_depth = ParticleEmitter::new(depth(falling(response)), None, 5);
            let spark = ParticlesDesc {
                rate: 0.0,
                burst: 0,
                max_particles: 100,
                lifetime: [1.0, 1.0],
                emitting: false,
                ..Default::default()
            };
            by_depth.set_sub_emitters(vec![(
                SubEmitterDesc {
                    on: SubEmitterEvent::Collision,
                    particles: "spark.particles.ron".into(),
                    count: 2,
                    inherit_velocity: 0.0,
                },
                spark,
                None,
            )]);
            let at = Transform::from_xyz(0.0, 1.0, 0.0);
            // Born a metre up and falling: through the floor at 0 within half a second. The
            // depth emitter is told where the physics emitter met the floor, as the GPU would.
            for _ in 0..40 {
                physics.update(1.0 / 60.0, &at);
                by_depth.update(1.0 / 60.0, &at);
                let before: Vec<Particle> = physics.particles.clone();
                physics.collide(&floor);
                let hits: Vec<ParticleDepthHit> = physics
                    .particles
                    .iter()
                    .zip(&before)
                    .filter(|(after, before)| after != before)
                    // The age it met the floor at: a death ages it to its end.
                    .map(|(after, before)| ParticleDepthHit {
                        emitter: 0,
                        id: after.id,
                        point: after.from - Vec3::Y * SURFACE_OFFSET,
                        normal: Vec3::Y,
                        age: before.age,
                    })
                    .collect();
                // Hits for an emitter it does not have are left alone.
                by_depth.apply_depth_hits(&[ParticleDepthHit {
                    emitter: 7,
                    id: 0,
                    point: Vec3::ZERO,
                    normal: Vec3::Y,
                    age: 0.0,
                }]);
                by_depth.apply_depth_hits(&hits);
                // A hit read back again is spent.
                by_depth.apply_depth_hits(&hits);
            }
            assert_eq!(
                physics.particles.len(),
                by_depth.particles.len(),
                "{response:?}"
            );
            for (a, b) in physics.particles.iter().zip(&by_depth.particles) {
                let (pa, pb) = (physics.position_of(a), by_depth.position_of(b));
                assert!(pa.distance(pb) < 1e-3, "{response:?}: {pa} against {pb}");
                assert_eq!(a.stuck, b.stuck, "{response:?}");
            }
            match response {
                CollisionResponse::Die => assert!(by_depth.particles.is_empty()),
                CollisionResponse::Stick => {
                    assert!(by_depth.particles.iter().all(|p| p.stuck));
                }
                CollisionResponse::Bounce => assert!(
                    by_depth
                        .particles
                        .iter()
                        .all(|p| by_depth.position_of(p).y > -0.01),
                    "bounced, not through the floor"
                ),
            }
            // Each particle's hit fired two sparks, once.
            assert_eq!(by_depth.children[0].1.particles.len(), 40, "{response:?}");
        }
    }

    /// A hit read back a frame late puts a bounced particle where it met the surface and steps
    /// it on from there for the time since, as the CPU would have had it bounce then.
    #[test]
    fn a_late_depth_hit_bounces_from_where_it_happened() {
        let mut desc = falling(CollisionResponse::Bounce);
        if let Some(c) = desc.collision.as_mut() {
            c.physics = false;
            c.depth = true;
            c.bounce = 1.0;
        }
        desc.burst = 1;
        desc.area = [0.0; 3];
        let mut emitter = ParticleEmitter::new(desc, None, 1);
        let at = Transform::from_xyz(0.0, 1.0, 0.0);
        emitter.update(1.0 / 60.0, &at);
        // Free fall from 1 m: the floor at t = sqrt(2 / 9.8).
        let t_hit = (2.0f32 / 9.8).sqrt();
        while emitter.particles[0].age < t_hit + 2.0 / 60.0 {
            emitter.update(1.0 / 60.0, &at);
        }
        let id = emitter.particles[0].id;
        emitter.apply_depth_hits(&[ParticleDepthHit {
            emitter: 0,
            id,
            point: Vec3::ZERO,
            normal: Vec3::Y,
            age: t_hit,
        }]);
        let p = emitter.particles[0];
        let since = p.age - t_hit;
        let (position, velocity) = p.stepped.expect("bounced particles are stepped");
        // Going up at the speed it hit with, less what gravity took since.
        let speed = 9.8 * t_hit;
        assert!(
            (velocity.y - (speed - 9.8 * since)).abs() < 0.05,
            "{velocity}"
        );
        assert!(
            position.y > 0.0 && position.y < speed * since + 0.01,
            "{position}"
        );
        assert_eq!(p.collided_at, p.age);
    }

    /// Sub-emitters fire on birth (Phase 41c): each particle born, by the rate, a burst or a
    /// sub-emitter of its own, fires its birth sub-emitters where it is born, with its velocity
    /// as asked.
    #[test]
    fn sub_emitters_fire_on_birth() {
        use ackee_scene::format::{SubEmitterDesc, SubEmitterEvent};
        let puff = ParticlesDesc {
            rate: 0.0,
            burst: 0,
            max_particles: 500,
            lifetime: [3.0, 3.0],
            speed: [0.0, 0.0],
            area: [0.0; 3],
            emitting: false,
            ..Default::default()
        };
        let parent = ParticlesDesc {
            rate: 30.0,
            burst: 4,
            max_particles: 100,
            lifetime: [5.0, 5.0],
            speed: [2.0, 2.0],
            direction: [1.0, 0.0, 0.0],
            spread_degrees: 0.0,
            area: [0.0; 3],
            ..desc()
        };
        let mut emitter = ParticleEmitter::new(parent, None, 3);
        emitter.set_sub_emitters(vec![(
            SubEmitterDesc {
                on: SubEmitterEvent::Birth,
                particles: "puff.particles.ron".into(),
                count: 2,
                inherit_velocity: 0.5,
            },
            puff,
            None,
        )]);
        let at = Transform::from_xyz(3.0, 2.0, 1.0);
        emitter.update(1.0 / 60.0, &at);
        // The burst of four: two puffs each, where they were born, at half their velocity.
        assert_eq!(emitter.particles.len(), 4);
        let puffs = &emitter.children[0].1;
        assert_eq!(puffs.particles.len(), 8);
        for p in &puffs.particles {
            assert!(p.position.distance(Vec3::new(3.0, 2.0, 1.0)) < 1e-5);
            assert!((p.velocity - Vec3::new(1.0, 0.0, 0.0)).length() < 1e-5);
        }
        // Then the rate: thirty a second, two puffs each.
        for _ in 0..59 {
            emitter.update(1.0 / 60.0, &at);
        }
        let born = emitter.particles.len();
        assert!((33..=35).contains(&born), "{born}");
        assert_eq!(emitter.children[0].1.particles.len(), born * 2);
    }

    #[test]
    fn sub_emitters_fire_on_collision_and_death() {
        use ackee_scene::format::{SubEmitterDesc, SubEmitterEvent};
        let spark = ParticlesDesc {
            rate: 0.0,
            burst: 0,
            max_particles: 200,
            lifetime: [0.2, 0.2],
            speed: [1.0, 1.0],
            emitting: false,
            ..Default::default()
        };
        let mut emitter = ParticleEmitter::new(falling(CollisionResponse::Die), None, 9);
        emitter.set_sub_emitters(vec![
            (
                SubEmitterDesc {
                    on: SubEmitterEvent::Collision,
                    particles: "spark.particles.ron".into(),
                    count: 3,
                    inherit_velocity: 0.0,
                },
                spark.clone(),
                None,
            ),
            (
                SubEmitterDesc {
                    on: SubEmitterEvent::Death,
                    particles: "spark.particles.ron".into(),
                    count: 1,
                    inherit_velocity: 0.0,
                },
                spark,
                None,
            ),
        ]);
        assert_eq!(emitter.with_children().count(), 3);
        let at = Transform::from_xyz(0.0, 1.0, 0.0);
        let mut collisions = 0;
        let mut deaths = 0;
        for _ in 0..40 {
            emitter.update(1.0 / 60.0, &at);
            let before = emitter.children[0].1.particles.len();
            emitter.collide(&floor);
            collisions += emitter.children[0].1.particles.len() - before;
            deaths = deaths.max(emitter.children[1].1.particles.len());
        }
        assert_eq!(collisions, 60, "three sparks for each of twenty hits");
        assert!(deaths > 0, "deaths fired too");
        for p in &emitter.children[0].1.particles {
            assert!(
                (emitter.children[0].1.position_of(p).y).abs() < 0.3,
                "at the floor"
            );
        }
        assert!(!emitter.is_finished(), "the sparks are still alive");
    }

    fn emitter_duration_stops() {
        let mut emitter = ParticleEmitter::new(
            ParticlesDesc {
                duration: Some(0.5),
                ..desc()
            },
            None,
            1,
        );
        emitter.update(0.3, &Transform::default());
        assert!(emitter.emitting);
        emitter.update(0.3, &Transform::default());
        assert!(!emitter.emitting);
    }
}
