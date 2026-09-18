//! Lines the scene view draws for lights, light probe volumes, colliders, joints and ragdolls:
//! how far a point light reaches, a spot light's cones, a probe volume's box and probes, a
//! collider's shape, a joint's anchor, axis and limits (arcs and cones), and a ragdoll's bone
//! shapes and joint limits. All in world space.

use ackee_engine::asset::animation::Skeleton;
use ackee_engine::asset::probes::ProbeVolumeData;
use ackee_engine::core::math::{EulerRot, Mat4, Quat, Vec3};
use ackee_engine::ecs::Entity;
use ackee_engine::ragdoll::{RagdollAsset, RagdollShape};
use ackee_engine::render::{PointLight, SpotLight};
use ackee_engine::scene::Transform;
use ackee_engine::scene::format::{
    AxisMode, ColliderDesc, JointAxisDesc, JointDesc, JointKind, LightProbesDesc, ShapeDesc,
};
use ackee_engine::scene::volume::{RenderVolumeDesc, VolumeShapeDesc};

use crate::Editor;

/// What a gizmo line outlines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GizmoShape {
    /// Where a point or spot light's light ends.
    LightRange,
    /// A spot light's full-strength inner cone.
    InnerCone,
    /// A light probe volume's box.
    ProbeVolume,
    /// A render volume's shape: where its profile begins to apply.
    RenderVolume,
    /// Where a render volume's profile applies in full, inside its blend distance.
    RenderVolumeInner,
    /// A collider's shape.
    Collider,
    /// A joint's anchor cross and axis.
    JointAnchor,
    /// A joint's limits: arcs about an axis, cones for a ball joint, a segment for a slider.
    JointLimit,
    /// A ragdoll bone's body shape.
    RagdollBone,
    /// A ragdoll joint's swing and twist limits.
    RagdollLimit,
    /// A terrain brush's reach, following the ground.
    TerrainBrush,
    /// Where a terrain brush works at full strength (its hardness).
    TerrainBrushInner,
}

/// A world-space line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GizmoLine {
    pub from: Vec3,
    pub to: Vec3,
    pub shape: GizmoShape,
}

/// Segments per circle.
const CIRCLE_SEGMENTS: usize = 48;
/// Probes drawn per volume at most.
const MAX_PROBE_POINTS: usize = 4096;

fn circle(center: Vec3, u: Vec3, v: Vec3, radius: f32, shape: GizmoShape) -> Vec<GizmoLine> {
    let point = |i: usize| {
        let angle = i as f32 / CIRCLE_SEGMENTS as f32 * std::f32::consts::TAU;
        center + (u * angle.cos() + v * angle.sin()) * radius
    };
    (0..CIRCLE_SEGMENTS)
        .map(|i| GizmoLine {
            from: point(i),
            to: point(i + 1),
            shape,
        })
        .collect()
}

/// Three great circles of radius `range` around a point light.
pub fn point_light_lines(transform: &Transform, light: &PointLight) -> Vec<GizmoLine> {
    let center = transform.translation;
    [(Vec3::X, Vec3::Y), (Vec3::X, Vec3::Z), (Vec3::Y, Vec3::Z)]
        .into_iter()
        .flat_map(|(u, v)| circle(center, u, v, light.range, GizmoShape::LightRange))
        .collect()
}

/// A spot light's outer cone out to its range (a circle and four edges) and its inner cone's
/// circle.
pub fn spot_light_lines(transform: &Transform, light: &SpotLight) -> Vec<GizmoLine> {
    let apex = transform.translation;
    let forward = transform.forward();
    let (u, v) = forward.any_orthonormal_pair();
    let outer = light.outer_angle.clamp(0.0, 89f32.to_radians());
    let inner = light.inner_angle.clamp(0.0, outer);
    let mut lines = Vec::new();
    for (angle, shape) in [
        (outer, GizmoShape::LightRange),
        (inner, GizmoShape::InnerCone),
    ] {
        let center = apex + forward * (light.range * angle.cos());
        let radius = light.range * angle.sin();
        lines.extend(circle(center, u, v, radius, shape));
        if shape == GizmoShape::LightRange {
            for direction in [u, -u, v, -v] {
                lines.push(GizmoLine {
                    from: apex,
                    to: center + direction * radius,
                    shape,
                });
            }
        }
    }
    lines
}

