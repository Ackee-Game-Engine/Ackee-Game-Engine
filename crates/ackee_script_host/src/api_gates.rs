//! ABI 1.64 engine functions (ADR 0165): gates, boxes that note which moving bodies pass them and
//! in what order.
//!
//! A gate is an entity with [`GateData`], the query term `Gate`. The rule `gates`
//! ([`update_gates`]) looks after each physics step at the way every moving body came, so a fast
//! one is not missed between two steps, and a pass is timed to a part of a step.

use std::collections::BTreeMap;

use ackee_abi_core::{OptOut, SliceOut};
use ackee_core::FixedTime;
use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{LayerMask, Physics};
use ackee_scene::Transform;
use ackee_scene::building::{GateDesc, GateProgressDesc};
use ackee_scene::hierarchy::world_transform;
use ackee_script_api::*;

use crate::api::HostState;
use crate::{from_abi_entity, to_abi_entity};

/// The event raised on a gate that was passed, with an [`AckeeGatePass`].
pub const GATE_PASS: &str = "gate.Pass";

/// A gate's data: the query term `"Gate"` ([`AckeeGateData`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GateData {
    pub half_extents: Vec3,
    pub group: u32,
    pub order: u32,
    pub flags: u32,
    pub layers: u32,
    pub passes: u32,
    pub last: AckeeEntity,
}

impl Component for GateData {}

const _: () = {
    use std::mem::offset_of;
    assert!(size_of::<GateData>() == size_of::<AckeeGateData>());
    assert!(offset_of!(GateData, last) == offset_of!(AckeeGateData, last));
    assert!(offset_of!(GateData, group) == offset_of!(AckeeGateData, group));
};

/// How far an entity has come through a group of gates.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Progress {
    /// The place of the last gate passed in order, once there is one.
    last: Option<u32>,
    passed: u32,
    rounds: u32,
    out_of_order: u32,
    round_started: f64,
    last_seconds: f64,
    last_round: f32,
    best_round: f32,
}

/// Where the bodies were a step ago, and how far each has come (a resource, while there are gates).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorldGates {
    was: BTreeMap<u64, Vec3>,
    runners: BTreeMap<(u32, u64), Progress>,
}

fn sound(half_extents: Vec3) -> bool {
    half_extents.is_finite() && half_extents.min_element() > 0.0
}

/// Makes an entity a gate, keeping what it has counted if it was one.
fn set(world: &mut World, entity: Entity, gate: GateData) -> bool {
    if !world.is_alive(entity) || !sound(gate.half_extents) {
        return false;
    }
    let was = world.get::<GateData>(entity).copied();
    let _ = world.insert(
        entity,
        GateData {
            passes: was.map_or(0, |was| was.passes),
            last: was.map_or(AckeeEntity::default(), |was| was.last),
            ..gate
        },
    );
    true
}

pub(crate) fn gate_set(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    desc: AckeeGateDesc,
) -> bool {
    let gate = GateData {
        half_extents: crate::api_gameplay::vec3_of(desc.half_extents),
        group: desc.group,
        order: desc.order,
        flags: desc.flags & ACKEE_GATE_ONE_WAY,
        layers: desc.layers,
        passes: 0,
        last: AckeeEntity::default(),
    };
    set(world, from_abi_entity(entity), gate)
}

pub(crate) fn gate_remove(_: &mut HostState, world: &mut World, entity: AckeeEntity) -> bool {
    world.remove::<GateData>(from_abi_entity(entity)).is_some()
}

/// The places there are in each group, in order.
fn orders(world: &World) -> BTreeMap<u32, Vec<u32>> {
    let mut all: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for gate in world.query_ref::<&GateData>() {
        all.entry(gate.group).or_default().push(gate.order);
    }
    for orders in all.values_mut() {
        orders.sort_unstable();
        orders.dedup();
    }
    all
}

/// The place that comes after `last`, round to the first again.
fn after(orders: &[u32], last: Option<u32>) -> Option<u32> {
    (orders.iter())
        .find(|&&order| last.is_none_or(|last| order > last))
        .or(orders.first())
        .copied()
}

