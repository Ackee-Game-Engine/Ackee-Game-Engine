//! ABI 1.1 engine functions: names, globals, input actions, physics, sound, prefabs, saves.

use std::ffi::c_char;

use ackee_abi_core::{OptOut, Out, SliceOut, TextOut};
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_physics::{LayerMask, Physics};
use ackee_platform::{Input, InputMap};
use ackee_scene::{EngineRequests, Globals, Name, PrefabRequest};
use ackee_script_api::*;

use crate::HostState;
use crate::api::from_abi_transform;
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

/// A module's vector as the engine's.
pub(crate) fn vec3_of(v: AckeeVec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

/// A module's quaternion as the engine's.
pub(crate) fn quat_of(q: AckeeQuat) -> ackee_core::math::Quat {
    ackee_core::math::Quat::from_xyzw(q.x, q.y, q.z, q.w)
}

pub(crate) fn abi_vec3(v: Vec3) -> AckeeVec3 {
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

pub(crate) fn find_entity(_: &mut HostState, world: &mut World, name: &str) -> AckeeEntity {
    find_named(world, name)
        .map(to_abi_entity)
        .unwrap_or_default()
}

pub(crate) fn entity_name(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: TextOut<'_>,
) -> usize {
    let Some(name) = world.get::<Name>(from_abi_entity(entity)) else {
        return 0;
    };
    let bytes = name.0.as_bytes();
    out.put_bytes(bytes);
    bytes.len()
}

pub(crate) fn global_get(_: &mut HostState, world: &mut World, name: &str) -> f64 {
    world
        .resource::<Globals>()
        .and_then(|g| g.0.get(name).copied())
        .unwrap_or(0.0)
}

pub(crate) fn global_set(_: &mut HostState, world: &mut World, name: &str, value: f64) {
    if world.resource::<Globals>().is_none() {
        world.insert_resource(Globals::default());
    }
    world
        .resource_mut::<Globals>()
        .expect("inserted above")
        .0
        .insert(name.to_owned(), value);
}

/// Reads input for the running script: from the host's input source for its entity when
/// that has an answer (a client's commands on a server), else from the local input map.
fn with_input<T>(
    state: &HostState,
    world: &World,
    default: T,
    remote: impl FnOnce(&dyn crate::EntityInputSource, &World, Entity) -> Option<T>,
    local: impl FnOnce(&InputMap, &Input) -> T,
) -> T {
    if let Some(entity) = state.current_entity()
        // SAFETY: the host outlives the callbacks it runs (see `HostState::script_host`).
        && let Some(host) = (unsafe { state.script_host.as_ref() })
        && let Some(source) = host.input_source()
        && let Some(value) = remote(source, world, entity)
    {
        return value;
    }
    match (world.resource::<InputMap>(), world.resource::<Input>()) {
        (Some(map), Some(input)) => local(map, input),
        _ => default,
    }
}

pub(crate) fn action_down(state: &mut HostState, world: &mut World, name: &str) -> bool {
    with_input(
        state,
        world,
        false,
        |source, world, entity| source.action_down(world, entity, name),
        |map, input| map.action_down(input, name),
    )
}

pub(crate) fn action_pressed(state: &mut HostState, world: &mut World, name: &str) -> bool {
    with_input(
        state,
        world,
        false,
        |source, world, entity| source.action_pressed(world, entity, name),
        |map, input| map.action_pressed(input, name),
    )
}

pub(crate) fn axis_value(state: &mut HostState, world: &mut World, name: &str) -> f32 {
    with_input(
        state,
        world,
        0.0,
        |source, world, entity| source.axis(world, entity, name),
        |map, input| map.axis(input, name),
    )
}

pub(crate) fn velocity_get(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: Out<'_, AckeeVec3>,
) -> AckeeStatus {
    let velocity = world
        .resource::<Physics>()
        .and_then(|p| p.linear_velocity(from_abi_entity(entity)));
    match velocity {
        Some(v) => {
            out.write(abi_vec3(v));
            ACKEE_OK
        }
        None => ACKEE_ERROR,
    }
}

pub(crate) fn velocity_set(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    value: AckeeVec3,
) -> AckeeStatus {
    let value = crate::api_gameplay::vec3_of(value);
    let ok = world
        .resource_mut::<Physics>()
        .is_some_and(|p| p.set_linear_velocity(from_abi_entity(entity), value));
    if ok { ACKEE_OK } else { ACKEE_ERROR }
}

pub(crate) fn apply_impulse(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    impulse: AckeeVec3,
) -> AckeeStatus {
    let impulse = crate::api_gameplay::vec3_of(impulse);
    let ok = world
        .resource_mut::<Physics>()
        .is_some_and(|p| p.apply_impulse(from_abi_entity(entity), impulse));
    if ok { ACKEE_OK } else { ACKEE_ERROR }
}

pub(crate) fn move_character(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    desired: AckeeVec3,
    delta_seconds: f32,
    out: OptOut<'_, AckeeCharacterMove>,
) -> AckeeStatus {
    let desired = vec3_of(desired);
    let result = with_physics(world, None, |world, physics| {
        physics.move_character(world, from_abi_entity(entity), desired, delta_seconds)
    });
    match result {
        Some(movement) => {
            out.set(AckeeCharacterMove {
                translation: abi_vec3(movement.translation),
                grounded: movement.grounded,
            });
            ACKEE_OK
        }
        None => ACKEE_ERROR,
    }
}

pub(crate) fn character_resize(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    half_height: f32,
) -> bool {
    let entity = from_abi_entity(entity);
    if !world.has::<ackee_physics::CharacterController>(entity) {
        return false;
    }
    with_physics(world, None, |world, physics| {
        Some(physics.resize_character(world, entity, half_height))
    })
    .unwrap_or(false)
}

pub(crate) fn raycast(
    _: &mut HostState,
    world: &mut World,
    origin: AckeeVec3,
    direction: AckeeVec3,
    max_distance: f32,
    exclude: AckeeEntity,
    out: OptOut<'_, AckeeRayHit>,
) -> bool {
    let origin = crate::api_gameplay::vec3_of(origin);
    let direction = crate::api_gameplay::vec3_of(direction);
    crate::api_physics::raycast_into(
        world,
        origin,
        direction,
        max_distance,
        exclude,
        LayerMask::ALL,
        &out,
    )
}

pub(crate) fn overlaps(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: SliceOut<'_, AckeeEntity>,
) -> u32 {
    crate::api_physics::overlaps_into(world, entity, LayerMask::ALL, &out)
}

pub(crate) fn play_sound(
    _: &mut HostState,
    world: &mut World,
    path: &str,
    volume: f32,
) -> AckeeStatus {
    requests(world).sounds.push((path.to_owned(), volume));
    ACKEE_OK
}

/// The physical camera on an entity, for the two setters below.
fn with_camera<R>(
    world: &mut World,
    entity: AckeeEntity,
    apply: impl FnOnce(&mut ackee_render::PhysicalCamera) -> R,
) -> Option<R> {
    let camera = world.get_mut::<ackee_render::Camera>(from_abi_entity(entity))?;
    Some(apply(camera.physical.as_mut()?))
}

pub(crate) fn camera_set_focus_distance(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    metres: f32,
) -> AckeeStatus {
    match with_camera(world, entity, |physical| {
        physical.focus_distance = metres.max(0.01);
    }) {
        Some(()) => ACKEE_OK,
        None => ACKEE_ERROR,
    }
}

pub(crate) fn camera_set_exposure_compensation(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    stops: f32,
) -> AckeeStatus {
    match with_camera(world, entity, |physical| {
        physical.exposure_compensation = stops;
    }) {
        Some(()) => ACKEE_OK,
        None => ACKEE_ERROR,
    }
}

pub(crate) fn material_parameter_set(
    _: &mut HostState,
    world: &mut World,
    name: &str,
    value: [f32; 4],
) -> AckeeStatus {
    match world.resource_mut::<ackee_render::Renderer>() {
        Some(renderer) => {
            renderer.set_material_parameter(name, value);
            ACKEE_OK
        }
        // A headless run has no renderer, and a parameter nobody can see is not an error: the
        // same gameplay code has to run under `--simulate` for parity to mean anything.
        None => ACKEE_OK,
    }
}

pub(crate) fn material_parameter_get(
    _: &mut HostState,
    world: &mut World,
    name: &str,
    value: Out<'_, [f32; 4]>,
) -> AckeeStatus {
    let found = world
        .resource::<ackee_render::Renderer>()
        .and_then(|renderer| renderer.material_parameter(name))
        .unwrap_or([1.0; 4]);
    value.write(found);
    ACKEE_OK
}

pub(crate) fn set_status_text(_: &mut HostState, world: &mut World, value: &str) {
    requests(world).status_text = Some(value.to_owned())
}

pub(crate) fn spawn_prefab(
    _: &mut HostState,
    world: &mut World,
    path: &str,
    transform: Option<AckeeTransform>,
) -> AckeeEntity {
    let transform = transform
        .as_ref()
        .map(from_abi_transform)
        .unwrap_or_default();
    let entity = world.spawn_bundle(transform);
    requests(world).prefabs.push(PrefabRequest {
        entity,
        path: path.to_owned(),
        transform,
    });
    to_abi_entity(entity)
}

pub(crate) fn request_save(_: &mut HostState, world: &mut World, slot: &str) -> AckeeStatus {
    requests(world).save = Some(slot.to_owned());
    ACKEE_OK
}

pub(crate) fn request_load(_: &mut HostState, world: &mut World, slot: &str) -> AckeeStatus {
    requests(world).load = Some(slot.to_owned());
    ACKEE_OK
}
