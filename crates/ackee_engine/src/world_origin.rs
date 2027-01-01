//! A floating origin (Phase 55c, [ADR 0092]): when the camera strays far from `(0, 0, 0)` the
//! whole world is moved back under it, by whole multiples of a step, so that what is near the
//! camera is always near the origin and `f32` is as fine there as it is anywhere.
//!
//! [`WorldOrigin`] keeps where the origin has moved to, in `f64`: an entity's absolute
//! position is the origin plus its translation. A rebase ([`shift_world`]) moves, in one step
//! and by the same amount: every root entity's transform; the physics (bodies, terrain tile
//! colliders, the water it floats things on); what the renderer remembers of last frame
//! (motion vectors, TAA, reflections, frame generation, the ray scene's terrain, the ripples);
//! live particles and trails; the listener and every positional sound; the storms, the surface
//! grid and perception's memories. Foliage patches grow again; cloth and hair take it as a
//! teleport. Nothing in the world moves relative to anything else.
//!
//! A scene opts in with `environment.floating_origin`; without it the world never moves, and
//! nothing here runs.
//!
//! **Networked play (Phase 55c).** The server decides: it keeps its world near its players
//! (the middle of what each client sees from, and a listen server's own camera), rebases as a
//! standalone game does, and from then on its snapshots say where its origin is. A client
//! never rebases on its own; it follows the server's origin when a snapshot names a new one,
//! through the same [`shift_world`], which moves the session's records, predictions and
//! interpolation with everything else (`netplay::shift_origin`).
//!
//! [ADR 0092]: ../../docs/adr/0092-a-floating-origin.md

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_physics::Physics;
use ackee_render::{Camera, Renderer};
use ackee_scene::format::FloatingOriginDesc;
use ackee_scene::hierarchy::parent;
use ackee_scene::{GlobalTransform, Transform};

pub use ackee_scene::world_origin::WorldOrigin;

/// The step a rebase moves by: the scene's, rounded to whole multiples of 4 m so the 2 m
/// surface cells and the quarter-metre ripple cells stay whole, and never less than 4 m.
fn step_of(settings: &FloatingOriginDesc) -> f32 {
    ((settings.step / 4.0).round() * 4.0).max(4.0)
}

/// The shift that brings `focus` back near the origin under `settings`, or zero.
pub fn rebase_for(focus: Vec3, settings: &FloatingOriginDesc) -> Vec3 {
    let step = step_of(settings);
    let threshold = settings.threshold.max(step);
    let axis = |v: f32| {
        if v.abs() > threshold {
            (v / step).round() * step
        } else {
            0.0
        }
    };
    Vec3::new(
        axis(focus.x),
        if settings.vertical {
            axis(focus.y)
        } else {
            0.0
        },
        axis(focus.z),
    )
}

/// Sets the world's origin from a scene: its settings, and the origin a save was written at.
pub fn install(world: &mut World, settings: Option<FloatingOriginDesc>, saved: Option<[f64; 3]>) {
    world.insert_resource(WorldOrigin {
        offset: saved.unwrap_or([0.0; 3]),
        epoch: 0,
        settings,
    });
}

/// The active camera's world position: what the world is kept near.
fn focus(world: &World) -> Option<Vec3> {
    world
        .query_ref::<(&Transform, Option<&GlobalTransform>, &Camera)>()
        .find(|(.., camera)| camera.active)
        .map(|(transform, global, _)| global.map_or(*transform, |g| g.0).translation)
}

/// Moves the world back under the camera when it has strayed past the threshold. A system,
/// first thing in the frame; it does nothing for a scene without a floating origin, and on a
/// client, which follows its server's origin instead. A server keeps the world near its
/// players (Phase 55c).
pub fn update_world_origin(world: &mut World) {
    let Some(settings) = world.resource::<WorldOrigin>().and_then(|o| o.settings) else {
        return;
    };
    if !may_move(world) {
        return;
    }
    let camera = focus(world);
    let focus = if world.resource::<crate::netplay::ServerSession>().is_some() {
        crate::netplay::server_focus(world, camera)
    } else {
        camera
    };
    let Some(focus) = focus else {
        return;
    };
    let delta = rebase_for(focus, &settings);
    if delta != Vec3::ZERO {
        shift_world(world, delta);
    }
}

/// Whether this machine may move the origin: not a client, which follows its server's
/// (Phase 55c; before it, networked play kept the origin still).
fn may_move(world: &World) -> bool {
    world.resource::<crate::netplay::ClientSession>().is_none()
}

/// Moves the world so its origin is at `target` (absolute metres, rounded to whole 4 m): what
/// gameplay asks for before a teleport across a large world. False on a client, whose world
/// follows the server's.
pub fn rebase_to(world: &mut World, target: [f64; 3]) -> bool {
    if !may_move(world) || !target.iter().all(|v| v.is_finite()) {
        return false;
    }
    if world.resource::<WorldOrigin>().is_none() {
        install(world, None, None);
    }
    let offset = world
        .resource::<WorldOrigin>()
        .map_or([0.0; 3], |o| o.offset);
    let delta = |axis: usize| (((target[axis] - offset[axis]) / 4.0).round() * 4.0) as f32;
    shift_world(world, Vec3::new(delta(0), delta(1), delta(2)));
    true
}