pub(crate) fn gate_progress(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    group: u32,
    out: OptOut<'_, AckeeGateProgress>,
) -> bool {
    let key = (group, from_abi_entity(entity).to_bits());
    let Some(progress) =
        (world.resource::<WorldGates>()).and_then(|gates| gates.runners.get(&key).copied())
    else {
        return false;
    };
    let orders = orders(world);
    let next = (orders.get(&group)).and_then(|orders| after(orders, progress.last));
    out.set(AckeeGateProgress {
        next: next.unwrap_or(0),
        passed: progress.passed,
        rounds: progress.rounds,
        out_of_order: progress.out_of_order,
        round_started: progress.round_started,
        last_seconds: progress.last_seconds,
        last_round: progress.last_round,
        best_round: progress.best_round,
    });
    true
}

pub(crate) fn gate_standings(
    _: &mut HostState,
    world: &mut World,
    group: u32,
    out: SliceOut<'_, AckeeEntity>,
) -> u32 {
    let Some(gates) = world.resource::<WorldGates>() else {
        return 0;
    };
    let mut all: Vec<(Entity, Progress)> = (gates.runners)
        .range((group, 0)..=(group, u64::MAX))
        .map(|((_, bits), progress)| (Entity::from_bits(*bits), *progress))
        .filter(|(entity, _)| world.is_alive(*entity))
        .collect();
    // Stable, so those that are level are in their entities' order.
    all.sort_by(|(_, a), (_, b)| {
        (b.passed.cmp(&a.passed)).then(a.last_seconds.total_cmp(&b.last_seconds))
    });
    out.fill(all.iter().map(|(entity, _)| to_abi_entity(*entity)));
    all.len() as u32
}

pub(crate) fn gate_reset(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    group: u32,
) -> bool {
    let Some(gates) = world.resource_mut::<WorldGates>() else {
        return false;
    };
    let only = (entity.generation != 0).then(|| from_abi_entity(entity).to_bits());
    let before = gates.runners.len();
    (gates.runners).retain(|(g, bits), _| *g != group || only.is_some_and(|only| only != *bits));
    gates.runners.len() != before
}

/// Seconds of fixed steps since the game began.
fn now(world: &World) -> (f64, f64) {
    (world.resource::<FixedTime>()).map_or((0.0, 1.0 / 60.0), |time| {
        let step = time.step().as_secs_f64();
        (time.tick() as f64 * step, step)
    })
}

/// When a way from `a` to `b`, in a gate's own space, comes into its box: a share of the way;
/// `None` for one that does not, or that was in it already.
fn enters(a: Vec3, b: Vec3, half: Vec3) -> Option<f32> {
    let (mut from, mut to) = (0.0f32, 1.0f32);
    let mut outside = false;
    for axis in 0..3 {
        let (a, b, half) = (a[axis], b[axis], half[axis]);
        outside |= a.abs() > half;
        let way = b - a;
        if way == 0.0 {
            if a.abs() > half {
                return None;
            }
            continue;
        }
        let (near, far) = ((-half - a) / way, (half - a) / way);
        from = from.max(near.min(far));
        to = to.min(near.max(far));
    }
    (outside && from <= to).then_some(from)
}

