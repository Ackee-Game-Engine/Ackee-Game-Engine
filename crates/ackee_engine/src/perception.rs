//! Perception (Phase 45c): what agents see, hear and feel, remembered for a while and handed
//! to their blackboards.
//!
//! An entity with a `perception` section gets a [`Perceiver`]; one with a `perceivable` section
//! is a [`Perceivable`] its sight can find. Once a fixed step, at
//! [`PERCEPTION`](crate::game::labels::PERCEPTION) -- after the scripts' fixed tick, before the
//! behaviour trees that read the result -- every perceiver:
//!
//! - **sees** each perceivable of a team it perceives that is within its range, inside its cone
//!   and in line of sight: a ray from its eye to the target's look point, on the sight's
//!   layers, that reaches the target before anything else;
//! - **hears** each noise made since the last step whose loudness, scaled by its sensitivity,
//!   reaches it. A positional sound played through Phase 40's calls is a noise as loud as its
//!   `max_distance × volume`, from no one; gameplay reports noises with an instigator and a
//!   loudness of its own ([`report_noise`]);
//! - **feels** damage reported against it ([`report_damage`]), which names who did it.
//!
//! Each stimulus is remembered by its source for the perceiver's `memory` seconds after it was
//! last sensed. The source it is most aware of -- sensed most recently, then by sense (damage,
//! sight, hearing), then nearest, then lowest entity -- goes into `target_key` and where it was
//! sensed into `location_key`; a noise from no one only moves `location_key`.
//!
//! **Determinism.** The lines of sight are cast in parallel, but the work is laid out in entity
//! order and its results come back in that order (see [`ackee_core::tasks::par_map`]), and
//! everything else is a serial walk in entity order, so a step perceives the same at one thread
//! and many.

use std::collections::BTreeMap;

use ackee_core::FixedTime;
use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{LayerMask, Physics};
use ackee_scene::ai::{PerceivableDesc, PerceptionDesc};
use ackee_scene::hierarchy::world_transform;

use crate::blackboard::{Blackboard, BlackboardValue};

/// A sense.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sense {
    Hearing,
    Sight,
    Damage,
}

/// What a perceiver remembers of one source.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stimulus {
    /// Who: an entity, or `None` for a noise from no one.
    pub source: Option<Entity>,
    pub sense: Sense,
    /// Where it was last sensed.
    pub location: Vec3,
    /// How far away it was then, metres.
    pub distance: f32,
    /// The perceiver's clock when it was last sensed, seconds.
    pub sensed_at: f64,
}

/// An agent's senses and memory.
#[derive(Debug, Clone, PartialEq)]
pub struct Perceiver {
    pub desc: PerceptionDesc,
    /// Stimuli by source's entity bits; 0 is the noises from no one.
    memory: BTreeMap<u64, Stimulus>,
    time: f64,
}

impl Component for Perceiver {}

impl Perceiver {
    /// Moves what it remembers by `-delta` (a floating origin's rebase, Phase 55c).
    pub fn shift_origin(&mut self, delta: Vec3) {
        for stimulus in self.memory.values_mut() {
            stimulus.location -= delta;
        }
    }

    pub fn new(desc: PerceptionDesc) -> Self {
        Self {
            desc,
            memory: BTreeMap::new(),
            time: 0.0,
        }
    }

    /// What it remembers, by source's entity bits.
    pub fn stimuli(&self) -> impl Iterator<Item = &Stimulus> {
        self.memory.values()
    }

    /// What it remembers of `source`.
    pub fn stimulus(&self, source: Entity) -> Option<&Stimulus> {
        self.memory.get(&source.to_bits())
    }

    /// The entity it is most aware of.
    pub fn target(&self) -> Option<&Stimulus> {
        self.memory
            .values()
            .filter(|s| s.source.is_some())
            .max_by(|a, b| awareness(a, b))
    }

    /// Forgets everything.
    pub fn forget(&mut self) {
        self.memory.clear();
    }
}

