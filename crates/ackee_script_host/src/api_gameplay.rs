//! ABI 1.1 engine functions: names, globals, input actions, physics, sound, prefabs, saves.

use std::ffi::{c_char, c_void};

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_physics::Physics;
use ackee_platform::{Input, InputMap};
use ackee_scene::{EngineRequests, Globals, Name, PrefabRequest};
use ackee_script_api::*;

use crate::api::{from_abi_transform, with_host};
use crate::{from_abi_entity, to_abi_entity};

/// # Safety
/// `ptr` must be valid for `length` bytes (or null with length 0).
pub(crate) unsafe fn text<'a>(ptr: *const c_char, length: usize) -> Option<&'a str> {
    if ptr.is_null() {
        return (length == 0).then_some("");
    }
    // SAFETY: caller contract.
    std::str::from_utf8(unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), length) }).ok()
}

/// # Safety
/// `ptr` must be null or point to a readable `AckeeVec3`.
unsafe fn vec3(ptr: *const AckeeVec3) -> Option<Vec3> {
    // SAFETY: caller contract.
    unsafe { ptr.as_ref() }.map(|v| Vec3::new(v.x, v.y, v.z))
}

fn abi_vec3(v: Vec3) -> AckeeVec3 {
    AckeeVec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

pub(crate) fn requests(world: &mut World) -> &mut EngineRequests {
    if world.resource::<EngineRequests>().is_none() {
        world.insert_resource(EngineRequests::default());
    }
    world
        .resource_mut::<EngineRequests>()
        .expect("inserted above")
}

fn with_physics<T>(
    world: &mut World,
    default: T,
    f: impl FnOnce(&mut World, &mut Physics) -> T,
) -> T {
    if world.resource::<Physics>().is_none() {
        return default;
    }
    world.resource_scope::<Physics, _>(f)
}

/// The first entity (lowest index) with this name.
pub(crate) fn find_named(world: &World, name: &str) -> Option<Entity> {
    world
        .query_ref::<(Entity, &Name)>()
        .filter(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .min_by_key(|e| e.index())
}

pub(crate) unsafe extern "C" fn find_entity(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
) -> AckeeEntity {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return AckeeEntity::default();
    };
    with_host(host, AckeeEntity::default(), |_, world| {
        find_named(world, name)
            .map(to_abi_entity)
            .unwrap_or_default()
    })
}

pub(crate) unsafe extern "C" fn entity_name(
    host: *mut c_void,
    entity: AckeeEntity,
    out: *mut c_char,
    capacity: usize,
) -> usize {
    with_host(host, 0, |_, world| {
        let Some(name) = world.get::<Name>(from_abi_entity(entity)) else {
            return 0;
        };
        let bytes = name.0.as_bytes();
        if !out.is_null() {
            let count = bytes.len().min(capacity);
            // SAFETY: the module guarantees `out` is writable for `capacity` bytes.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out.cast::<u8>(), count) };
        }
        bytes.len()
    })
}

pub(crate) unsafe extern "C" fn global_get(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
) -> f64 {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return 0.0;
    };
    with_host(host, 0.0, |_, world| {
        world
            .resource::<Globals>()
            .and_then(|g| g.0.get(name).copied())
            .unwrap_or(0.0)
    })
}

pub(crate) unsafe extern "C" fn global_set(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
    value: f64,
) {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return;
    };
    with_host(host, (), |_, world| {
        if world.resource::<Globals>().is_none() {
            world.insert_resource(Globals::default());
        }
        world
            .resource_mut::<Globals>()
            .expect("inserted above")
            .0
            .insert(name.to_owned(), value);
    });
}

fn with_input<T>(world: &World, default: T, f: impl FnOnce(&InputMap, &Input) -> T) -> T {
    match (world.resource::<InputMap>(), world.resource::<Input>()) {
        (Some(map), Some(input)) => f(map, input),
        _ => default,
    }
}