/// A probe volume's box around `center`.
pub fn probe_volume_lines(center: Vec3, probes: &LightProbesDesc) -> Vec<GizmoLine> {
    let half = Vec3::from(probes.size) * 0.5;
    let corner = |i: usize| {
        center
            + Vec3::new(
                if i & 1 == 0 { -half.x } else { half.x },
                if i & 2 == 0 { -half.y } else { half.y },
                if i & 4 == 0 { -half.z } else { half.z },
            )
    };
    // Corners differ in one bit along each edge.
    let mut lines = Vec::with_capacity(12);
    for i in 0..8 {
        for bit in [1, 2, 4] {
            if i & bit == 0 {
                lines.push(GizmoLine {
                    from: corner(i),
                    to: corner(i | bit),
                    shape: GizmoShape::ProbeVolume,
                });
            }
        }
    }
    lines
}

/// A render volume's shape, and the inner surface its profile applies in full inside.
///
/// Two outlines, not one: a volume is a boundary and a blend distance, and only drawing the
/// boundary hides the half of it that decides what the camera actually sees.
pub fn render_volume_lines(transform: &Transform, volume: &RenderVolumeDesc) -> Vec<GizmoLine> {
    let matrix = transform.matrix();
    let mut lines = Vec::new();
    let blend = volume.blend.max(0.0);
    match volume.shape {
        VolumeShapeDesc::Global => {}
        VolumeShapeDesc::Box { size } => {
            let half = Vec3::from(size).abs() * 0.5;
            lines.extend(box_lines(&matrix, half, GizmoShape::RenderVolume));
            // The inner box is the outer one pulled in by the blend distance, and vanishes
            // once the blend distance is more than half the box.
            let inner = half - Vec3::splat(blend);
            if blend > 0.0 && inner.min_element() > 0.0 {
                lines.extend(box_lines(&matrix, inner, GizmoShape::RenderVolumeInner));
            }
        }
        VolumeShapeDesc::Sphere { radius } => {
            let radius = radius.abs();
            lines.extend(sphere_lines(&matrix, radius, GizmoShape::RenderVolume));
            if blend > 0.0 && radius - blend > 0.0 {
                lines.extend(sphere_lines(
                    &matrix,
                    radius - blend,
                    GizmoShape::RenderVolumeInner,
                ));
            }
        }
    }
    lines
}

/// The twelve edges of a box with these half extents, in a transform's space.
fn box_lines(matrix: &Mat4, half: Vec3, shape: GizmoShape) -> Vec<GizmoLine> {
    let corner = |i: usize| {
        matrix.transform_point3(Vec3::new(
            if i & 1 == 0 { -half.x } else { half.x },
            if i & 2 == 0 { -half.y } else { half.y },
            if i & 4 == 0 { -half.z } else { half.z },
        ))
    };
    let mut lines = Vec::with_capacity(12);
    for i in 0..8 {
        for bit in [1, 2, 4] {
            if i & bit == 0 {
                lines.push(GizmoLine {
                    from: corner(i),
                    to: corner(i | bit),
                    shape,
                });
            }
        }
    }
    lines
}

/// Three great circles of a sphere, in a transform's space.
fn sphere_lines(matrix: &Mat4, radius: f32, shape: GizmoShape) -> Vec<GizmoLine> {
    let center = matrix.transform_point3(Vec3::ZERO);
    let axis = |v: Vec3| matrix.transform_vector3(v).normalize_or_zero();
    let (x, y, z) = (axis(Vec3::X), axis(Vec3::Y), axis(Vec3::Z));
    let mut lines = circle(center, x, y, radius, shape);
    lines.extend(circle(center, y, z, radius, shape));
    lines.extend(circle(center, z, x, radius, shape));
    lines
}

