//! ABI 1.32 engine functions (Phase 46): vehicles.
//!
//! A vehicle is an `ackee_physics::Vehicle` component on a dynamic chassis. Its input is the
//! component's, taken by the physics at its next sync; its state is what the last physics step
//! wrote back.

use crate::api::HostState;
use ackee_abi_core::OptOut;

use ackee_ecs::World;
use ackee_physics::{Vehicle, VehicleInput};
use ackee_scene::hierarchy::world_transform;
use ackee_script_api::*;

use crate::api_gameplay::abi_vec3;
use crate::from_abi_entity;

fn vehicle(world: &World, entity: AckeeEntity) -> Option<&Vehicle> {
    world.get::<Vehicle>(from_abi_entity(entity))
}

pub(crate) fn vehicle_set_input(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    input: AckeeVehicleInput,
) -> bool {
    let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
    match world.get_mut::<Vehicle>(from_abi_entity(entity)) {
        Some(vehicle) => {
            vehicle.input = VehicleInput {
                throttle: finite(input.throttle).clamp(-1.0, 1.0),
                brake: finite(input.brake).clamp(0.0, 1.0),
                steer: finite(input.steer).clamp(-1.0, 1.0),
                handbrake: input.handbrake,
                ..VehicleInput::default()
            };
            true
        }
        None => false,
    }
}

pub(crate) fn vehicle_state(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: OptOut<'_, AckeeVehicleState>,
) -> bool {
    let Some(vehicle) = vehicle(world, entity) else {
        return false;
    };
    let state = &vehicle.state;
    let value = AckeeVehicleState {
        gear: state.gear,
        rpm: state.rpm,
        speed: state.speed,
        steer: state.steer,
        wheel_count: vehicle.desc.wheels.len() as u32,
        wheels_on_ground: state.wheels.iter().filter(|w| w.contact).count() as u32,
    };
    out.set(value);
    true
}

pub(crate) fn vehicle_wheel(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    wheel: u32,
    out: OptOut<'_, AckeeVehicleWheel>,
) -> bool {
    let chassis = from_abi_entity(entity);
    let Some(vehicle) = world.get::<Vehicle>(chassis) else {
        return false;
    };
    let Some(transform) = world_transform(world, chassis) else {
        return false;
    };
    let index = wheel as usize;
    let Some((position, rotation)) = vehicle.state.wheel_pose(
        &vehicle.desc,
        (transform.translation, transform.rotation),
        index,
    ) else {
        return false;
    };
    let state = vehicle.state.wheels.get(index).copied().unwrap_or_default();
    let value = AckeeVehicleWheel {
        position: abi_vec3(position),
        rotation: AckeeQuat {
            x: rotation.x,
            y: rotation.y,
            z: rotation.z,
            w: rotation.w,
        },
        suspension_length: state.suspension_length,
        slip: state.slip,
        load: state.load,
        contact: state.contact,
        sliding: state.sliding,
    };
    out.set(value);
    true
}
