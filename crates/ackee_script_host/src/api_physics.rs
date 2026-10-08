//! ABI 1.5 engine functions: forces and torques, angular velocity, collision-layer masks,
//! shape casts and joints.

use std::ffi::{c_char, c_void};

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_physics::{JointAxisDesc, LayerMask, Physics, ShapeDesc};
use ackee_script_api::*;

use crate::api::with_host;
use crate::api_gameplay::{abi_vec3, text, vec3};
use crate::{from_abi_entity, to_abi_entity};

/// Runs a body operation on the physics resource; `ACKEE_ERROR` without physics or a body.
fn body_op(host: *mut c_void, op: impl FnOnce(&mut Physics) -> bool) -> AckeeStatus {
    with_host(host, ACKEE_ERROR, |_, world| {
        let ok = world.resource_mut::<Physics>().is_some_and(op);
        if ok { ACKEE_OK } else { ACKEE_ERROR }
    })
}

fn joint_axis(axis: u32) -> Option<JointAxisDesc> {
    Some(match axis {
        ACKEE_JOINT_AXIS_LINEAR_X => JointAxisDesc::LinearX,
        ACKEE_JOINT_AXIS_LINEAR_Y => JointAxisDesc::LinearY,
        ACKEE_JOINT_AXIS_LINEAR_Z => JointAxisDesc::LinearZ,
        ACKEE_JOINT_AXIS_ANGULAR_X => JointAxisDesc::AngularX,
        ACKEE_JOINT_AXIS_ANGULAR_Y => JointAxisDesc::AngularY,
        ACKEE_JOINT_AXIS_ANGULAR_Z => JointAxisDesc::AngularZ,
        _ => return None,
    })
}

fn shape_desc(shape: &AckeeShape) -> Option<ShapeDesc> {
    let half_extents = [
        shape.half_extents.x,
        shape.half_extents.y,
        shape.half_extents.z,
    ];
    Some(match shape.type_ {
        ACKEE_SHAPE_BALL => ShapeDesc::Ball {
            radius: shape.radius,
        },
        ACKEE_SHAPE_CUBOID => ShapeDesc::Cuboid { half_extents },
        ACKEE_SHAPE_CAPSULE => ShapeDesc::Capsule {
            half_height: shape.half_height,
            radius: shape.radius,
        },
        ACKEE_SHAPE_CYLINDER => ShapeDesc::Cylinder {
            half_height: shape.half_height,
            radius: shape.radius,
        },
        ACKEE_SHAPE_CONE => ShapeDesc::Cone {
            half_height: shape.half_height,
            radius: shape.radius,
        },
        ACKEE_SHAPE_ROUND_CUBOID => ShapeDesc::RoundCuboid {
            half_extents,
            border_radius: shape.radius,
        },
        _ => return None,
    })
}

/// A masked raycast into `out`; shared with the all-layers `raycast` of ABI 1.1.
pub(crate) fn raycast_into(
    world: &World,
    origin: Vec3,
    direction: Vec3,
    max_distance: f32,
    exclude: AckeeEntity,
    mask: LayerMask,
    out: *mut AckeeRayHit,
) -> bool {
    let exclude = (exclude.generation != 0).then(|| from_abi_entity(exclude));
    let Some(hit) = world
        .resource::<Physics>()
        .and_then(|p| p.raycast_layers(origin, direction, max_distance, exclude, mask))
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
}

/// Writes the masked overlaps of an entity's collider (sorted by index) into `out`; shared
/// with the all-layers `overlaps` of ABI 1.1.
pub(crate) fn overlaps_into(
    world: &World,
    entity: AckeeEntity,
    mask: LayerMask,
    out: *mut AckeeEntity,
    capacity: u32,
) -> u32 {
    let mut entities = world
        .resource::<Physics>()
        .map(|p| p.overlapping_layers(from_abi_entity(entity), mask))
        .unwrap_or_default();
    entities.sort_by_key(|e| e.index());
    if !out.is_null() {
        for (i, e) in entities.iter().take(capacity as usize).enumerate() {
            // SAFETY: the module guarantees `out` holds `capacity` entities.
            unsafe { out.add(i).write(to_abi_entity(*e)) };
        }
    }
    u32::try_from(entities.len()).unwrap_or(u32::MAX)
}