/// Where a volume's probes are, as `ackee bake` places them (at most 4096).
pub fn probe_points(center: Vec3, probes: &LightProbesDesc) -> Vec<Vec3> {
    let counts = ProbeVolumeData::counts_for(probes.size, probes.spacing);
    let half = Vec3::from(probes.size) * 0.5;
    let volume = ProbeVolumeData {
        min: (center - half).to_array(),
        max: (center + half.max(Vec3::splat(5e-4))).to_array(),
        counts,
        probes: Vec::new(),
    };
    (0..ProbeVolumeData::probe_count(counts).min(MAX_PROBE_POINTS))
        .map(|i| volume.position(volume.cell(i)))
        .collect()
}

/// A part of a circle from `from` to `to` radians in the plane of `u` and `v`.
fn arc(
    center: Vec3,
    u: Vec3,
    v: Vec3,
    radius: f32,
    from: f32,
    to: f32,
    shape: GizmoShape,
) -> Vec<GizmoLine> {
    let segments = ((to - from).abs() / std::f32::consts::TAU * CIRCLE_SEGMENTS as f32)
        .ceil()
        .max(1.0) as usize;
    let point = |i: usize| {
        let angle = from + (to - from) * i as f32 / segments as f32;
        center + (u * angle.cos() + v * angle.sin()) * radius
    };
    (0..segments)
        .map(|i| GizmoLine {
            from: point(i),
            to: point(i + 1),
            shape,
        })
        .collect()
}

fn line(from: Vec3, to: Vec3, shape: GizmoShape) -> GizmoLine {
    GizmoLine { from, to, shape }
}

/// The outline of a primitive shape placed at `position` with `rotation`. Mesh shapes and
/// height fields have no outline.
pub fn shape_lines(
    position: Vec3,
    rotation: Quat,
    shape: &ShapeDesc,
    kind: GizmoShape,
) -> Vec<GizmoLine> {
    let at = |local: Vec3| position + rotation * local;
    let (x, y, z) = (rotation * Vec3::X, rotation * Vec3::Y, rotation * Vec3::Z);
    let mut lines = Vec::new();
    let mut box_lines = |half: Vec3| {
        let corner = |i: usize| {
            at(Vec3::new(
                if i & 1 == 0 { -half.x } else { half.x },
                if i & 2 == 0 { -half.y } else { half.y },
                if i & 4 == 0 { -half.z } else { half.z },
            ))
        };
        for i in 0..8 {
            for bit in [1, 2, 4] {
                if i & bit == 0 {
                    lines.push(line(corner(i), corner(i | bit), kind));
                }
            }
        }
    };
    match shape {
        ShapeDesc::Cuboid { half_extents } => box_lines(Vec3::from(*half_extents)),
        ShapeDesc::RoundCuboid {
            half_extents,
            border_radius,
        } => box_lines(Vec3::from(*half_extents) + Vec3::splat(*border_radius)),
        ShapeDesc::Ball { radius } => {
            for (u, v) in [(x, y), (x, z), (y, z)] {
                lines.extend(circle(position, u, v, *radius, kind));
            }
        }
        ShapeDesc::Capsule {
            half_height,
            radius,
        }
        | ShapeDesc::Cylinder {
            half_height,
            radius,
        } => {
            let (top, bottom) = (at(Vec3::Y * *half_height), at(Vec3::NEG_Y * *half_height));
            lines.extend(circle(top, x, z, *radius, kind));
            lines.extend(circle(bottom, x, z, *radius, kind));
            for side in [x, -x, z, -z] {
                lines.push(line(top + side * *radius, bottom + side * *radius, kind));
            }
            if matches!(shape, ShapeDesc::Capsule { .. }) {
                let half = std::f32::consts::PI;
                for (u, v) in [(x, y), (z, y)] {
                    lines.extend(arc(top, u, v, *radius, 0.0, half, kind));
                    lines.extend(arc(bottom, u, v, *radius, half, 2.0 * half, kind));
                }
            }
        }
        ShapeDesc::Cone {
            half_height,
            radius,
        } => {
            let (tip, base) = (at(Vec3::Y * *half_height), at(Vec3::NEG_Y * *half_height));
            lines.extend(circle(base, x, z, *radius, kind));
            for side in [x, -x, z, -z] {
                lines.push(line(tip, base + side * *radius, kind));
            }
        }
        ShapeDesc::ConvexHull { .. }
        | ShapeDesc::TriMesh { .. }
        | ShapeDesc::HeightField { .. } => {}
    }
    lines
}

