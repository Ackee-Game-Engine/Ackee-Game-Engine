//! ABI 1.5 engine functions: forces and torques, angular velocity, collision-layer masks,
//! shape casts and joints.

use crate::api::HostState;

use ackee_abi_core::{OptOut, Out, SliceOut};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_physics::{JointAxisDesc, LayerMask, Physics, ShapeDesc};
use ackee_script_api::*;

use crate::api_gameplay::{abi_vec3, quat_of, vec3_of};
use crate::{from_abi_entity, to_abi_entity};

/// Runs a body operation on the physics resource; `ACKEE_ERROR` without physics or a body.
fn body_op(world: &mut World, op: impl FnOnce(&mut Physics) -> bool) -> AckeeStatus {
    let ok = world.resource_mut::<Physics>().is_some_and(op);
    if ok { ACKEE_OK } else { ACKEE_ERROR }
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
    out: &OptOut<'_, AckeeRayHit>,
) -> bool {
    let exclude = (exclude.generation != 0).then(|| from_abi_entity(exclude));
    let Some(hit) = world
        .resource::<Physics>()
        .and_then(|p| p.raycast_layers(origin, direction, max_distance, exclude, mask))
    else {
        return false;
    };
    out.set(AckeeRayHit {
        entity: to_abi_entity(hit.entity),
        distance: hit.distance,
        point: abi_vec3(hit.point),
        normal: abi_vec3(hit.normal),
    });
    true
}

/// Writes the masked overlaps of an entity's collider (sorted by index) into `out`; shared
/// with the all-layers `overlaps` of ABI 1.1.
pub(crate) fn overlaps_into(
    world: &World,
    entity: AckeeEntity,
    mask: LayerMask,
    out: &SliceOut<'_, AckeeEntity>,
) -> u32 {
    let mut entities = world
        .resource::<Physics>()
        .map(|p| p.overlapping_layers(from_abi_entity(entity), mask))
        .unwrap_or_default();
    entities.sort_by_key(|e| e.index());
    out.fill(entities.iter().map(|e| to_abi_entity(*e)));
    u32::try_from(entities.len()).unwrap_or(u32::MAX)
}

pub(crate) fn physics_add_force(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    force: AckeeVec3,
) -> AckeeStatus {
    body_op(world, |p| {
        p.add_force(from_abi_entity(entity), vec3_of(force))
    })
}

pub(crate) fn physics_add_force_at_point(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    force: AckeeVec3,
    point: AckeeVec3,
) -> AckeeStatus {
    body_op(world, |p| {
        p.add_force_at_point(from_abi_entity(entity), vec3_of(force), vec3_of(point))
    })
}

pub(crate) fn physics_add_torque(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    torque: AckeeVec3,
) -> AckeeStatus {
    body_op(world, |p| {
        p.add_torque(from_abi_entity(entity), vec3_of(torque))
    })
}

pub(crate) fn physics_apply_impulse_at_point(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    impulse: AckeeVec3,
    point: AckeeVec3,
) -> AckeeStatus {
    body_op(world, |p| {
        p.apply_impulse_at_point(from_abi_entity(entity), vec3_of(impulse), vec3_of(point))
    })
}

pub(crate) fn physics_apply_torque_impulse(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    impulse: AckeeVec3,
) -> AckeeStatus {
    body_op(world, |p| {
        p.apply_torque_impulse(from_abi_entity(entity), vec3_of(impulse))
    })
}

pub(crate) fn angular_velocity_get(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: Out<'_, AckeeVec3>,
) -> AckeeStatus {
    let velocity = world
        .resource::<Physics>()
        .and_then(|p| p.angular_velocity(from_abi_entity(entity)));
    match velocity {
        Some(v) => {
            out.write(abi_vec3(v));
            ACKEE_OK
        }
        None => ACKEE_ERROR,
    }
}

pub(crate) fn angular_velocity_set(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    value: AckeeVec3,
) -> AckeeStatus {
    body_op(world, |p| {
        p.set_angular_velocity(from_abi_entity(entity), vec3_of(value))
    })
}