/// Orders stimuli by how aware a perceiver is of them, least first: when sensed, then by sense,
/// then nearer, then lower entity.
fn awareness(a: &Stimulus, b: &Stimulus) -> std::cmp::Ordering {
    a.sensed_at
        .total_cmp(&b.sensed_at)
        .then(a.sense.cmp(&b.sense))
        .then(b.distance.total_cmp(&a.distance))
        .then_with(|| {
            let bits = |s: &Stimulus| s.source.map_or(0, Entity::to_bits);
            bits(b).cmp(&bits(a))
        })
}

/// Something sight can find.
#[derive(Debug, Clone, PartialEq)]
pub struct Perceivable {
    pub team: String,
    pub height: f32,
}

impl Component for Perceivable {}

impl Perceivable {
    pub fn from_desc(desc: &PerceivableDesc) -> Self {
        Self {
            team: desc.team.clone(),
            height: desc.height,
        }
    }
}

/// A noise made since the last fixed step.
#[derive(Debug, Clone, PartialEq)]
pub struct Noise {
    pub position: Vec3,
    /// How far it carries to a perceiver of sensitivity 1, metres.
    pub loudness: f32,
    pub instigator: Option<Entity>,
}

/// Damage reported since the last fixed step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DamageEvent {
    pub victim: Entity,
    pub instigator: Option<Entity>,
    pub amount: f32,
}

/// What perception has not yet taken: the noises and damage since the last fixed step.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stimuli {
    pub noises: Vec<Noise>,
    pub damage: Vec<DamageEvent>,
}

fn stimuli(world: &mut World) -> &mut Stimuli {
    if world.resource::<Stimuli>().is_none() {
        world.insert_resource(Stimuli::default());
    }
    world.resource_mut::<Stimuli>().expect("inserted above")
}

/// Makes a noise agents can hear, `loudness` metres loud, from `instigator` if anyone.
pub fn report_noise(world: &mut World, position: Vec3, loudness: f32, instigator: Option<Entity>) {
    if loudness > 0.0 && position.is_finite() {
        stimuli(world).noises.push(Noise {
            position,
            loudness,
            instigator,
        });
    }
}

/// Tells `victim`'s perception it was hurt, by `instigator` if anyone.
pub fn report_damage(world: &mut World, victim: Entity, instigator: Option<Entity>, amount: f32) {
    stimuli(world).damage.push(DamageEvent {
        victim,
        instigator,
        amount,
    });
}

/// How far up from its origin an agent's eye is when it has no sight.
const DEFAULT_EYE: f32 = 1.6;

/// The rays stop this far short of the target's look point, so the target's own surface does
/// not count as what is in the way when its collider is on a blocking layer.
const LOOK_SLACK: f32 = 0.05;

struct Agent {
    entity: Entity,
    eye: Vec3,
    forward: Vec3,
    team: Option<String>,
}

struct Target {
    entity: Entity,
    origin: Vec3,
    look: Vec3,
    team: String,
}

/// Whether `agent` perceives a source on `team`: its list, or every team but its own.
fn perceives(desc: &PerceptionDesc, own: Option<&str>, team: &str) -> bool {
    if desc.teams.is_empty() {
        own != Some(team)
    } else {
        desc.teams.iter().any(|t| t == team)
    }
}