pub(crate) unsafe extern "C" fn action_down(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return false;
    };
    with_host(host, false, |_, world| {
        with_input(world, false, |map, input| map.action_down(input, name))
    })
}

pub(crate) unsafe extern "C" fn action_pressed(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return false;
    };
    with_host(host, false, |_, world| {
        with_input(world, false, |map, input| map.action_pressed(input, name))
    })
}

pub(crate) unsafe extern "C" fn axis_value(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
) -> f32 {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return 0.0;
    };
    with_host(host, 0.0, |_, world| {
        with_input(world, 0.0, |map, input| map.axis(input, name))
    })
}

pub(crate) unsafe extern "C" fn velocity_get(
    host: *mut c_void,
    entity: AckeeEntity,
    out: *mut AckeeVec3,
) -> AckeeStatus {
    if out.is_null() {
        return ACKEE_ERROR;
    }
    with_host(host, ACKEE_ERROR, |_, world| {
        let velocity = world
            .resource::<Physics>()
            .and_then(|p| p.linear_velocity(from_abi_entity(entity)));
        match velocity {
            Some(v) => {
                // SAFETY: `out` is non-null and writable (module contract).
                unsafe { out.write(abi_vec3(v)) };
                ACKEE_OK
            }
            None => ACKEE_ERROR,
        }
    })
}

pub(crate) unsafe extern "C" fn velocity_set(
    host: *mut c_void,
    entity: AckeeEntity,
    value: *const AckeeVec3,
) -> AckeeStatus {
    // SAFETY: the module passes null or a readable vector.
    let Some(value) = (unsafe { vec3(value) }) else {
        return ACKEE_ERROR;
    };
    with_host(host, ACKEE_ERROR, |_, world| {
        let ok = world
            .resource_mut::<Physics>()
            .is_some_and(|p| p.set_linear_velocity(from_abi_entity(entity), value));
        if ok { ACKEE_OK } else { ACKEE_ERROR }
    })
}

pub(crate) unsafe extern "C" fn apply_impulse(
    host: *mut c_void,
    entity: AckeeEntity,
    impulse: *const AckeeVec3,
) -> AckeeStatus {
    // SAFETY: the module passes null or a readable vector.
    let Some(impulse) = (unsafe { vec3(impulse) }) else {
        return ACKEE_ERROR;
    };
    with_host(host, ACKEE_ERROR, |_, world| {
        let ok = world
            .resource_mut::<Physics>()
            .is_some_and(|p| p.apply_impulse(from_abi_entity(entity), impulse));
        if ok { ACKEE_OK } else { ACKEE_ERROR }
    })
}

pub(crate) unsafe extern "C" fn move_character(
    host: *mut c_void,
    entity: AckeeEntity,
    desired: *const AckeeVec3,
    delta_seconds: f32,
    out: *mut AckeeCharacterMove,
) -> AckeeStatus {
    // SAFETY: the module passes null or a readable vector.
    let Some(desired) = (unsafe { vec3(desired) }) else {
        return ACKEE_ERROR;
    };
    with_host(host, ACKEE_ERROR, |_, world| {
        let result = with_physics(world, None, |world, physics| {
            physics.move_character(world, from_abi_entity(entity), desired, delta_seconds)
        });
        match result {
            Some(movement) => {
                if !out.is_null() {
                    let value = AckeeCharacterMove {
                        translation: abi_vec3(movement.translation),
                        grounded: movement.grounded,
                    };
                    // SAFETY: `out` is non-null and writable (module contract).
                    unsafe { out.write(value) };
                }
                ACKEE_OK
            }
            None => ACKEE_ERROR,
        }
    })
}