pub(crate) unsafe extern "C" fn physics_add_force(
    host: *mut c_void,
    entity: AckeeEntity,
    force: *const AckeeVec3,
) -> AckeeStatus {
    // SAFETY: the module passes null or a readable vector.
    let Some(force) = (unsafe { vec3(force) }) else {
        return ACKEE_ERROR;
    };
    body_op(host, |p| p.add_force(from_abi_entity(entity), force))
}

pub(crate) unsafe extern "C" fn physics_add_force_at_point(
    host: *mut c_void,
    entity: AckeeEntity,
    force: *const AckeeVec3,
    point: *const AckeeVec3,
) -> AckeeStatus {
    // SAFETY: the module passes null or readable vectors.
    let (Some(force), Some(point)) = (unsafe { vec3(force) }, unsafe { vec3(point) }) else {
        return ACKEE_ERROR;
    };
    body_op(host, |p| {
        p.add_force_at_point(from_abi_entity(entity), force, point)
    })
}

pub(crate) unsafe extern "C" fn physics_add_torque(
    host: *mut c_void,
    entity: AckeeEntity,
    torque: *const AckeeVec3,
) -> AckeeStatus {
    // SAFETY: the module passes null or a readable vector.
    let Some(torque) = (unsafe { vec3(torque) }) else {
        return ACKEE_ERROR;
    };
    body_op(host, |p| p.add_torque(from_abi_entity(entity), torque))
}

pub(crate) unsafe extern "C" fn physics_apply_impulse_at_point(
    host: *mut c_void,
    entity: AckeeEntity,
    impulse: *const AckeeVec3,
    point: *const AckeeVec3,
) -> AckeeStatus {
    // SAFETY: the module passes null or readable vectors.
    let (Some(impulse), Some(point)) = (unsafe { vec3(impulse) }, unsafe { vec3(point) }) else {
        return ACKEE_ERROR;
    };
    body_op(host, |p| {
        p.apply_impulse_at_point(from_abi_entity(entity), impulse, point)
    })
}

pub(crate) unsafe extern "C" fn physics_apply_torque_impulse(
    host: *mut c_void,
    entity: AckeeEntity,
    impulse: *const AckeeVec3,
) -> AckeeStatus {
    // SAFETY: the module passes null or a readable vector.
    let Some(impulse) = (unsafe { vec3(impulse) }) else {
        return ACKEE_ERROR;
    };
    body_op(host, |p| {
        p.apply_torque_impulse(from_abi_entity(entity), impulse)
    })
}

pub(crate) unsafe extern "C" fn angular_velocity_get(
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
            .and_then(|p| p.angular_velocity(from_abi_entity(entity)));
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

pub(crate) unsafe extern "C" fn angular_velocity_set(
    host: *mut c_void,
    entity: AckeeEntity,
    value: *const AckeeVec3,
) -> AckeeStatus {
    // SAFETY: the module passes null or a readable vector.
    let Some(value) = (unsafe { vec3(value) }) else {
        return ACKEE_ERROR;
    };
    body_op(host, |p| {
        p.set_angular_velocity(from_abi_entity(entity), value)
    })
}

pub(crate) unsafe extern "C" fn physics_layer_mask(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
) -> u32 {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return 0;
    };
    with_host(host, 0, |_, world| {
        world
            .resource::<Physics>()
            .and_then(|p| p.collision_layers().index(name))
            .map_or(0, |index| 1 << index)
    })
}