/// A collider's outline where its entity is.
pub fn collider_lines(transform: &Transform, collider: &ColliderDesc) -> Vec<GizmoLine> {
    shape_lines(
        transform.translation,
        transform.rotation,
        &collider.shape,
        GizmoShape::Collider,
    )
}

/// Radius of the arcs drawn for angular limits, in meters.
const LIMIT_RADIUS: f32 = 0.25;
/// Half the length of the anchor cross and the axis line.
const ANCHOR_SIZE: f32 = 0.12;

/// An angular limit as an arc about `axis` (the frame's `u` and `v` span its plane), with
/// lines from the center to its ends.
fn angular_limit(
    center: Vec3,
    u: Vec3,
    v: Vec3,
    degrees: [f32; 2],
    shape: GizmoShape,
) -> Vec<GizmoLine> {
    let (from, to) = (degrees[0].to_radians(), degrees[1].to_radians());
    let mut lines = arc(center, u, v, LIMIT_RADIUS, from, to, shape);
    for angle in [from, to] {
        lines.push(line(
            center,
            center + (u * angle.cos() + v * angle.sin()) * LIMIT_RADIUS,
            shape,
        ));
    }
    lines
}

/// A ball joint's swing cone: `swing1` degrees about `y` and `swing2` about `z`, around the
/// `x` axis, plus the twist range about `x`.
#[allow(clippy::too_many_arguments)]
fn swing_twist_lines(
    center: Vec3,
    x: Vec3,
    y: Vec3,
    z: Vec3,
    swing1: Option<f32>,
    swing2: Option<f32>,
    twist: Option<[f32; 2]>,
    shape: GizmoShape,
) -> Vec<GizmoLine> {
    let mut lines = Vec::new();
    // Swinging about Y tilts the axis in the X-Z plane; about Z, in the X-Y plane.
    if let Some(s1) = swing1 {
        lines.extend(angular_limit(center, x, z, [-s1, s1], shape));
    }
    if let Some(s2) = swing2 {
        lines.extend(angular_limit(center, x, y, [-s2, s2], shape));
    }
    if let (Some(s1), Some(s2)) = (swing1, swing2) {
        // The cone's rim: every direction at the two swings' extents.
        let (a, b) = (s1.to_radians(), s2.to_radians());
        let point = |i: usize| {
            let t = i as f32 / CIRCLE_SEGMENTS as f32 * std::f32::consts::TAU;
            let (about_y, about_z) = (a * t.cos(), b * t.sin());
            let direction =
                Quat::from_axis_angle(y, -about_y) * Quat::from_axis_angle(z, about_z) * x;
            center + direction * LIMIT_RADIUS
        };
        for i in 0..CIRCLE_SEGMENTS {
            lines.push(line(point(i), point(i + 1), shape));
        }
    }
    if let Some(twist) = twist {
        lines.extend(angular_limit(center + x * LIMIT_RADIUS, y, z, twist, shape));
    }
    lines
}

