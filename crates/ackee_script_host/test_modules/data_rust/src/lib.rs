//! Phase 26's test module: data components, a module resource, systems of every kind, commands,
//! and a behaviour that reaches the data by type.
//!
//! The second variant (`ACKEE_DATA_VARIANT=b`) is what a hot reload changes into: `Health` gains
//! `armour` and puts `max` first, `Spawner.remaining` becomes an `f32`, `Lifetime` and the
//! `expire` system go, and `Tally` gains a field.
//!
//! `cap` writes through a `Marked` term, so only the rows it changes count as changed.

use ackee::PersistValue;
use ackee::prelude::*;

#[derive(Data, Clone, Copy, Default, Debug, PartialEq)]
#[repr(C)]
pub struct Velocity {
    pub value: Vec3,
}

#[cfg(not(data_variant_b))]
#[derive(Data, Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Health {
    pub hp: f32,
    #[property(replicated)]
    pub max: f32,
}

#[cfg(data_variant_b)]
#[derive(Data, Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Health {
    #[property(replicated)]
    pub max: f32,
    pub hp: f32,
    pub armour: f32,
}

impl Default for Health {
    fn default() -> Self {
        Self {
            hp: 100.0,
            max: 100.0,
            #[cfg(data_variant_b)]
            armour: 5.0,
        }
    }
}

/// Another entity, for placeholder remapping.
#[derive(Data, Clone, Copy, Default, Debug, PartialEq)]
#[repr(C)]
pub struct Target {
    pub entity: Entity,
}

/// Spawns `remaining` children through commands, one a frame. Variant b retypes the field (to
/// `f32`), which a reload cannot carry over: it takes its default.
#[cfg(not(data_variant_b))]
#[derive(Data, Clone, Copy, Default, Debug, PartialEq)]
#[repr(C)]
pub struct Spawner {
    pub remaining: u32,
}

#[cfg(data_variant_b)]
#[derive(Data, Clone, Copy, Default, Debug, PartialEq)]
#[repr(C)]
pub struct Spawner {
    pub remaining: f32,
}

#[cfg(not(data_variant_b))]
#[derive(Data, Clone, Copy, Default, Debug, PartialEq)]
#[repr(C)]
pub struct Lifetime {
    pub seconds: f32,
}

/// A level `cap` keeps at or below 1.
#[derive(Data, Clone, Copy, Default, Debug, PartialEq)]
#[repr(C)]
pub struct Charge {
    pub level: f32,
}

#[derive(Resource, Clone, Copy, Default, Debug, PartialEq)]
#[repr(C)]
pub struct Tally {
    pub changed: u32,
    pub spawned: u32,
    pub capped: u32,
    #[cfg(data_variant_b)]
    pub reloaded: u32,
}

/// A game's typed state kept across scene changes (Phase 87d): persistent, so a scene change
/// leaves it as it was where it resets `Tally`.
#[derive(Resource, Clone, Copy, Default, Debug, PartialEq)]
#[resource(persistent)]
#[repr(C)]
pub struct Totals {
    pub best: u32,
    pub runs: u32,
}

/// Moves every entity with a velocity, on the fixed step; a client re-simulates it for the
/// entities it predicts.
#[system(stage = fixed_update, predicted)]
fn integrate(ctx: &SystemCtx, mut movers: Query<(&mut Transform, &Velocity)>) {
    let dt = ctx.delta_seconds();
    for (transform, velocity) in movers.iter() {
        transform.translation += velocity.value * dt;
    }
}

/// Every entity's health runs down, in pieces across the workers.
#[system(stage = update, parallel)]
fn decay(ctx: &SystemCtx, mut healths: Query<&mut Health>) {
    let dt = ctx.delta_seconds();
    for health in healths.iter() {
        health.hp -= dt;
    }
}

/// Counts what `decay` changed, after it.
#[system(stage = update, after = "decay")]
fn count(mut tally: ResMut<Tally>, mut changed: Query<Entity, Changed<Health>>) {
    let n = changed.iter().count() as u32;
    tally.changed += n;
}

/// Caps every charge at 1, writing only the ones above it: a `Marked` term stamps a row changed
/// only when it is written through.
#[system(stage = update)]
fn cap(mut charges: Query<Marked<Charge>>) {
    for mut charge in charges.iter() {
        if charge.level > 1.0 {
            charge.level = 1.0;
        }
    }
}

/// Counts the charges changed (or added) since it last ran, after `cap`.
#[system(stage = update, after = "cap")]
fn capped(mut tally: ResMut<Tally>, mut changed: Query<Entity, Changed<Charge>>) {
    tally.capped += changed.iter().count() as u32;
}