pub(crate) unsafe extern "C" fn raycast_layers(
    host: *mut c_void,
    origin: *const AckeeVec3,
    direction: *const AckeeVec3,
    max_distance: f32,
    exclude: AckeeEntity,
    mask: u32,
    out: *mut AckeeRayHit,
) -> bool {
    // SAFETY: the module passes null or readable vectors.
    let (Some(origin), Some(direction)) = (unsafe { vec3(origin) }, unsafe { vec3(direction) })
    else {
        return false;
    };
    with_host(host, false, |_, world| {
        raycast_into(
            world,
            origin,
            direction,
            max_distance,
            exclude,
            LayerMask(mask),
            out,
        )
    })
}

pub(crate) unsafe extern "C" fn overlaps_layers(
    host: *mut c_void,
    entity: AckeeEntity,
    mask: u32,
    out: *mut AckeeEntity,
    capacity: u32,
) -> u32 {
    with_host(host, 0, |_, world| {
        overlaps_into(world, entity, LayerMask(mask), out, capacity)
    })
}

/// Writes overlap results the ABI way: up to `capacity` to `out`, and how many there are.
fn write_entities(entities: &[ackee_ecs::Entity], out: *mut AckeeEntity, capacity: u32) -> u32 {
    if !out.is_null() {
        for (i, e) in entities.iter().take(capacity as usize).enumerate() {
            // SAFETY: the module guarantees `out` holds `capacity` entities.
            unsafe { out.add(i).write(to_abi_entity(*e)) };
        }
    }
    u32::try_from(entities.len()).unwrap_or(u32::MAX)
}

fn abi_quat(rotation: *const AckeeQuat) -> Option<Quat> {
    // SAFETY: the module passes null or a readable quaternion.
    let q = unsafe { rotation.as_ref() }?;
    Some(Quat::from_xyzw(q.x, q.y, q.z, q.w))
}

pub(crate) unsafe extern "C" fn overlap_sphere(
    host: *mut c_void,
    center: *const AckeeVec3,
    radius: f32,
    mask: u32,
    out: *mut AckeeEntity,
    capacity: u32,
) -> u32 {
    // SAFETY: the module passes null or a readable vector.
    let Some(center) = (unsafe { vec3(center) }) else {
        return 0;
    };
    with_host(host, 0, |_, world| {
        let found = world
            .resource::<Physics>()
            .map(|p| p.overlap_sphere(center, radius, LayerMask(mask)))
            .unwrap_or_default();
        write_entities(&found, out, capacity)
    })
}

