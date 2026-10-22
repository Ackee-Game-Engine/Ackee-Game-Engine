//! ABI 1.39 engine functions (Phase 58): 2D bodies, rays and characters through the scene's
//! [`Physics2d`], tiles of a [`Tilemap2d`], 2D skeletons and 2D lights.

use std::ffi::{c_char, c_void};

use ackee_physics2d::{Character2d, Physics2d};
use ackee_render::two_d::{Light2d, Skeleton2d, Tilemap2d};
use ackee_script_api::*;

use crate::api::{with_host, with_host_own_entity};
use crate::api_gameplay::text;
use crate::{from_abi_entity, to_abi_entity};

pub(crate) unsafe extern "C" fn body2d_velocity(
    host: *mut c_void,
    entity: AckeeEntity,
    out: *mut AckeeVec3,
) -> bool {
    let entity = from_abi_entity(entity);
    let velocity = with_host(host, None, |_, world| {
        world.resource::<Physics2d>()?.velocity(entity)
    });
    let Some((linear, angular)) = velocity else {
        return false;
    };
    if !out.is_null() {
        // SAFETY: the module passes a writable vector or null.
        unsafe {
            out.write(AckeeVec3 {
                x: linear[0],
                y: linear[1],
                z: angular,
            });
        }
    }
    true
}

pub(crate) unsafe extern "C" fn body2d_set_velocity(
    host: *mut c_void,
    entity: AckeeEntity,
    velocity: *const AckeeVec3,
) -> bool {
    // SAFETY: the module passes a readable vector or null.
    let Some(v) = (unsafe { velocity.as_ref() }).copied() else {
        return false;
    };
    if ![v.x, v.y, v.z].iter().all(|c| c.is_finite()) {
        return false;
    }
    let entity = from_abi_entity(entity);
    with_host_own_entity(host, entity, false, |_, world| {
        let Some(physics) = world.resource_mut::<Physics2d>() else {
            return false;
        };
        if physics.velocity(entity).is_none() {
            return false;
        }
        physics.set_velocity(entity, [v.x, v.y], v.z);
        true
    })
}

pub(crate) unsafe extern "C" fn body2d_impulse(
    host: *mut c_void,
    entity: AckeeEntity,
    x: f32,
    y: f32,
) -> bool {
    if !(x.is_finite() && y.is_finite()) {
        return false;
    }
    let entity = from_abi_entity(entity);
    with_host_own_entity(host, entity, false, |_, world| {
        let Some(physics) = world.resource_mut::<Physics2d>() else {
            return false;
        };
        if physics.velocity(entity).is_none() {
            return false;
        }
        physics.apply_impulse(entity, [x, y]);
        true
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) unsafe extern "C" fn raycast_2d(
    host: *mut c_void,
    origin_x: f32,
    origin_y: f32,
    direction_x: f32,
    direction_y: f32,
    max_distance: f32,
    exclude: AckeeEntity,
    out: *mut AckeeRayHit,
) -> bool {
    let exclude = (exclude.generation != 0).then(|| from_abi_entity(exclude));
    let hit = with_host(host, None, |_, world| {
        world.resource::<Physics2d>()?.raycast(
            [origin_x, origin_y],
            [direction_x, direction_y],
            max_distance,
            exclude,
        )
    });
    let Some(hit) = hit else {
        return false;
    };
    if !out.is_null() {
        let value = AckeeRayHit {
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
        };
        // SAFETY: `out` is non-null and writable (module contract).
        unsafe { out.write(value) };
    }
    true
}

pub(crate) unsafe extern "C" fn character2d_move(
    host: *mut c_void,
    entity: AckeeEntity,
    x: f32,
    y: f32,
) -> u32 {
    if !(x.is_finite() && y.is_finite()) {
        return 0;
    }
    let entity = from_abi_entity(entity);
    with_host_own_entity(host, entity, 0, |_, world| {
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
    })
}

pub(crate) unsafe extern "C" fn tile_get(
    host: *mut c_void,
    entity: AckeeEntity,
    layer: *const c_char,
    layer_length: usize,
    x: i32,
    y: i32,
) -> u32 {
    // SAFETY: the module passes a valid string.
    let Some(layer) = (unsafe { text(layer, layer_length) }) else {
        return ACKEE_NO_TILE;
    };
    let entity = from_abi_entity(entity);
    with_host(host, ACKEE_NO_TILE, |_, world| {
        world
            .get::<Tilemap2d>(entity)
            .and_then(|map| map.map.layer(layer))
            .map(|l| l.get(x, y))
            .filter(|&t| t != ackee_2d::tilemap::EMPTY)
            .map_or(ACKEE_NO_TILE, u32::from)
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) unsafe extern "C" fn tile_set(
    host: *mut c_void,
    entity: AckeeEntity,
    layer: *const c_char,
    layer_length: usize,
    x: i32,
    y: i32,
    tile: u32,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(layer) = (unsafe { text(layer, layer_length) }) else {
        return false;
    };
    let entity = from_abi_entity(entity);
    with_host(host, false, |_, world| {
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
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) unsafe extern "C" fn tile_paint_terrain(
    host: *mut c_void,
    entity: AckeeEntity,
    layer: *const c_char,
    layer_length: usize,
    terrain: *const c_char,
    terrain_length: usize,
    x: i32,
    y: i32,
) -> bool {
    // SAFETY: the module passes valid strings.
    let (Some(layer), Some(terrain)) = (unsafe { text(layer, layer_length) }, unsafe {
        text(terrain, terrain_length)
    }) else {
        return false;
    };
    let entity = from_abi_entity(entity);
    with_host(host, false, |_, world| {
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
    })
}

pub(crate) unsafe extern "C" fn skeleton2d_play(
    host: *mut c_void,
    entity: AckeeEntity,
    clip: *const c_char,
    clip_length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(clip) = (unsafe { text(clip, clip_length) }) else {
        return false;
    };
    let entity = from_abi_entity(entity);
    with_host_own_entity(host, entity, false, |_, world| {
        world
            .get_mut::<Skeleton2d>(entity)
            .is_some_and(|skeleton| skeleton.play(clip))
    })
}

pub(crate) unsafe extern "C" fn light2d_set(
    host: *mut c_void,
    entity: AckeeEntity,
    color: *const AckeeVec3,
    intensity: f32,
    radius: f32,
) -> bool {
    // SAFETY: the module passes a readable vector or null.
    let Some(c) = (unsafe { color.as_ref() }).copied() else {
        return false;
    };
    if ![c.x, c.y, c.z, intensity, radius]
        .iter()
        .all(|v| v.is_finite())
        || radius < 0.0
    {
        return false;
    }
    let entity = from_abi_entity(entity);
    with_host_own_entity(host, entity, false, |_, world| {
        let Some(light) = world.get_mut::<Light2d>(entity) else {
            return false;
        };
        light.color = [c.x, c.y, c.z];
        light.intensity = intensity;
        light.radius = radius;
        true
    })
}
