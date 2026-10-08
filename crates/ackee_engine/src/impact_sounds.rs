//! Impact sounds (Phase 40f): a sound container for each pair of physics materials, played
//! where two bodies hit each other hard enough.
//!
//! `[[audio.impact]]` pairs two materials (the `*.physmat.ron` paths colliders name, `default`
//! for a collider that names none, `*` for any) with a container and a force threshold. The
//! physics reports a contact force event for every pair over the lowest threshold
//! ([`ackee_physics::Physics::set_impact_threshold`]), without changing the events gameplay
//! hears; each tick, every event that crossed its threshold that step plays the pair's
//! container at the moving body, louder the harder the hit:
//!
//! - **The first rule that matches** a pair, in the order the section lists them, either way
//!   round.
//! - **Rate-limited per body**: a body that made an impact sound less than `min_interval`
//!   seconds ago makes no other, so a crate rattling to rest does not machine-gun.
//! - **Volume** from 0.3 at the threshold to 1 at eight times it.
//!
//! The events come in the physics' own order and the containers draw from the sound random
//! numbers, so the same run plays the same impacts on the same ticks in C++, Rust and graphs.

use std::collections::BTreeMap;

use ackee_core::FixedTime;
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_physics::{BodyKind, Collider, Physics, RigidBody};
use ackee_scene::{GlobalTransform, Transform};

/// One `[[audio.impact]]`.
#[derive(Debug, Clone, PartialEq)]
pub struct ImpactRule {
    pub materials: [String; 2],
    pub container: String,
    pub threshold: f32,
    pub min_interval: f32,
}

impl ImpactRule {
    fn matches(&self, a: &str, b: &str) -> bool {
        let is = |want: &str, have: &str| want == "*" || want == have;
        let [x, y] = &self.materials;
        (is(x, a) && is(y, b)) || (is(x, b) && is(y, a))
    }
}

/// The project's impact rules and when each body last made a sound.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImpactSounds {
    pub rules: Vec<ImpactRule>,
    /// By entity (its bits), the fixed tick of its last impact sound.
    last: BTreeMap<u64, u64>,
}

/// A hit the physics reported this step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Impact {
    pub a: Entity,
    pub b: Entity,
    pub force: f32,
}

/// Sets up impact sounds from `[[audio.impact]]`, and the physics' threshold to the lowest.
pub fn configure(world: &mut World, sections: &[ackee_project::AudioImpactSection]) {
    let rules: Vec<ImpactRule> = sections
        .iter()
        .map(|s| ImpactRule {
            materials: s.materials.clone(),
            container: s.container.clone(),
            threshold: s.threshold.max(0.0),
            min_interval: s.min_interval.max(0.0),
        })
        .collect();
    let lowest = rules.iter().map(|r| r.threshold).reduce(f32::min);
    if let Some(physics) = world.resource_mut::<Physics>() {
        physics.set_impact_threshold(lowest);
    }
    world.insert_resource(ImpactSounds {
        rules,
        last: BTreeMap::new(),
    });
}

/// The hits among the force events from `from` on that crossed a threshold this step.
pub fn impacts(physics: &Physics, from: usize) -> Vec<Impact> {
    physics
        .force_events()
        .get(from..)
        .unwrap_or_default()
        .iter()
        .filter(|event| event.impact_started)
        .map(|event| Impact {
            a: event.a,
            b: event.b,
            force: event.total_force_magnitude,
        })
        .collect()
}

/// The material a collider names, or `default`.
fn material(world: &World, entity: Entity) -> String {
    world
        .get::<Collider>(entity)
        .and_then(|c| c.0.material.clone())
        .unwrap_or_else(|| "default".to_owned())
}

fn position(world: &World, entity: Entity) -> Option<Vec3> {
    world
        .get::<GlobalTransform>(entity)
        .map(|g| g.0.translation)
        .or_else(|| world.get::<Transform>(entity).map(|t| t.translation))
}

/// Whether an entity is (on) a body that moves: one with no body of its own is moved with the
/// body it is part of, so it counts unless it is the world's.
fn moves(world: &World, entity: Entity) -> bool {
    world
        .get::<RigidBody>(entity)
        .is_none_or(|body| body.0.kind != BodyKind::Fixed)
}

/// The volume a hit of `force` plays at for a rule of `threshold`.
pub fn volume(force: f32, threshold: f32) -> f32 {
    let over = if threshold > 0.0 {
        force / threshold
    } else {
        8.0
    };
    (0.3 + 0.7 * (over - 1.0) / 7.0).clamp(0.3, 1.0)
}

/// Plays this step's impacts, as the module says.
pub fn play(world: &mut World, impacts: &[Impact]) {
    if impacts.is_empty() {
        return;
    }
    let Some(sounds) = world.resource::<ImpactSounds>() else {
        return;
    };
    if sounds.rules.is_empty() {
        return;
    }
    let (tick, step) = world
        .resource::<FixedTime>()
        .map_or((0, 1.0 / 60.0), |t| (t.tick(), t.step_secs()));
    let mut sounds = sounds.clone();
    let mut plays = Vec::new();
    for impact in impacts {
        let (ma, mb) = (material(world, impact.a), material(world, impact.b));
        let Some(rule) = sounds.rules.iter().find(|r| r.matches(&ma, &mb)) else {
            continue;
        };
        if impact.force <= rule.threshold {
            continue;
        }
        let wait = (f64::from(rule.min_interval) / f64::from(step.max(1.0e-6))).ceil() as u64;
        let resting = |e: &Entity| {
            sounds
                .last
                .get(&e.to_bits())
                .is_some_and(|t| tick < t + wait)
        };
        if resting(&impact.a) || resting(&impact.b) {
            continue;
        }
        let at = if moves(world, impact.a) {
            impact.a
        } else {
            impact.b
        };
        let Some(at) = position(world, at) else {
            continue;
        };
        sounds.last.insert(impact.a.to_bits(), tick);
        sounds.last.insert(impact.b.to_bits(), tick);
        plays.push((
            rule.container.clone(),
            at,
            volume(impact.force, rule.threshold),
        ));
    }
    world.insert_resource(sounds);
    for (container, at, volume) in plays {
        crate::audio::play_container_at(world, &container, at, volume);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_match_either_way_round_and_wildcards_match_anything() {
        let rule = ImpactRule {
            materials: ["wood.physmat.ron".into(), "*".into()],
            container: "knock.sound.ron".into(),
            threshold: 10.0,
            min_interval: 0.1,
        };
        assert!(rule.matches("stone.physmat.ron", "wood.physmat.ron"));
        assert!(rule.matches("wood.physmat.ron", "default"));
        assert!(!rule.matches("stone.physmat.ron", "metal.physmat.ron"));
    }

    #[test]
    fn harder_hits_are_louder_up_to_eight_times_the_threshold() {
        assert_eq!(volume(50.0, 50.0), 0.3);
        assert_eq!(volume(400.0, 50.0), 1.0);
        assert_eq!(volume(4000.0, 50.0), 1.0);
        assert!(volume(100.0, 50.0) > 0.3 && volume(100.0, 50.0) < volume(200.0, 50.0));
    }
}
