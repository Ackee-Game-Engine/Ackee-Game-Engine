//! ABI 1.39 engine functions (Phase 58): 2D bodies, rays and characters through the scene's
//! [`Physics2d`], tiles of a [`Tilemap2d`], 2D skeletons and 2D lights.

use crate::api::HostState;
use ackee_abi_core::{OptOut, TextOut};
use ackee_ecs::World;

use ackee_physics2d::{Character2d, Physics2d};
use ackee_render::two_d::{Light2d, Skeleton2d, Tilemap2d};
use ackee_script_api::*;

use crate::{from_abi_entity, to_abi_entity};

pub(crate) fn body2d_velocity(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: OptOut<'_, AckeeVec3>,
) -> bool {
    let entity = from_abi_entity(entity);
    let velocity = (|| world.resource::<Physics2d>()?.velocity(entity))();
    let Some((linear, angular)) = velocity else {
        return false;
    };
    out.set(AckeeVec3 {
        x: linear[0],
        y: linear[1],
        z: angular,
    });
    true
}

pub(crate) fn body2d_set_velocity(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    v: AckeeVec3,
) -> bool {
    if ![v.x, v.y, v.z].iter().all(|c| c.is_finite()) {
        return false;
    }
    let entity = from_abi_entity(entity);
    let Some(physics) = world.resource_mut::<Physics2d>() else {
        return false;
    };
    if physics.velocity(entity).is_none() {
        return false;
    }
    physics.set_velocity(entity, [v.x, v.y], v.z);
    true
}