/// A joint's anchor cross, its axis, and its limits, where its entity is.
pub fn joint_lines(transform: &Transform, joint: &JointDesc) -> Vec<GizmoLine> {
    let anchor = transform.translation + transform.rotation * Vec3::from(joint.anchor);
    let axis = transform.rotation * Vec3::from(joint.axis).try_normalize().unwrap_or(Vec3::X);
    let (y, z) = axis.any_orthonormal_pair();
    let x = axis;
    let mut lines = Vec::new();
    for direction in [Vec3::X, Vec3::Y, Vec3::Z] {
        lines.push(line(
            anchor - direction * ANCHOR_SIZE,
            anchor + direction * ANCHOR_SIZE,
            GizmoShape::JointAnchor,
        ));
    }
    lines.push(line(
        anchor,
        anchor + x * LIMIT_RADIUS,
        GizmoShape::JointAnchor,
    ));
    let limit = GizmoShape::JointLimit;
    match &joint.kind {
        JointKind::Fixed => {}
        JointKind::Revolute { limits } => match limits {
            Some(limits) => lines.extend(angular_limit(anchor, y, z, *limits, limit)),
            None => lines.extend(circle(anchor, y, z, LIMIT_RADIUS, limit)),
        },
        JointKind::Prismatic { limits } => {
            let [min, max] = limits.unwrap_or([-0.5, 0.5]);
            lines.push(line(anchor + x * min, anchor + x * max, limit));
            for end in [min, max] {
                lines.push(line(
                    anchor + x * end - y * 0.05,
                    anchor + x * end + y * 0.05,
                    limit,
                ));
            }
        }
        JointKind::Distance { min, max } => {
            lines.extend(circle(anchor, y, z, *max, limit));
            if *min > 0.0 {
                lines.extend(circle(anchor, y, z, *min, limit));
            }
        }
        JointKind::Rope { max } => lines.extend(circle(anchor, y, z, *max, limit)),
        JointKind::Spherical {
            swing1,
            swing2,
            twist,
        } => lines.extend(swing_twist_lines(
            anchor, x, y, z, *swing1, *swing2, *twist, limit,
        )),
        JointKind::Generic { axes } => {
            for (axis_desc, mode) in JointAxisDesc::ALL.iter().zip(axes) {
                let AxisMode::Limited([min, max]) = mode else {
                    continue;
                };
                match axis_desc {
                    JointAxisDesc::LinearX | JointAxisDesc::LinearY | JointAxisDesc::LinearZ => {
                        let along = match axis_desc {
                            JointAxisDesc::LinearX => x,
                            JointAxisDesc::LinearY => y,
                            _ => z,
                        };
                        lines.push(line(anchor + along * *min, anchor + along * *max, limit));
                    }
                    JointAxisDesc::AngularX => {
                        lines.extend(angular_limit(anchor, y, z, [*min, *max], limit));
                    }
                    JointAxisDesc::AngularY => {
                        lines.extend(angular_limit(anchor, z, x, [*min, *max], limit));
                    }
                    JointAxisDesc::AngularZ => {
                        lines.extend(angular_limit(anchor, x, y, [*min, *max], limit));
                    }
                }
            }
        }
    }
    lines
}

/// A ragdoll's bone shapes and joint limits for a skeleton posed by `globals` (each joint's
/// model-space transform), on an entity at `entity_world`.
pub fn ragdoll_lines(
    entity_world: Mat4,
    skeleton: &Skeleton,
    globals: &[Mat4],
    asset: &RagdollAsset,
) -> Vec<GizmoLine> {
    let mut lines = Vec::new();
    for bone in &asset.bones {
        let Some(joint) = skeleton.joint_index(&bone.bone) else {
            continue;
        };
        let Some(global) = globals.get(joint) else {
            continue;
        };
        let (_, rotation, position) = (entity_world * *global).to_scale_rotation_translation();
        let rotation = rotation.normalize();
        let shape_rotation = rotation
            * Quat::from_euler(
                EulerRot::XYZ,
                bone.rotation[0].to_radians(),
                bone.rotation[1].to_radians(),
                bone.rotation[2].to_radians(),
            );
        let shape = match bone.shape {
            RagdollShape::Capsule {
                half_height,
                radius,
            } => ShapeDesc::Capsule {
                half_height,
                radius,
            },
            RagdollShape::Box { half_extents } => ShapeDesc::Cuboid { half_extents },
            RagdollShape::Sphere { radius } => ShapeDesc::Ball { radius },
        };
        lines.extend(shape_lines(
            position + rotation * Vec3::from(bone.offset),
            shape_rotation,
            &shape,
            GizmoShape::RagdollBone,
        ));
        if let Some(limits) = &bone.joint {
            // The joint frame's X runs along the bone (toward the shape's center).
            let along = Vec3::from(bone.offset).try_normalize().unwrap_or(Vec3::Y);
            let frame = rotation * Quat::from_rotation_arc(Vec3::X, along);
            let (x, y, z) = (frame * Vec3::X, frame * Vec3::Y, frame * Vec3::Z);
            lines.extend(swing_twist_lines(
                position,
                x,
                y,
                z,
                Some(limits.swing1),
                Some(limits.swing2),
                Some(limits.twist),
                GizmoShape::RagdollLimit,
            ));
        }
    }
    lines
}

