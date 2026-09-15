//! Lag compensation in networked play: a server judges a client's shot against where
//! things were in the world that client was showing.
//!
//! After every simulated tick the server records the pose of every replicated entity with
//! a rigid body or a character controller (its hitboxes are that body's colliders) in a
//! [`PoseHistory`] of the last
//! quarter second. Clients put the server tick they were showing in each input command and
//! each `server` RPC they send. Two things then rewind:
//! - a client's `server` RPC runs with physics ray casts seeing those bodies where they
//!   were at the call's view tick, so hitscan written in gameplay code is compensated
//!   without asking;
//! - [`raycast_as_seen_by`] casts a ray as a given client saw the world when it made the
//!   command for the tick being simulated, for engine code and input-driven shots.
//!
//! Rewinding never reaches further back than the history, and never moves the shooter's
//! own body, the simulation or anything but ray casts.

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_net::{PeerId, Pose, Replicated};
use ackee_physics::{CharacterController, Physics, RayHit, RigidBody};
use ackee_scene::hierarchy::world_transform;

use super::ServerSession;

/// Counts of rewound queries, for stats overlays and tests.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LagStats {
    /// Queries run against a rewound world.
    pub rewinds: u64,
    /// Of those, ones whose view tick was further back than the history and was clamped.
    pub clamped: u64,
    /// The latest rewind, in ticks behind the present.
    pub last_ticks_back: f64,
}

/// Server, after each simulated tick: records where the hittable entities are.
pub(super) fn record(world: &mut World) {
    let Some(session) = world.resource::<ServerSession>() else {
        return;
    };
    let tick = session.session.tick();
    // Bodies and characters: anything a shot can hit that moves.
    let poses: Vec<(Entity, Pose)> = world
        .query_ref::<(Entity, &Replicated)>()
        .filter(|(entity, _)| {
            world.has::<RigidBody>(*entity) || world.has::<CharacterController>(*entity)
        })
        .filter_map(|(entity, _)| {
            let transform = world_transform(world, entity)?;
            Some((
                entity,
                Pose {
                    translation: transform.translation,
                    rotation: transform.rotation,
                    scale: transform.scale,
                },
            ))
        })
        .collect();
    if let Some(session) = world.resource_mut::<ServerSession>() {
        session.hitboxes.record(tick, poses);
    }
}

/// Sets physics ray casts to see the recorded bodies at `view_tick` (clamped to the
/// history), except `shooter`. Returns the tick used; `None` without a server or history.
pub(super) fn rewind(world: &mut World, view_tick: f64, shooter: Option<Entity>) -> Option<f64> {
    let session = world.resource::<ServerSession>()?;
    let now = session.hitboxes.newest()?;
    let tick = session.hitboxes.clamp_tick(now, view_tick);
    let poses: Vec<(Entity, Vec3, ackee_core::math::Quat)> = session
        .hitboxes
        .poses_at(tick)
        .into_iter()
        .filter(|(entity, _)| Some(*entity) != shooter)
        .map(|(entity, pose)| (entity, pose.translation, pose.rotation))
        .collect();
    let clamped = tick > view_tick + 1e-9;
    world.resource_mut::<Physics>()?.set_rewound_poses(poses);
    if let Some(session) = world.resource_mut::<ServerSession>() {
        session.lag_stats.rewinds += 1;
        session.lag_stats.clamped += u64::from(clamped);
        session.lag_stats.last_ticks_back = now as f64 - tick;
    }
    Some(tick)
}

/// Puts physics ray casts back on the present.
pub(super) fn restore(world: &mut World) {
    if let Some(physics) = world.resource_mut::<Physics>() {
        physics.clear_rewound_poses();
    }
}

/// The server tick `peer` was showing when it made its command for the tick being
/// simulated, if it said.
pub fn view_tick_of(world: &World, peer: PeerId) -> Option<f64> {
    world
        .resource::<ServerSession>()?
        .command_of(peer)?
        .view_tick
}

/// A ray cast on the server against the world as `peer` saw it when it made its command
/// for the tick being simulated: replicated bodies where they were then (at most a quarter
/// second ago), everything else as it is. `exclude` (usually the shooter) is never hit.
/// Without a server session, a history or a view tick from the client, it is an ordinary
/// ray cast.
pub fn raycast_as_seen_by(
    world: &mut World,
    peer: PeerId,
    origin: Vec3,
    direction: Vec3,
    max_distance: f32,
    exclude: Option<Entity>,
) -> Option<RayHit> {
    let rewound = view_tick_of(world, peer).and_then(|view| rewind(world, view, exclude));
    let hit = world
        .resource::<Physics>()
        .and_then(|physics| physics.raycast(origin, direction, max_distance, exclude));
    if rewound.is_some() {
        restore(world);
    }
    hit
}