pub(crate) fn body2d_impulse(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    x: f32,
    y: f32,
) -> bool {
    if !(x.is_finite() && y.is_finite()) {
        return false;
    }
    let entity = from_abi_entity(entity);
    let Some(physics) = world.resource_mut::<Physics2d>() else {
        return false;
    };
    if physics.velocity(entity).is_none() {
        return false;
    }
    physics.apply_impulse(entity, [x, y]);
    true
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn raycast_2d(
    _: &mut HostState,
    world: &mut World,
    origin_x: f32,
    origin_y: f32,
    direction_x: f32,
    direction_y: f32,
    max_distance: f32,
    exclude: AckeeEntity,
    out: OptOut<'_, AckeeRayHit>,
) -> bool {
    let exclude = (exclude.generation != 0).then(|| from_abi_entity(exclude));
    let hit = (|| {
        world.resource::<Physics2d>()?.raycast(
            [origin_x, origin_y],
            [direction_x, direction_y],
            max_distance,
            exclude,
        )
    })();
    let Some(hit) = hit else {
        return false;
    };
    out.set(AckeeRayHit {
        entity: hit.entity.map(to_abi_entity).unwrap_or_default(),
        distance: hit.distance,
        point: AckeeVec3 {
            x: hit.point[0],
            y: hit.point[1],
            z: 0.0,
        },
        normal: AckeeVec3 {
            x: hit.normal[0],
            y: hit.normal[1],
            z: 0.0,
        },
    });
    true
}

pub(crate) fn character2d_move(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    x: f32,
    y: f32,
) -> u32 {
    if !(x.is_finite() && y.is_finite()) {
        return 0;
    }
    let entity = from_abi_entity(entity);
    if world.get::<Character2d>(entity).is_none() || world.resource::<Physics2d>().is_none() {
        return 0;
    }
    let dt = world
        .resource::<ackee_core::Time>()
        .map_or(1.0 / 60.0, |t| t.delta_secs().max(1e-4));
    let moved = world.resource_scope::<Physics2d, _>(|world, physics| {
        physics.move_character(world, entity, [x, y], dt)
    });
    match moved {
        Some(m) => ACKEE_MOVE2D_MOVED | if m.grounded { ACKEE_MOVE2D_GROUNDED } else { 0 },
        None => 0,
    }
}

pub(crate) fn tile_get(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    layer: &str,
    x: i32,
    y: i32,
) -> u32 {
    let entity = from_abi_entity(entity);
    world
        .get::<Tilemap2d>(entity)
        .and_then(|map| map.map.layer(layer))
        .map(|l| l.get(x, y))
        .filter(|&t| t != ackee_2d::tilemap::EMPTY)
        .map_or(ACKEE_NO_TILE, u32::from)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn tile_set(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    layer: &str,
    x: i32,
    y: i32,
    tile: u32,
) -> bool {
    let entity = from_abi_entity(entity);
    let Some(state) = world.get_mut::<Tilemap2d>(entity) else {
        return false;
    };
    let Tilemap2d { map, set, .. } = state;
    let Some(index) = map.layers.iter().position(|l| l.name == layer) else {
        return false;
    };
    let target = &mut map.layers[index];
    // The rule-aware eraser turns the cell's neighbours too.
    let reach = if tile == ACKEE_NO_TILE {
        target.erase(set, x, y);
        1
    } else {
        let Some(tile) = u16::try_from(tile)
            .ok()
            .filter(|&t| u32::from(t) < set.count)
        else {
            return false;
        };
        target.set(x, y, tile);
        0
    };
    state.touch(
        index,
        (x.saturating_sub(reach), y.saturating_sub(reach)),
        (x.saturating_add(reach), y.saturating_add(reach)),
    );
    true
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn tile_paint_terrain(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    layer: &str,
    terrain: &str,
    x: i32,
    y: i32,
) -> bool {
    let entity = from_abi_entity(entity);
    let Some(state) = world.get_mut::<Tilemap2d>(entity) else {
        return false;
    };
    let Tilemap2d { map, set, .. } = state;
    let Some(index) = map.layers.iter().position(|l| l.name == layer) else {
        return false;
    };
    if map.layers[index].paint_terrain(set, terrain, x, y).is_err() {
        return false;
    }
    // The cell and its eight neighbours choose their tiles again.
    state.touch(
        index,
        (x.saturating_sub(1), y.saturating_sub(1)),
        (x.saturating_add(1), y.saturating_add(1)),
    );
    true
}

pub(crate) fn skeleton2d_play(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    clip: &str,
) -> bool {
    world
        .get_mut::<Skeleton2d>(from_abi_entity(entity))
        .is_some_and(|skeleton| skeleton.play(clip))
}

pub(crate) fn light2d_set(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    c: AckeeVec3,
    intensity: f32,
    radius: f32,
) -> bool {
    if ![c.x, c.y, c.z, intensity, radius]
        .iter()
        .all(|v| v.is_finite())
        || radius < 0.0
    {
        return false;
    }
    let Some(light) = world.get_mut::<Light2d>(from_abi_entity(entity)) else {
        return false;
    };
    light.color = [c.x, c.y, c.z];
    light.intensity = intensity;
    light.radius = radius;
    true
}

// ----- ABI 1.51 (Phases 58d and 58c) ---------------------------------------------------------

/// The events the entity's 2D skeleton's clip passed in its last step: 0 without one.
pub(crate) fn skeleton2d_event_count(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> u32 {
    world
        .get::<Skeleton2d>(from_abi_entity(entity))
        .map_or(0, |skeleton| skeleton.fired.len() as u32)
}

/// Event `index` of the skeleton's last step: its name and its kind (`ACKEE_SKELETON_EVENT_*`).
/// The name's whole length, or -1 for an index past the count.
pub(crate) fn skeleton2d_event(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    index: u32,
    name: TextOut<'_>,
    kind: OptOut<'_, i32>,
) -> i32 {
    let Some(event) = world
        .get::<Skeleton2d>(from_abi_entity(entity))
        .and_then(|skeleton| skeleton.fired.get(index as usize))
    else {
        return -1;
    };
    kind.set(match event.kind {
        ackee_2d::skeleton::EventKind::Event => ACKEE_SKELETON_EVENT_EVENT,
        ackee_2d::skeleton::EventKind::Sound => ACKEE_SKELETON_EVENT_SOUND,
    });
    i32::try_from(name.put(&event.name)).unwrap_or(i32::MAX)
}

/// Shapes a 2D light: its height above the plane, its shadows' softness and how far it reaches
/// into occluders, all world units and none negative.
pub(crate) fn light2d_set_shape(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    height: f32,
    softness: f32,
    penetration: f32,
) -> bool {
    if ![height, softness, penetration]
        .iter()
        .all(|v| v.is_finite() && *v >= 0.0)
    {
        return false;
    }
    let Some(light) = world.get_mut::<Light2d>(from_abi_entity(entity)) else {
        return false;
    };
    light.height = height;
    light.softness = softness;
    light.penetration = penetration;
    true
}