/// Spawns one child a frame for each spawner, each targeting its spawner, and one more that
/// targets the child just spawned (a placeholder in a value).
#[system(stage = update)]
fn spawn_children(
    mut commands: Commands,
    mut tally: ResMut<Tally>,
    mut spawners: Query<(Entity, &mut Spawner)>,
) {
    for (entity, spawner) in spawners.iter() {
        #[cfg(not(data_variant_b))]
        if spawner.remaining == 0 {
            continue;
        }
        #[cfg(data_variant_b)]
        if spawner.remaining < 1.0 {
            continue;
        }
        #[cfg(not(data_variant_b))]
        {
            spawner.remaining -= 1;
        }
        #[cfg(data_variant_b)]
        {
            spawner.remaining -= 1.0;
        }
        #[cfg(not(data_variant_b))]
        let child = commands.spawn((
            Health::default(),
            Target { entity },
            Lifetime { seconds: 0.25 },
        ));
        #[cfg(data_variant_b)]
        let child = commands.spawn((Health::default(), Target { entity }));
        commands.spawn(Target { entity: child });
        tally.spawned += 2;
    }
}

#[cfg(not(data_variant_b))]
/// Despawns what has outlived its lifetime.
#[system(stage = update)]
fn expire(ctx: &SystemCtx, mut commands: Commands, mut lives: Query<(Entity, &mut Lifetime)>) {
    let dt = ctx.delta_seconds();
    for (entity, life) in lives.iter() {
        life.seconds -= dt;
        if life.seconds <= 0.0 {
            commands.despawn(entity);
        }
    }
}

/// A main-thread system: spawns through the engine API between its walks.
#[system(stage = post_update, main_thread)]
fn census(ctx: &SystemCtx, mut targets: Query<(Entity, &Target)>) {
    let mut seen = 0u32;
    for _ in targets.iter() {
        seen += 1;
    }
    if seen > 1000 {
        ctx.engine().log(ackee::LogLevel::Warn, "too many targets");
    }
}

/// A behaviour reaching data by type: halves its own entity's health on its first tick, and
/// gives itself a velocity through a deferred insert.
#[derive(Component, Default, Debug)]
pub struct Medic {
    #[property]
    pub ticks: u32,
    #[property]
    pub seen_hp: f32,
    /// `Totals.best` read back by name (Phase 87d): what the first tick persisted.
    #[property]
    pub best: i32,
}

impl Behaviour for Medic {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let me = ctx.entity();
        self.ticks += 1;
        if let Some(health) = ctx.get::<Health>(me) {
            self.seen_hp = health.hp;
        }
        if self.ticks == 1 {
            if let Some(health) = ctx.get_mut::<Health>(me) {
                health.hp *= 0.5;
            }
            ctx.insert(
                me,
                Velocity {
                    value: Vec3::new(1.0, 0.0, 0.0),
                },
            );
            if let Some(tally) = ctx.resource_mut::<Tally>() {
                tally.spawned += 1000;
            }
        }
        if self.ticks == 2 {
            // A persistent value named as a resource's field is that field (Phase 87d).
            ctx.persist("Totals.best", &PersistValue::Int(11));
            if let Some(PersistValue::Int(best)) = ctx.persisted("data_rust.Totals.best") {
                self.best = best as i32;
            }
        }
        if self.ticks == 3 {
            ctx.remove::<Velocity>(me);
        }
    }
}

/// A behaviour moving its own transform as `integrate` moves a mover's, through the transform
/// calls: the two must make the same world.
#[derive(Component, Default, Debug)]
pub struct Walker {
    #[property]
    pub velocity: Vec3,
}

impl Behaviour for Walker {
    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, step: f32) {
        let velocity = self.velocity;
        ctx.transform_mut().translation += velocity * step;
    }
}

#[ackee::functions]
impl Walker {
    /// A component's function that a data rule calls.
    #[function]
    fn scale(&mut self, factor: f32) {
        self.velocity *= factor;
    }
}

/// Adds to the pulse of the entity the rule is for, and what its event carried.
#[rule_function]
fn bump(ctx: &mut Context, amount: u32) {
    let carried: u32 = ctx
        .events()
        .iter()
        .filter_map(|e| e.data::<Ping>())
        .map(|p| p.amount)
        .sum();
    let entity = ctx.entity();
    if let Some(pulse) = ctx.get_mut::<Pulse>(entity) {
        pulse.beats += amount + carried;
    }
}