/// Moves the whole world by `-delta`, and the origin by `+delta`: see the module docs.
pub fn shift_world(world: &mut World, delta: Vec3) {
    if delta == Vec3::ZERO {
        return;
    }
    ackee_core::profile_scope!("world_origin::shift_world");
    // The physics first, against what it last synced, then the transforms it synced from.
    if let Some(physics) = world.resource_mut::<Physics>() {
        physics.shift_origin(delta);
    }
    let roots: Vec<Entity> = world
        .query_ref::<(Entity, &Transform)>()
        .map(|(entity, _)| entity)
        .filter(|&entity| parent(world, entity).is_none())
        .collect();
    for entity in roots {
        if let Some(transform) = world.get_mut::<Transform>(entity) {
            transform.translation -= delta;
        }
    }
    ackee_scene::hierarchy::propagate_transforms(world);
    crate::water::shift_built(world, delta);
    if let Some(renderer) = world.resource_mut::<Renderer>() {
        renderer.shift_origin(delta);
    }
    for (_, emitter) in world.query::<(Entity, &mut ackee_render::particles::ParticleEmitter)>() {
        emitter.shift_origin(delta);
    }
    for (_, trail) in world.query::<(Entity, &mut ackee_render::trails::TrailRenderer)>() {
        trail.trail.shift_origin(delta);
    }
    for (_, cloth) in world.query::<(Entity, &mut crate::cloth::ClothSimulation)>() {
        cloth.teleport();
    }
    for (_, hair) in world.query::<(Entity, &mut crate::hair::HairSimulation)>() {
        hair.teleport();
    }
    for (_, perceiver) in world.query::<(Entity, &mut crate::perception::Perceiver)>() {
        perceiver.shift_origin(delta);
    }
    if let Some(audio) = world.resource_mut::<ackee_audio::Audio>() {
        audio.shift_origin(delta);
    }
    if let Some(map) = world.resource_mut::<crate::weather_map::WeatherMap>() {
        for storm in &mut map.storms {
            storm.position[0] -= delta.x;
            storm.position[1] -= delta.z;
        }
    }
    if let Some(grid) = world.resource_mut::<crate::surface::SurfaceGrid>() {
        grid.shift_origin(delta);
    }
    // The navigation meshes, and the paths agents are walking on them.
    if let Some(nav) = world.resource_mut::<ackee_nav::NavWorld>() {
        nav.shift_origin(delta);
    }
    if let Some(settings) = world.resource_mut::<crate::navigation::NavigationSettings>() {
        crate::navigation::shift_bounds(&mut settings.0, delta);
    }
    if let Some(follow) = world.resource_mut::<crate::nav_follow::NavFollow>() {
        follow.shift_origin(delta);
    }
    ackee_script_host::shift_latent_moves(world, delta);
    ackee_script_host::shift_traffic(world, delta);
    ackee_script_host::shift_gates(world, delta);
    ackee_script_host::shift_driving_lines(world, delta);
    if let Some(debug) = world.resource_mut::<crate::navigation::NavDebugDraw>()
        && let Some((from, to)) = &mut debug.path
    {
        *from -= delta;
        *to -= delta;
    }
    crate::terrain_foliage::regrow_everywhere(world);
    // A session's records, predictions and interpolation (Phase 55c).
    crate::netplay::shift_origin(world, delta);
    if let Some(origin) = world.resource_mut::<WorldOrigin>() {
        origin.offset[0] += f64::from(delta.x);
        origin.offset[1] += f64::from(delta.y);
        origin.offset[2] += f64::from(delta.z);
        origin.epoch += 1;
    }
    ackee_core::log::info!(
        x = delta.x,
        y = delta.y,
        z = delta.z,
        "the world moved under the camera"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rebase_steps_by_whole_kilometres_past_the_threshold() {
        let settings = FloatingOriginDesc::default();
        assert_eq!(
            rebase_for(Vec3::new(2000.0, 50.0, -100.0), &settings),
            Vec3::ZERO
        );
        assert_eq!(
            rebase_for(Vec3::new(2100.0, 50.0, -3500.0), &settings),
            Vec3::new(2048.0, 0.0, -3072.0)
        );
        let flying = FloatingOriginDesc {
            vertical: true,
            ..settings
        };
        assert_eq!(rebase_for(Vec3::new(0.0, 9000.0, 0.0), &flying).y, 9216.0);
        // A step that is not whole cells is made so.
        let odd = FloatingOriginDesc {
            step: 1001.0,
            threshold: 10.0,
            ..settings
        };
        assert_eq!(rebase_for(Vec3::new(1400.0, 0.0, 0.0), &odd).x, 1000.0);
    }

    #[test]
    fn a_rebase_moves_roots_and_not_their_children() {
        let mut world = World::new();
        install(&mut world, Some(FloatingOriginDesc::default()), None);
        let root = world.spawn_bundle((Transform::from_xyz(3000.0, 1.0, 0.0),));
        let child = world.spawn_bundle((Transform::from_xyz(0.0, 2.0, 0.0),));
        ackee_scene::hierarchy::set_parent(&mut world, child, Some(root), false).unwrap();
        shift_world(&mut world, Vec3::new(2048.0, 0.0, 0.0));
        assert_eq!(world.get::<Transform>(root).unwrap().translation.x, 952.0);
        assert_eq!(world.get::<Transform>(child).unwrap().translation.y, 2.0);
        let origin = world.resource::<WorldOrigin>().unwrap();
        assert_eq!(origin.offset, [2048.0, 0.0, 0.0]);
        assert_eq!(origin.epoch, 1);
        assert_eq!(
            origin.absolute(Vec3::new(952.0, 1.0, 0.0)),
            [3000.0, 1.0, 0.0]
        );
    }
}