pub(crate) unsafe extern "C" fn overlap_box(
    host: *mut c_void,
    center: *const AckeeVec3,
    half_extents: *const AckeeVec3,
    rotation: *const AckeeQuat,
    mask: u32,
    out: *mut AckeeEntity,
    capacity: u32,
) -> u32 {
    // SAFETY: the module passes null or readable values.
    let (Some(center), Some(half), Some(rotation)) = (
        unsafe { vec3(center) },
        unsafe { vec3(half_extents) },
        abi_quat(rotation),
    ) else {
        return 0;
    };
    with_host(host, 0, |_, world| {
        let found = world
            .resource::<Physics>()
            .map(|p| p.overlap_box(center, half, rotation, LayerMask(mask)))
            .unwrap_or_default();
        write_entities(&found, out, capacity)
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) unsafe extern "C" fn overlap_capsule(
    host: *mut c_void,
    center: *const AckeeVec3,
    half_height: f32,
    radius: f32,
    rotation: *const AckeeQuat,
    mask: u32,
    out: *mut AckeeEntity,
    capacity: u32,
) -> u32 {
    // SAFETY: the module passes null or readable values.
    let (Some(center), Some(rotation)) = (unsafe { vec3(center) }, abi_quat(rotation)) else {
        return 0;
    };
    with_host(host, 0, |_, world| {
        let found = world
            .resource::<Physics>()
            .map(|p| p.overlap_capsule(center, half_height, radius, rotation, LayerMask(mask)))
            .unwrap_or_default();
        write_entities(&found, out, capacity)
    })
}

pub(crate) unsafe extern "C" fn shape_cast(
    host: *mut c_void,
    shape: *const AckeeShape,
    position: *const AckeeVec3,
    rotation: *const AckeeQuat,
    direction: *const AckeeVec3,
    max_distance: f32,
    exclude: AckeeEntity,
    mask: u32,
    out: *mut AckeeShapeHit,
) -> bool {
    // SAFETY: the module passes null or readable values.
    let (Some(shape), Some(position), Some(rotation), Some(direction)) = (
        unsafe { shape.as_ref() }.and_then(shape_desc),
        unsafe { vec3(position) },
        unsafe { rotation.as_ref() },
        unsafe { vec3(direction) },
    ) else {
        return false;
    };
    let rotation = Quat::from_xyzw(rotation.x, rotation.y, rotation.z, rotation.w);
    with_host(host, false, |_, world| {
        let exclude = (exclude.generation != 0).then(|| from_abi_entity(exclude));
        let Some(hit) = world.resource::<Physics>().and_then(|p| {
            p.shape_cast(
                &shape,
                position,
                rotation,
                direction,
                max_distance,
                exclude,
                LayerMask(mask),
            )
        }) else {
            return false;
        };
        if !out.is_null() {
            let value = AckeeShapeHit {
                entity: to_abi_entity(hit.entity),
                distance: hit.distance,
                point: abi_vec3(hit.point),
                normal: abi_vec3(hit.normal),
                started_inside: hit.started_inside,
            };
            // SAFETY: `out` is non-null and writable (module contract).
            unsafe { out.write(value) };
        }
        true
    })
}

pub(crate) unsafe extern "C" fn joint_get_position(
    host: *mut c_void,
    entity: AckeeEntity,
    axis: u32,
    out: *mut f32,
) -> AckeeStatus {
    let Some(axis) = joint_axis(axis) else {
        return ACKEE_ERROR;
    };
    if out.is_null() {
        return ACKEE_ERROR;
    }
    with_host(host, ACKEE_ERROR, |_, world| {
        let position = world
            .resource::<Physics>()
            .and_then(|p| p.joint_position(from_abi_entity(entity), axis));
        match position {
            Some(position) => {
                // SAFETY: `out` is non-null and writable (module contract).
                unsafe { out.write(position) };
                ACKEE_OK
            }
            None => ACKEE_ERROR,
        }
    })
}

pub(crate) unsafe extern "C" fn joint_set_motor_target(
    host: *mut c_void,
    entity: AckeeEntity,
    axis: u32,
    target_position: f32,
    target_velocity: f32,
) -> AckeeStatus {
    let Some(axis) = joint_axis(axis) else {
        return ACKEE_ERROR;
    };
    body_op(host, |p| {
        p.set_joint_motor_target(
            from_abi_entity(entity),
            axis,
            target_position,
            target_velocity,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_and_axes_map_from_constants() {
        assert_eq!(
            shape_desc(&AckeeShape {
                type_: ACKEE_SHAPE_ROUND_CUBOID,
                radius: 0.1,
                half_height: 0.0,
                half_extents: AckeeVec3 {
                    x: 1.0,
                    y: 2.0,
                    z: 3.0
                },
            }),
            Some(ShapeDesc::RoundCuboid {
                half_extents: [1.0, 2.0, 3.0],
                border_radius: 0.1
            })
        );
        assert_eq!(
            shape_desc(&AckeeShape {
                type_: ACKEE_SHAPE_CAPSULE,
                radius: 0.5,
                half_height: 1.0,
                half_extents: AckeeVec3::default(),
            }),
            Some(ShapeDesc::Capsule {
                half_height: 1.0,
                radius: 0.5
            })
        );
        assert_eq!(shape_desc(&AckeeShape::default()), None);
        assert_eq!(
            joint_axis(ACKEE_JOINT_AXIS_ANGULAR_Z),
            Some(JointAxisDesc::AngularZ)
        );
        assert_eq!(joint_axis(6), None);
    }
}