/// The rule `gates`: notes what came through since the last step, and raises `gate.Pass`. A
/// system, after the physics step.
pub fn update_gates(world: &mut World) {
    let gates: Vec<(Entity, GateData)> = {
        let mut gates: Vec<_> = (world.query_ref::<(Entity, &GateData)>())
            .filter(|(_, gate)| sound(gate.half_extents))
            .map(|(entity, gate)| (entity, *gate))
            .collect();
        gates.sort_unstable_by_key(|(entity, _)| entity.to_bits());
        gates
    };
    if gates.is_empty() {
        // Who came how far is kept: a game may take its gates away and put them back.
        if let Some(known) = world.resource_mut::<WorldGates>() {
            known.was.clear();
        }
        return;
    }
    ackee_core::profile_scope!("gates");
    let (now, step) = now(world);
    let layers = |gate: &GateData| match gate.layers {
        0 => u32::MAX,
        layers => layers,
    };
    let wanted = gates.iter().fold(0, |all, (_, gate)| all | layers(gate));
    let Some(physics) = world.resource::<Physics>() else {
        return;
    };
    let placed: Vec<(Entity, GateData, Transform, Vec<u64>)> = (gates.into_iter())
        .filter_map(|(entity, gate)| {
            let at = world_transform(world, entity)?;
            // Asked of the physics once for all gates that take every layer that is wanted.
            let only = match layers(&gate) & wanted == wanted {
                true => Vec::new(),
                false => (physics.moving_bodies(LayerMask(layers(&gate))).iter())
                    .map(|(entity, _)| entity.to_bits())
                    .collect(),
            };
            Some((entity, gate, at, only))
        })
        .collect();
    let bodies: Vec<(Entity, Vec3, f32)> = (physics.moving_bodies(LayerMask(wanted)).into_iter())
        .filter_map(|(entity, velocity)| {
            let (at, _) = physics.body_pose(entity)?;
            Some((entity, at, velocity.length()))
        })
        .collect();
    let mut known = world.remove_resource::<WorldGates>().unwrap_or_default();
    known
        .was
        .retain(|bits, _| world.is_alive(Entity::from_bits(*bits)));
    (known.runners).retain(|(_, bits), _| world.is_alive(Entity::from_bits(*bits)));
    // Each pass: when, which gate, who, and whether backwards.
    let mut passes: Vec<(f32, usize, Entity, bool)> = Vec::new();
    for (entity, at, speed) in bodies {
        let Some(was) = known.was.insert(entity.to_bits(), at) else {
            continue;
        };
        // One that was put somewhere else did not come through what is between.
        let far = speed * step as f32 * 1.5 + 1.0;
        if was == at || was.distance_squared(at) > far * far {
            continue;
        }
        for (index, (gate, data, place, only)) in placed.iter().enumerate() {
            let counts =
                layers(data) & wanted == wanted || only.binary_search(&entity.to_bits()).is_ok();
            if *gate == entity || !counts {
                continue;
            }
            let turn = place.rotation.inverse();
            let (a, b) = (
                turn * (was - place.translation),
                turn * (at - place.translation),
            );
            if let Some(when) = enters(a, b, data.half_extents) {
                passes.push((when, index, entity, b.z > a.z));
            }
        }
    }
    if passes.is_empty() {
        world.insert_resource(known);
        return;
    }
    // In the order they happened; the sort keeps those of the same moment as they were found.
    passes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let orders = orders(world);
    let mut raised = Vec::new();
    for (when, index, entity, backwards) in passes {
        let (gate, data, ..) = &placed[index];
        let seconds = now + (f64::from(when) - 1.0) * step;
        let runner = (known.runners)
            .entry((data.group, entity.to_bits()))
            .or_default();
        let places = orders.get(&data.group).map_or(&[][..], Vec::as_slice);
        let wrong_way = backwards && data.flags & ACKEE_GATE_ONE_WAY != 0;
        let mut flags = if backwards { ACKEE_GATE_BACKWARDS } else { 0 };
        if !wrong_way && after(places, runner.last) == Some(data.order) {
            flags |= ACKEE_GATE_IN_ORDER;
            if places.first() == Some(&data.order) {
                if runner.last.is_some() {
                    flags |= ACKEE_GATE_ROUND;
                    runner.rounds += 1;
                    runner.last_round = (seconds - runner.round_started) as f32;
                    if runner.best_round == 0.0 || runner.last_round < runner.best_round {
                        runner.best_round = runner.last_round;
                    }
                }
                runner.round_started = seconds;
            }
            runner.last = Some(data.order);
            runner.passed += 1;
            runner.last_seconds = seconds;
        } else {
            runner.out_of_order += 1;
        }
        raised.push((
            *gate,
            AckeeGatePass {
                entity: to_abi_entity(entity),
                seconds,
                group: data.group,
                order: data.order,
                flags,
                rounds: runner.rounds,
            },
        ));
    }
    world.insert_resource(known);
    for (gate, pass) in raised {
        if let Some(data) = world.get_mut::<GateData>(gate) {
            data.passes = data.passes.wrapping_add(1);
            data.last = pass.entity;
        }
        world.send_event(Some(gate), GATE_PASS, &bytes(&pass));
    }
}

/// An [`AckeeGatePass`] as an event carries it.
fn bytes(pass: &AckeeGatePass) -> [u8; size_of::<AckeeGatePass>()] {
    let mut out = [0; size_of::<AckeeGatePass>()];
    out[0..4].copy_from_slice(&pass.entity.index.to_ne_bytes());
    out[4..8].copy_from_slice(&pass.entity.generation.to_ne_bytes());
    out[8..16].copy_from_slice(&pass.seconds.to_ne_bytes());
    out[16..20].copy_from_slice(&pass.group.to_ne_bytes());
    out[20..24].copy_from_slice(&pass.order.to_ne_bytes());
    out[24..28].copy_from_slice(&pass.flags.to_ne_bytes());
    out[28..32].copy_from_slice(&pass.rounds.to_ne_bytes());
    out
}