pub(crate) unsafe extern "C" fn raycast(
    host: *mut c_void,
    origin: *const AckeeVec3,
    direction: *const AckeeVec3,
    max_distance: f32,
    exclude: AckeeEntity,
    out: *mut AckeeRayHit,
) -> bool {
    // SAFETY: the module passes null or readable vectors.
    let (Some(origin), Some(direction)) = (unsafe { vec3(origin) }, unsafe { vec3(direction) })
    else {
        return false;
    };
    with_host(host, false, |_, world| {
        let exclude = (exclude.generation != 0).then(|| from_abi_entity(exclude));
        let Some(hit) = world
            .resource::<Physics>()
            .and_then(|p| p.raycast(origin, direction, max_distance, exclude))
        else {
            return false;
        };
        if !out.is_null() {
            let value = AckeeRayHit {
                entity: to_abi_entity(hit.entity),
                distance: hit.distance,
                point: abi_vec3(hit.point),
                normal: abi_vec3(hit.normal),
            };
            // SAFETY: `out` is non-null and writable (module contract).
            unsafe { out.write(value) };
        }
        true
    })
}

pub(crate) unsafe extern "C" fn overlaps(
    host: *mut c_void,
    entity: AckeeEntity,
    out: *mut AckeeEntity,
    capacity: u32,
) -> u32 {
    with_host(host, 0, |_, world| {
        let mut entities = world
            .resource::<Physics>()
            .map(|p| p.overlapping(from_abi_entity(entity)))
            .unwrap_or_default();
        entities.sort_by_key(|e| e.index());
        if !out.is_null() {
            for (i, e) in entities.iter().take(capacity as usize).enumerate() {
                // SAFETY: the module guarantees `out` holds `capacity` entities.
                unsafe { out.add(i).write(to_abi_entity(*e)) };
            }
        }
        u32::try_from(entities.len()).unwrap_or(u32::MAX)
    })
}

pub(crate) unsafe extern "C" fn play_sound(
    host: *mut c_void,
    path: *const c_char,
    length: usize,
    volume: f32,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(path) = (unsafe { text(path, length) }) else {
        return ACKEE_ERROR;
    };
    with_host(host, ACKEE_ERROR, |_, world| {
        requests(world).sounds.push((path.to_owned(), volume));
        ACKEE_OK
    })
}

pub(crate) unsafe extern "C" fn set_status_text(
    host: *mut c_void,
    value: *const c_char,
    length: usize,
) {
    // SAFETY: the module passes a valid string.
    let Some(value) = (unsafe { text(value, length) }) else {
        return;
    };
    with_host(host, (), |_, world| {
        requests(world).status_text = Some(value.to_owned())
    });
}

pub(crate) unsafe extern "C" fn spawn_prefab(
    host: *mut c_void,
    path: *const c_char,
    length: usize,
    transform: *const AckeeTransform,
) -> AckeeEntity {
    // SAFETY: the module passes a valid string and null or a readable transform.
    let (Some(path), transform) = (unsafe { text(path, length) }, unsafe { transform.as_ref() })
    else {
        return AckeeEntity::default();
    };
    let transform = transform.map(from_abi_transform).unwrap_or_default();
    with_host(host, AckeeEntity::default(), |_, world| {
        let entity = world.spawn_bundle(transform);
        requests(world).prefabs.push(PrefabRequest {
            entity,
            path: path.to_owned(),
            transform,
        });
        to_abi_entity(entity)
    })
}

pub(crate) unsafe extern "C" fn request_save(
    host: *mut c_void,
    slot: *const c_char,
    length: usize,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(slot) = (unsafe { text(slot, length) }) else {
        return ACKEE_ERROR;
    };
    with_host(host, ACKEE_ERROR, |_, world| {
        requests(world).save = Some(slot.to_owned());
        ACKEE_OK
    })
}

pub(crate) unsafe extern "C" fn request_load(
    host: *mut c_void,
    slot: *const c_char,
    length: usize,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(slot) = (unsafe { text(slot, length) }) else {
        return ACKEE_ERROR;
    };
    with_host(host, ACKEE_ERROR, |_, world| {
        requests(world).load = Some(slot.to_owned());
        ACKEE_OK
    })
}