/// A ragdoll's bone shapes at given world bone poses (bone order), for a preview.
pub fn ragdoll_pose_lines(asset: &RagdollAsset, poses: &[(Vec3, Quat)]) -> Vec<GizmoLine> {
    let mut lines = Vec::new();
    for (bone, (position, rotation)) in asset.bones.iter().zip(poses) {
        let shape = match bone.shape {
            RagdollShape::Capsule {
                half_height,
                radius,
            } => ShapeDesc::Capsule {
                half_height,
                radius,
            },
            RagdollShape::Box { half_extents } => ShapeDesc::Cuboid { half_extents },
            RagdollShape::Sphere { radius } => ShapeDesc::Ball { radius },
        };
        let shape_rotation = *rotation
            * Quat::from_euler(
                EulerRot::XYZ,
                bone.rotation[0].to_radians(),
                bone.rotation[1].to_radians(),
                bone.rotation[2].to_radians(),
            );
        lines.extend(shape_lines(
            *position + *rotation * Vec3::from(bone.offset),
            shape_rotation,
            &shape,
            GizmoShape::RagdollBone,
        ));
    }
    lines
}

/// Resizes a primitive shape by a scale ratio per axis, as a scale handle does: boxes by
/// axis, balls by the largest ratio, capsules, cylinders and cones by Y along their axis and
/// the larger of X and Z across it. Mesh shapes and height fields don't change.
pub fn scale_shape(shape: &mut ShapeDesc, ratio: Vec3) {
    let ratio = ratio.abs().max(Vec3::splat(1e-3));
    let across = ratio.x.max(ratio.z);
    match shape {
        ShapeDesc::Cuboid { half_extents } | ShapeDesc::RoundCuboid { half_extents, .. } => {
            *half_extents = (Vec3::from(*half_extents) * ratio).to_array();
        }
        ShapeDesc::Ball { radius } => *radius *= ratio.max_element(),
        ShapeDesc::Capsule {
            half_height,
            radius,
        }
        | ShapeDesc::Cylinder {
            half_height,
            radius,
        }
        | ShapeDesc::Cone {
            half_height,
            radius,
        } => {
            *half_height *= ratio.y;
            *radius *= across;
        }
        ShapeDesc::ConvexHull { .. }
        | ShapeDesc::TriMesh { .. }
        | ShapeDesc::HeightField { .. } => {}
    }
}

impl Editor {
    /// The gizmo lines of an entity's lights, light probe volume, collider and joint.
    /// Ragdolls have [`Editor::ragdoll_lines`].
    pub fn gizmo_lines(&self, entity: Entity) -> Vec<GizmoLine> {
        let Some(transform) = self.world_transform(entity) else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        if let Some(light) = self.world().get::<PointLight>(entity) {
            lines.extend(point_light_lines(&transform, light));
        }
        if let Some(light) = self.world().get::<SpotLight>(entity) {
            lines.extend(spot_light_lines(&transform, light));
        }
        if let Some(desc) = self.description(entity) {
            if let Some(probes) = &desc.light_probes {
                lines.extend(probe_volume_lines(transform.translation, probes));
            }
            if let Some(volume) = &desc.render_volume {
                lines.extend(render_volume_lines(&transform, volume));
            }
            if let Some(collider) = &desc.collider {
                lines.extend(collider_lines(&transform, collider));
            }
            if let Some(joint) = &desc.joint {
                lines.extend(joint_lines(&transform, joint));
            }
        }
        lines
    }