/// The fixed-step system: see the module.
pub fn update_perception(world: &mut World) {
    let taken = world
        .resource_mut::<Stimuli>()
        .map(std::mem::take)
        .unwrap_or_default();
    if world
        .resource::<ackee_net::NetRole>()
        .is_some_and(|r| !r.has_authority())
    {
        return;
    }
    let step = world
        .resource::<FixedTime>()
        .map_or(0.0, FixedTime::step_secs);
    let mut perceivers: Vec<Entity> = world
        .query_ref::<(Entity, &Perceiver)>()
        .map(|(e, _)| e)
        .collect();
    if perceivers.is_empty() {
        return;
    }
    perceivers.sort_by_key(|e| e.index());
    let mut targets: Vec<Target> = world
        .query_ref::<(Entity, &Perceivable)>()
        .filter_map(|(entity, p)| {
            let at = world_transform(world, entity)?.translation;
            Some(Target {
                entity,
                origin: at,
                look: at + Vec3::Y * p.height,
                team: p.team.clone(),
            })
        })
        .collect();
    targets.sort_by_key(|t| t.entity.index());
    let agents: Vec<(Agent, PerceptionDesc)> = perceivers
        .iter()
        .filter_map(|&entity| {
            let transform = world_transform(world, entity)?;
            let desc = world.get::<Perceiver>(entity)?.desc.clone();
            let eye = desc.sight.as_ref().map_or(DEFAULT_EYE, |s| s.eye_height);
            Some((
                Agent {
                    entity,
                    eye: transform.translation + Vec3::Y * eye,
                    forward: transform.forward(),
                    team: world.get::<Perceivable>(entity).map(|p| p.team.clone()),
                },
                desc,
            ))
        })
        .collect();

    // Sight: every (agent, target) pair in range and in the cone, in entity order, then one
    // ray each.
    let physics = world.resource::<Physics>();
    let mut pairs: Vec<(usize, usize, LayerMask)> = Vec::new();
    for (a, (agent, desc)) in agents.iter().enumerate() {
        let Some(sight) = &desc.sight else {
            continue;
        };
        let mask = match (&physics, sight.layers.is_empty()) {
            (Some(physics), false) => {
                let names: Vec<&str> = sight.layers.iter().map(String::as_str).collect();
                physics.collision_layers().mask(&names)
            }
            _ => LayerMask::ALL,
        };
        let half_cos = (sight.angle.clamp(0.0, 360.0).to_radians() * 0.5).cos();
        for (t, target) in targets.iter().enumerate() {
            if target.entity == agent.entity
                || !perceives(desc, agent.team.as_deref(), &target.team)
            {
                continue;
            }
            let offset = target.look - agent.eye;
            let distance = offset.length();
            if distance > sight.range {
                continue;
            }
            let within = sight.angle >= 360.0
                || distance <= f32::EPSILON
                || agent.forward.dot(offset / distance) >= half_cos;
            if within {
                pairs.push((a, t, mask));
            }
        }
    }
    let seen: Vec<bool> = {
        let rays: Vec<(Vec3, Vec3, Entity, Entity, LayerMask)> = pairs
            .iter()
            .map(|&(a, t, mask)| {
                let (agent, target) = (&agents[a].0, &targets[t]);
                (agent.eye, target.look, agent.entity, target.entity, mask)
            })
            .collect();
        match physics {
            // Before the physics' first step the scene's colliders are not in the world the
            // rays search, so a wall would be seen through and the sighting remembered: nothing
            // is seen until they are.
            Some(physics) if !physics.has_stepped() => vec![false; rays.len()],
            Some(physics) => {
                // Perception runs before this tick's physics step, so a wall spawned or
                // streamed in since the last one isn't in the world the rays search either:
                // those are asked separately, and block as the walls they are.
                let pending = if rays.is_empty() {
                    ackee_physics::PendingColliders::default()
                } else {
                    physics.pending_colliders(world)
                };
                ackee_core::tasks::par_map(rays, |(from, to, me, them, mask)| {
                    let offset = to - from;
                    let distance = offset.length();
                    if distance <= LOOK_SLACK {
                        return true;
                    }
                    let clear = match physics.raycast_layers(
                        from,
                        offset,
                        distance - LOOK_SLACK,
                        Some(me),
                        mask,
                    ) {
                        None => true,
                        Some(hit) => hit.entity == them,
                    };
                    let short = from + offset * ((distance - LOOK_SLACK) / distance);
                    clear && (pending.is_empty() || !pending.blocks(from, short, mask, &[me, them]))
                })
            }
            None => vec![true; rays.len()],
        }
    };

    for (a, (agent, desc)) in agents.iter().enumerate() {
        let Some(perceiver) = world.get_mut::<Perceiver>(agent.entity) else {
            continue;
        };
        perceiver.time += f64::from(step);
        let now = perceiver.time;
        let mut sense = |source: Option<Entity>, sense: Sense, location: Vec3, distance: f32| {
            let key = source.map_or(0, Entity::to_bits);
            let fresh = Stimulus {
                source,
                sense,
                location,
                distance,
                sensed_at: now,
            };
            // Within a step, the stronger sense wins.
            match perceiver.memory.get(&key) {
                Some(old) if old.sensed_at == now && old.sense > sense => {}
                _ => {
                    perceiver.memory.insert(key, fresh);
                }
            }
        };
        for (pair, &(pa, t, _)) in pairs.iter().enumerate() {
            if pa == a && seen[pair] {
                let target = &targets[t];
                let distance = (target.look - agent.eye).length();
                sense(Some(target.entity), Sense::Sight, target.origin, distance);
            }
        }
        if let Some(hearing) = &desc.hearing {
            for noise in &taken.noises {
                if noise.instigator == Some(agent.entity) {
                    continue;
                }
                let distance = (noise.position - agent.eye).length();
                if distance > noise.loudness * hearing.sensitivity {
                    continue;
                }
                // A noise from someone is heard only from a team the agent perceives.
                let team = noise.instigator.map(|e| {
                    targets
                        .iter()
                        .find(|t| t.entity == e)
                        .map(|t| t.team.as_str())
                });
                if let Some(team) = team
                    && !team.is_some_and(|team| perceives(desc, agent.team.as_deref(), team))
                {
                    continue;
                }
                sense(noise.instigator, Sense::Hearing, noise.position, distance);
            }
        }
        if desc.damage {
            for hit in taken.damage.iter().filter(|d| d.victim == agent.entity) {
                let location = hit
                    .instigator
                    .and_then(|e| targets.iter().find(|t| t.entity == e))
                    .map_or(agent.eye, |t| t.origin);
                let distance = (location - agent.eye).length();
                sense(hit.instigator, Sense::Damage, location, distance);
            }
        }
        let memory = f64::from(desc.memory.max(0.0));
        perceiver
            .memory
            .retain(|_, s| now - s.sensed_at <= memory + 1e-9);
    }

    // The blackboards, once everyone has perceived.
    for (agent, desc) in &agents {
        if desc.target_key.is_none() && desc.location_key.is_none() {
            continue;
        }
        let Some(perceiver) = world.get::<Perceiver>(agent.entity) else {
            continue;
        };
        let target = perceiver.target().copied();
        let noise = perceiver.memory.get(&0).copied();
        let location = match (target, noise) {
            (Some(t), Some(n)) => Some(if awareness(&n, &t).is_gt() { n } else { t }.location),
            (Some(t), None) => Some(t.location),
            (None, Some(n)) => Some(n.location),
            (None, None) => None,
        };
        let Some(board) = world.get_mut::<Blackboard>(agent.entity) else {
            continue;
        };
        if let Some(key) = &desc.target_key {
            let bits = target.and_then(|t| t.source).map_or(0, Entity::to_bits);
            board.set(key, BlackboardValue::Entity(bits));
        }
        if let Some(key) = &desc.location_key
            && let Some(location) = location
        {
            board.set(key, BlackboardValue::Vector(location.to_array()));
        }
    }
}

/// What an entity remembers, most aware first.
pub fn perceived(world: &World, entity: Entity) -> Vec<Stimulus> {
    let Some(perceiver) = world.get::<Perceiver>(entity) else {
        return Vec::new();
    };
    let mut all: Vec<Stimulus> = perceiver.stimuli().copied().collect();
    all.sort_by(|a, b| awareness(b, a));
    all
}

/// Whether `entity` remembers `source`, and by which sense.
pub fn perceives_entity(world: &World, entity: Entity, source: Entity) -> Option<Sense> {
    world
        .get::<Perceiver>(entity)?
        .stimulus(source)
        .map(|s| s.sense)
}