/// Moves where the bodies were with the world's origin: `delta` is subtracted.
pub fn shift_gates(world: &mut World, delta: Vec3) {
    if let Some(gates) = world.resource_mut::<WorldGates>() {
        gates.was.values_mut().for_each(|at| *at -= delta);
    }
}

/// Forgets every pass, with the scene they were made in.
pub fn clear_gates(world: &mut World) {
    world.remove_resource::<WorldGates>();
}

// ----- Scenes and saves -----------------------------------------------------------------------

/// What a scene says of an entity's gate, as it is now.
pub fn save_gate(world: &World, entity: Entity) -> Option<GateDesc> {
    let gate = world.get::<GateData>(entity)?;
    Some(GateDesc {
        half_extents: gate.half_extents.to_array(),
        group: gate.group,
        order: gate.order,
        one_way: gate.flags & ACKEE_GATE_ONE_WAY != 0,
        layers: gate.layers,
    })
}

/// Makes an entity the gate its scene says. Whether its size is one.
pub fn load_gate(world: &mut World, entity: Entity, desc: &GateDesc) -> bool {
    let gate = GateData {
        half_extents: Vec3::from_array(desc.half_extents),
        group: desc.group,
        order: desc.order,
        flags: if desc.one_way { ACKEE_GATE_ONE_WAY } else { 0 },
        layers: desc.layers,
        passes: 0,
        last: AckeeEntity::default(),
    };
    set(world, entity, gate)
}

/// How far an entity has come, for a save.
pub fn save_gate_progress(world: &World, entity: Entity) -> Option<Vec<GateProgressDesc>> {
    let gates = world.resource::<WorldGates>()?;
    let (now, _) = now(world);
    let all: Vec<GateProgressDesc> = (gates.runners.iter())
        .filter(|((_, bits), _)| *bits == entity.to_bits())
        .filter_map(|((group, _), p)| {
            Some(GateProgressDesc {
                group: *group,
                last: p.last?,
                passed: p.passed,
                rounds: p.rounds,
                out_of_order: p.out_of_order,
                round_age: now - p.round_started,
                last_age: now - p.last_seconds,
                last_round: p.last_round,
                best_round: p.best_round,
            })
        })
        .collect();
    (!all.is_empty()).then_some(all)
}

/// Puts back how far it had come.
pub fn load_gate_progress(world: &mut World, entity: Entity, saved: &[GateProgressDesc]) {
    let (now, _) = now(world);
    let mut gates = world.remove_resource::<WorldGates>().unwrap_or_default();
    for p in saved {
        gates.runners.insert(
            (p.group, entity.to_bits()),
            Progress {
                last: Some(p.last),
                passed: p.passed,
                rounds: p.rounds,
                out_of_order: p.out_of_order,
                round_started: now - p.round_age,
                last_seconds: now - p.last_age,
                last_round: p.last_round,
                best_round: p.best_round,
            },
        );
    }
    world.insert_resource(gates);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_way_enters_a_box_once() {
        let half = Vec3::new(5.0, 3.0, 0.1);
        // Right through in one step, either way.
        let (a, b) = (Vec3::new(0.0, 0.0, 2.0), Vec3::new(0.0, 0.0, -2.0));
        assert!((enters(a, b, half).expect("through") - 0.475).abs() < 1e-6);
        assert!(enters(b, a, half).is_some());
        // Beside it, short of it, and out of it from within.
        assert_eq!(enters(a + Vec3::X * 6.0, b + Vec3::X * 6.0, half), None);
        assert_eq!(enters(a, Vec3::Z, half), None);
        assert_eq!(enters(Vec3::ZERO, b, half), None);
    }

    #[test]
    fn places_come_round() {
        assert_eq!(after(&[2, 5, 9], None), Some(2));
        assert_eq!(after(&[2, 5, 9], Some(5)), Some(9));
        assert_eq!(after(&[2, 5, 9], Some(9)), Some(2));
        // The gate it passed last is gone.
        assert_eq!(after(&[2, 9], Some(5)), Some(9));
        assert_eq!(after(&[], None), None);
    }
}