    /// Where an entity's light probe volume puts its probes, if it has one.
    pub fn probe_points(&self, entity: Entity) -> Vec<Vec3> {
        let (Some(transform), Some(probes)) = (
            self.world_transform(entity),
            self.description(entity).and_then(|d| d.light_probes),
        ) else {
            return Vec::new();
        };
        probe_points(transform.translation, &probes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_lights_draw_three_circles_at_their_range() {
        let transform = Transform::from_xyz(1.0, 2.0, 3.0);
        let lines = point_light_lines(
            &transform,
            &PointLight {
                range: 4.0,
                ..Default::default()
            },
        );
        assert_eq!(lines.len(), 3 * CIRCLE_SEGMENTS);
        for line in &lines {
            assert!((line.from.distance(transform.translation) - 4.0).abs() < 1e-4);
        }
    }

    #[test]
    fn spot_lights_draw_their_cones() {
        let transform = Transform::default().looking_to(Vec3::NEG_Y, Vec3::Z);
        let light = SpotLight {
            range: 10.0,
            inner_angle: 20f32.to_radians(),
            outer_angle: 30f32.to_radians(),
            ..Default::default()
        };
        let lines = spot_light_lines(&transform, &light);
        assert_eq!(lines.len(), 2 * CIRCLE_SEGMENTS + 4);
        for line in &lines {
            // Every point on the outer circle and edges is `range` from the apex and within the
            // cone around -Y.
            if line.shape == GizmoShape::LightRange && line.from != Vec3::ZERO {
                assert!((line.from.length() - 10.0).abs() < 1e-3, "{line:?}");
                let angle = line.from.angle_between(Vec3::NEG_Y).to_degrees();
                assert!((angle - 30.0).abs() < 0.01, "{angle}");
            }
            if line.shape == GizmoShape::InnerCone {
                let angle = line.from.angle_between(Vec3::NEG_Y).to_degrees();
                assert!((angle - 20.0).abs() < 0.01, "{angle}");
            }
        }
    }

    #[test]
    fn colliders_outline_their_shapes() {
        let transform = Transform::from_xyz(1.0, 0.0, 0.0);
        let cuboid = ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [1.0, 2.0, 3.0],
            },
            ..Default::default()
        };
        let lines = collider_lines(&transform, &cuboid);
        assert_eq!(lines.len(), 12);
        assert!(lines.iter().all(|l| l.shape == GizmoShape::Collider));
        for line in &lines {
            let offset = (line.from - transform.translation).abs();
            assert_eq!(offset, Vec3::new(1.0, 2.0, 3.0));
        }
        let ball = ShapeDesc::Ball { radius: 0.5 };
        let lines = shape_lines(Vec3::ZERO, Quat::IDENTITY, &ball, GizmoShape::Collider);
        assert_eq!(lines.len(), 3 * CIRCLE_SEGMENTS);
        assert!(lines.iter().all(|l| (l.from.length() - 0.5).abs() < 1e-5));
        let capsule = ShapeDesc::Capsule {
            half_height: 1.0,
            radius: 0.25,
        };
        let lines = shape_lines(Vec3::ZERO, Quat::IDENTITY, &capsule, GizmoShape::Collider);
        assert!(lines.iter().all(|l| l.from.y.abs() <= 1.25 + 1e-5));
        assert!(
            lines.iter().any(|l| l.from.y > 1.2),
            "a cap reaches the top"
        );
        let mesh = ShapeDesc::TriMesh {
            mesh: "models/rock.gltf".into(),
        };
        assert!(shape_lines(Vec3::ZERO, Quat::IDENTITY, &mesh, GizmoShape::Collider).is_empty());
    }