pub(crate) fn physics_layer_mask(_: &mut HostState, world: &mut World, name: &str) -> u32 {
    world
        .resource::<Physics>()
        .and_then(|p| p.collision_layers().index(name))
        .map_or(0, |index| 1 << index)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn raycast_layers(
    _: &mut HostState,
    world: &mut World,
    origin: AckeeVec3,
    direction: AckeeVec3,
    max_distance: f32,
    exclude: AckeeEntity,
    mask: u32,
    out: OptOut<'_, AckeeRayHit>,
) -> bool {
    let origin = crate::api_gameplay::vec3_of(origin);
    let direction = crate::api_gameplay::vec3_of(direction);
    raycast_into(
        world,
        origin,
        direction,
        max_distance,
        exclude,
        LayerMask(mask),
        &out,
    )
}

pub(crate) fn overlaps_layers(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    mask: u32,
    out: SliceOut<'_, AckeeEntity>,
) -> u32 {
    overlaps_into(world, entity, LayerMask(mask), &out)
}

/// Writes overlap results the ABI way: as many as fit to `out`, and how many there are.
fn write_entities(entities: &[ackee_ecs::Entity], out: &SliceOut<'_, AckeeEntity>) -> u32 {
    out.fill(entities.iter().map(|e| to_abi_entity(*e)));
    u32::try_from(entities.len()).unwrap_or(u32::MAX)
}

pub(crate) fn overlap_sphere(
    _: &mut HostState,
    world: &mut World,
    center: AckeeVec3,
    radius: f32,
    mask: u32,
    out: SliceOut<'_, AckeeEntity>,
) -> u32 {
    let center = crate::api_gameplay::vec3_of(center);
    let found = world
        .resource::<Physics>()
        .map(|p| p.overlap_sphere(center, radius, LayerMask(mask)))
        .unwrap_or_default();
    write_entities(&found, &out)
}

pub(crate) fn overlap_box(
    _: &mut HostState,
    world: &mut World,
    center: AckeeVec3,
    half_extents: AckeeVec3,
    rotation: AckeeQuat,
    mask: u32,
    out: SliceOut<'_, AckeeEntity>,
) -> u32 {
    let found = world
        .resource::<Physics>()
        .map(|p| {
            p.overlap_box(
                vec3_of(center),
                vec3_of(half_extents),
                quat_of(rotation),
                LayerMask(mask),
            )
        })
        .unwrap_or_default();
    write_entities(&found, &out)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn overlap_capsule(
    _: &mut HostState,
    world: &mut World,
    center: AckeeVec3,
    half_height: f32,
    radius: f32,
    rotation: AckeeQuat,
    mask: u32,
    out: SliceOut<'_, AckeeEntity>,
) -> u32 {
    let (center, rotation) = (vec3_of(center), quat_of(rotation));
    let found = world
        .resource::<Physics>()
        .map(|p| p.overlap_capsule(center, half_height, radius, rotation, LayerMask(mask)))
        .unwrap_or_default();
    write_entities(&found, &out)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn shape_cast(
    _: &mut HostState,
    world: &mut World,
    shape: AckeeShape,
    position: AckeeVec3,
    rotation: AckeeQuat,
    direction: AckeeVec3,
    max_distance: f32,
    exclude: AckeeEntity,
    mask: u32,
    out: OptOut<'_, AckeeShapeHit>,
) -> bool {
    let Some(shape) = shape_desc(&shape) else {
        return false;
    };
    let exclude = (exclude.generation != 0).then(|| from_abi_entity(exclude));
    let Some(hit) = world.resource::<Physics>().and_then(|p| {
        p.shape_cast(
            &shape,
            vec3_of(position),
            quat_of(rotation),
            vec3_of(direction),
            max_distance,
            exclude,
            LayerMask(mask),
        )
    }) else {
        return false;
    };
    out.set(AckeeShapeHit {
        entity: to_abi_entity(hit.entity),
        distance: hit.distance,
        point: abi_vec3(hit.point),
        normal: abi_vec3(hit.normal),
        started_inside: hit.started_inside,
    });
    true
}

pub(crate) fn joint_get_position(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    axis: u32,
    out: Out<'_, f32>,
) -> AckeeStatus {
    let Some(axis) = joint_axis(axis) else {
        return ACKEE_ERROR;
    };
    let position = world
        .resource::<Physics>()
        .and_then(|p| p.joint_position(from_abi_entity(entity), axis));
    match position {
        Some(position) => {
            out.write(position);
            ACKEE_OK
        }
        None => ACKEE_ERROR,
    }
}

pub(crate) fn joint_set_motor_target(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    axis: u32,
    target_position: f32,
    target_velocity: f32,
) -> AckeeStatus {
    let Some(axis) = joint_axis(axis) else {
        return ACKEE_ERROR;
    };
    body_op(world, |p| {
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