/// Counts calls for the world, with every kind of parameter a literal writes simply.
#[rule_function]
fn note(ctx: &mut Context, by: u32, loud: bool, name: &str) {
    let by = by + u32::from(loud) + name.len() as u32;
    if let Some(heard) = ctx.resource_mut::<Heard>() {
        heard.pings += by;
    }
}

/// Sends every even-numbered crowd agent to one place: a crowd's agents as data (Phase 67a).
#[system(stage = fixed_update)]
fn regroup(mut agents: Query<&mut CrowdAgentData>) {
    for agent in agents.iter() {
        if agent.slot % 2 == 0 {
            agent.goal = Vec2::new(0.0, 25.0);
        }
    }
}

/// Observes data components coming and going (Phase 66's observers on Phase 26's data): each
/// function counts its calls and keeps the entity the latest was about.
#[derive(Component, Default, Debug)]
pub struct Watcher {
    #[property]
    pub added: i32,
    #[property]
    pub removed: i32,
    #[property]
    pub subject: Entity,
}

#[ackee::functions]
impl Watcher {
    #[function]
    fn seen(&mut self, subject: Entity) {
        self.added += 1;
        self.subject = subject;
    }

    #[function]
    fn lost(&mut self, subject: Entity) {
        self.removed += 1;
        self.subject = subject;
    }
}

impl Behaviour for Watcher {}

/// What the trigger systems watch (ABI 1.58).
#[derive(Data, Clone, Copy, Default, Debug, PartialEq)]
#[repr(C)]
pub struct Pulse {
    pub beats: u32,
}

/// What a "ping" and an "echo" carry.
#[derive(Data, Clone, Copy, Default, Debug, PartialEq)]
#[repr(C)]
pub struct Ping {
    pub amount: u32,
}

/// What the trigger systems heard, and how often each ran.
#[derive(Resource, Clone, Copy, Default, Debug, PartialEq)]
#[repr(C)]
pub struct Heard {
    pub pings: u32,
    pub ping_runs: u32,
    pub amount: u32,
    pub unnamed: u32,
    pub echoes: u32,
    pub fresh: u32,
    pub beats: u32,
    pub beat_runs: u32,
    pub gone: u32,
}

/// Runs only when "ping" was raised, and answers each with an "echo" through its commands.
#[system(stage = update, on_event = "ping")]
fn on_ping(events: Events, mut heard: ResMut<Heard>, mut commands: Commands) {
    heard.ping_runs += 1;
    for event in events.iter() {
        let amount = event.data::<Ping>().map_or(0, |p| p.amount);
        heard.pings += 1;
        heard.amount += amount;
        heard.unnamed += u32::from(event.entity().is_none());
        commands.send_event(event.entity(), "echo", &Ping { amount: amount * 2 });
    }
}

#[system(stage = post_update, on_event = "echo")]
fn on_echo(events: Events, mut heard: ResMut<Heard>) {
    heard.echoes += events
        .iter()
        .filter_map(|e| e.data::<Ping>())
        .map(|p| p.amount)
        .sum::<u32>();
}

#[system(stage = update, on_added = Pulse)]
fn on_fresh(events: Events, mut heard: ResMut<Heard>) {
    heard.fresh += events.len() as u32;
}

/// Its `Changed` filter counts from its own last run, as its trigger does.
#[system(stage = update, on_changed = Pulse)]
fn on_beat(mut heard: ResMut<Heard>, mut changed: Query<&Pulse, Changed<Pulse>>) {
    heard.beat_runs += 1;
    heard.beats += changed.iter().map(|p| p.beats).sum::<u32>();
}

#[system(stage = update, on_removed = Pulse)]
fn on_gone(events: Events, mut heard: ResMut<Heard>) {
    heard.gone += events.len() as u32;
}

#[cfg(not(data_variant_b))]
ackee::module!(
    "data_rust",
    [Medic, Walker, Watcher],
    data: [Velocity, Health, Target, Spawner, Lifetime, Charge, Pulse],
    resources: [Tally, Totals, Heard],
    systems: [
        integrate, decay, count, spawn_children, expire, census, cap, capped, regroup, on_ping,
        on_echo, on_fresh, on_beat, on_gone,
    ],
    functions: [bump, note],
);

#[cfg(data_variant_b)]
ackee::module!(
    "data_rust",
    [Medic, Walker, Watcher],
    data: [Velocity, Health, Target, Spawner, Charge, Pulse],
    resources: [Tally, Totals, Heard],
    systems: [
        integrate, decay, count, spawn_children, census, cap, capped, regroup, on_ping, on_echo,
        on_fresh, on_beat, on_gone,
    ],
    functions: [note],
);