    #[test]
    fn joints_draw_anchors_axes_and_limits() {
        let transform = Transform::from_xyz(0.0, 1.0, 0.0);
        let hinge = JointDesc {
            kind: JointKind::Revolute {
                limits: Some([-45.0, 45.0]),
            },
            anchor: [0.5, 0.0, 0.0],
            axis: [0.0, 1.0, 0.0],
            ..Default::default()
        };
        let lines = joint_lines(&transform, &hinge);
        let anchor = Vec3::new(0.5, 1.0, 0.0);
        let anchors: Vec<_> = lines
            .iter()
            .filter(|l| l.shape == GizmoShape::JointAnchor)
            .collect();
        assert_eq!(anchors.len(), 4, "three cross lines and the axis");
        assert!(
            anchors
                .iter()
                .all(|l| l.from.distance(anchor) <= LIMIT_RADIUS + 1e-5)
        );
        let limits: Vec<_> = lines
            .iter()
            .filter(|l| l.shape == GizmoShape::JointLimit)
            .collect();
        assert!(!limits.is_empty());
        // The arc lies in the plane perpendicular to the (world Y) axis, through the anchor.
        assert!(limits.iter().all(|l| (l.to.y - 1.0).abs() < 1e-5));
        let slider = JointDesc {
            kind: JointKind::Prismatic {
                limits: Some([0.0, 2.0]),
            },
            ..Default::default()
        };
        let lines = joint_lines(&Transform::default(), &slider);
        assert!(lines.iter().any(|l| l.shape == GizmoShape::JointLimit
            && (l.from - Vec3::ZERO).length() < 1e-5
            && (l.to - Vec3::X * 2.0).length() < 1e-5));
        let ball = JointDesc {
            kind: JointKind::Spherical {
                swing1: Some(30.0),
                swing2: Some(60.0),
                twist: Some([-10.0, 10.0]),
            },
            ..Default::default()
        };
        let lines = joint_lines(&Transform::default(), &ball);
        let cone = lines
            .iter()
            .filter(|l| l.shape == GizmoShape::JointLimit)
            .count();
        assert!(
            cone > CIRCLE_SEGMENTS,
            "two arcs, a rim and the twist: {cone}"
        );
    }

    #[test]
    fn scale_handles_resize_shapes() {
        let mut cuboid = ShapeDesc::Cuboid {
            half_extents: [1.0, 2.0, 3.0],
        };
        scale_shape(&mut cuboid, Vec3::new(2.0, 0.5, 1.0));
        assert_eq!(
            cuboid,
            ShapeDesc::Cuboid {
                half_extents: [2.0, 1.0, 3.0]
            }
        );
        let mut capsule = ShapeDesc::Capsule {
            half_height: 1.0,
            radius: 0.5,
        };
        scale_shape(&mut capsule, Vec3::new(2.0, 3.0, 1.0));
        assert_eq!(
            capsule,
            ShapeDesc::Capsule {
                half_height: 3.0,
                radius: 1.0
            }
        );
        let mut ball = ShapeDesc::Ball { radius: 1.0 };
        scale_shape(&mut ball, Vec3::new(1.0, 1.0, 1.5));
        assert_eq!(ball, ShapeDesc::Ball { radius: 1.5 });
        let mut mesh = ShapeDesc::TriMesh {
            mesh: "m.gltf".into(),
        };
        scale_shape(&mut mesh, Vec3::splat(2.0));
        assert!(matches!(mesh, ShapeDesc::TriMesh { .. }));
    }

    #[test]
    fn probe_volumes_draw_their_box_and_probes() {
        let probes = LightProbesDesc {
            size: [8.0, 2.0, 4.0],
            spacing: 2.0,
            ..Default::default()
        };
        let center = Vec3::new(0.0, 1.0, 0.0);
        let lines = probe_volume_lines(center, &probes);
        assert_eq!(lines.len(), 12);
        for line in &lines {
            assert!(
                (line.from - line.to).length() > 1.9,
                "edges join neighboring corners"
            );
            let offset = (line.from - center).abs();
            assert_eq!(offset, Vec3::new(4.0, 1.0, 2.0));
        }
        let points = probe_points(center, &probes);
        assert_eq!(points.len(), 5 * 2 * 3);
        assert_eq!(points[0], Vec3::new(-4.0, 0.0, -2.0));
        assert_eq!(*points.last().unwrap(), Vec3::new(4.0, 2.0, 2.0));
    }
}
