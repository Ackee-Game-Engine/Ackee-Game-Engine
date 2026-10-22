//! Lines the scene view draws for lights, light probe volumes, colliders, joints and ragdolls:
//! how far a point light reaches, a spot light's cones, a probe volume's box and probes, a
//! collider's shape, a joint's anchor, axis and limits (arcs and cones), and a ragdoll's bone
//! shapes and joint limits. All in world space.

use ackee_character::Groom;
use ackee_engine::anim::rig::{Rig, RigAsset};
use ackee_engine::asset::ModelData;
use ackee_engine::asset::animation::Skeleton;
use ackee_engine::asset::probes::ProbeVolumeData;
use ackee_engine::core::math::{EulerRot, Mat4, Quat, Vec3};
use ackee_engine::ecs::Entity;
use ackee_engine::ragdoll::{RagdollAsset, RagdollShape};
use ackee_engine::render::{PointLight, SpotLight};
use ackee_engine::scene::Transform;
use ackee_engine::scene::character::CharacterAsset;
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
    /// A bone of a skeleton: from a joint to one of its children.
    Bone,
    /// The cross at a joint's origin.
    Joint,
    /// The bone and cross of the joint that is selected in the skeleton tree.
    JointSelected,
    /// A socket's three axes.
    SocketAxis,
    /// The joints of an inverse kinematics chain, root to end.
    IkChain,
    /// Which way a limb's knee or elbow is pushed.
    IkPole,
    /// Where a chain is being pulled to.
    IkTarget,
    /// What a look-at chain is pointed at.
    LookAtTarget,
    /// The ray a foot casts to find the ground under it.
    FootRay,
    /// One guide strand of a groom.
    HairStrand,
    /// The day's arc: where the sun goes between one midnight and the next.
    SunPath,
    /// Where the sun is at the scene's time of day.
    SunNow,
    /// The moon's arc over the same day, drawn fainter than the sun's.
    MoonPath,
    /// Where the moon is at the scene's time of day.
    MoonNow,
    /// The circle the two arcs rise over: the ground plane through the gizmo's centre.
    Horizon,
    /// A `nav_link`: an arc from the entity to where the link lands.
    NavLink,
    /// A `nav_area` box.
    NavArea,
    /// A `reverb_zone`'s box or sphere.
    ReverbZone,
    /// Where a `reverb_zone` is at full strength: its face pulled in by the blend.
    ReverbZoneInner,
    /// A `streaming_volume`'s box, and the margin around it where its levels preload.
    StreamingVolume,
    StreamingMargin,
    /// A `room`'s box (ADR 0064).
    Room,
    /// An open `portal`'s opening, and the tick that says which way it faces.
    Portal,
    /// A shut `portal`: its opening crossed out.
    PortalShut,
    /// A water body's outline at its level: a lake's shore, a river's banks, a pool's edge.
    WaterOutline,
    /// A cross at each of a water body's points: what its outline is edited by.
    WaterHandle,
    /// A `weather_volume`'s box or sphere, and its falloff.
    WeatherVolume,
    WeatherVolumeFalloff,
    /// A `storm_cell`: its disc at the entity's height.
    StormCell,
    /// A `wind_motor`: its reach and the way it blows.
    WindMotor,
    /// The rig debugger (Phase 65c): the skeleton before a rig node, and after it.
    RigBefore,
    RigAfter,
    /// An effector's target, and the line from where its joint ended.
    RigEffector,
    /// What a constraint or an aim holds a joint to.
    RigConstraint,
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
/// How often the day's arc is sampled, in hours.
///
/// Half-hourly is 48 segments a body, which is the same count a circle is drawn with and is
/// smooth enough that the arc reads as a curve rather than as a polygon at any radius the
/// viewport puts it at.
const DAY_ARC_STEP_HOURS: f32 = 0.5;
/// How big the marker at a body's current position is, as a share of the arc's radius.
const BODY_MARKER_SHARE: f32 = 0.05;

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

/// The day's arc: where the sun and the moon go over twenty-four hours at this latitude and
/// date, with a marker on each at `time_of_day` and the horizon they rise over.
///
/// Both bodies are sampled every `DAY_ARC_STEP_HOURS` and placed on a sphere of `radius`
/// around `center`, which is a picture of a direction rather than of a distance: the sun is
/// not twenty metres away, but the only thing the scene can be told about it is which way it
/// lies, and an arc the size of the view is how that is said. Half of each arc is below the
/// horizon circle, which is the half of the day the body is down -- drawn rather than
/// clipped, because "the sun is still below the horizon at eight in December" is exactly what
/// someone scrubbing the time of day is looking for.
pub fn day_arc_lines(
    center: Vec3,
    radius: f32,
    latitude: f32,
    date: u32,
    time_of_day: f32,
) -> Vec<GizmoLine> {
    type Direction = fn(f32, f32, u32) -> Vec3;
    let bodies: [(Direction, GizmoShape, GizmoShape); 2] = [
        (
            ackee_scene::weather::sun_direction,
            GizmoShape::SunPath,
            GizmoShape::SunNow,
        ),
        (
            ackee_scene::weather::moon_direction,
            GizmoShape::MoonPath,
            GizmoShape::MoonNow,
        ),
    ];
    let steps = (24.0 / DAY_ARC_STEP_HOURS).round() as usize;
    let mut lines = circle(center, Vec3::X, Vec3::Z, radius, GizmoShape::Horizon);
    for (direction, path, marker) in bodies {
        let at = |hour: f32| center + direction(hour, latitude, date) * radius;
        for step in 0..steps {
            let hour = step as f32 * DAY_ARC_STEP_HOURS;
            lines.push(line(at(hour), at(hour + DAY_ARC_STEP_HOURS), path));
        }
        // The marker, and a plumb line down to the ground plane, so how high the body stands
        // can be read off rather than guessed out of a perspective projection.
        let now = at(time_of_day);
        lines.extend(joint_cross(now, radius * BODY_MARKER_SHARE, marker));
        lines.push(line(now, Vec3::new(now.x, center.y, now.z), path));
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

/// A `nav_link`'s arc from its entity to where it lands (`end`, in the entity's frame), with a
/// cross at each end.
pub fn nav_link_lines(
    transform: &Transform,
    link: &ackee_engine::scene::navigation::NavLinkDesc,
) -> Vec<GizmoLine> {
    let matrix = transform.matrix();
    let start = transform.translation;
    let end = matrix.transform_point3(Vec3::from(link.end));
    let lift = (end - start).length() * 0.25 + 0.3;
    let mid = (start + end) * 0.5 + Vec3::Y * lift;
    let mut lines = Vec::new();
    let mut previous = start;
    for k in 1..=12 {
        let t = k as f32 / 12.0;
        let point = start.lerp(mid, t).lerp(mid.lerp(end, t), t);
        lines.push(GizmoLine {
            from: previous,
            to: point,
            shape: GizmoShape::NavLink,
        });
        previous = point;
    }
    for at in [start, end] {
        let r = link.radius.max(0.05);
        for axis in [Vec3::X, Vec3::Z] {
            lines.push(GizmoLine {
                from: at - axis * r,
                to: at + axis * r,
                shape: GizmoShape::NavLink,
            });
        }
    }
    lines
}

/// A `nav_area`'s box.
pub fn nav_area_lines(
    transform: &Transform,
    area: &ackee_engine::scene::navigation::NavAreaDesc,
) -> Vec<GizmoLine> {
    box_lines(
        &transform.matrix(),
        Vec3::from(area.size).abs() * 0.5,
        GizmoShape::NavArea,
    )
}

/// A `weather_volume`'s shape and, outside it, where its falloff ends (Phase 53h).
pub fn weather_volume_lines(
    transform: &Transform,
    volume: &ackee_engine::scene::weather_map::WeatherVolumeDesc,
) -> Vec<GizmoLine> {
    use ackee_engine::scene::weather_map::WeatherVolumeShapeDesc;
    let center = transform.translation;
    let falloff = volume.falloff.max(0.0);
    match volume.shape {
        WeatherVolumeShapeDesc::Box { half_extents } => {
            let half = Vec3::from(half_extents).abs();
            let rotation = Mat4::from_rotation_translation(transform.rotation, center);
            let mut lines = box_lines(&rotation, half, GizmoShape::WeatherVolume);
            if falloff > 0.0 {
                lines.extend(box_lines(
                    &rotation,
                    half + Vec3::splat(falloff),
                    GizmoShape::WeatherVolumeFalloff,
                ));
            }
            lines
        }
        WeatherVolumeShapeDesc::Sphere { radius } => {
            let mut lines = Vec::new();
            for (u, v) in [(Vec3::X, Vec3::Z), (Vec3::X, Vec3::Y), (Vec3::Y, Vec3::Z)] {
                lines.extend(circle(center, u, v, radius, GizmoShape::WeatherVolume));
            }
            if falloff > 0.0 {
                lines.extend(circle(
                    center,
                    Vec3::X,
                    Vec3::Z,
                    radius + falloff,
                    GizmoShape::WeatherVolumeFalloff,
                ));
            }
            lines
        }
    }
}

/// A `storm_cell`'s disc, flat at the entity's height, with a cross at its centre.
pub fn storm_cell_lines(
    transform: &Transform,
    cell: &ackee_engine::scene::weather_map::StormCellDesc,
) -> Vec<GizmoLine> {
    let center = transform.translation;
    let mut lines = circle(center, Vec3::X, Vec3::Z, cell.radius, GizmoShape::StormCell);
    lines.extend(circle(
        center,
        Vec3::X,
        Vec3::Z,
        cell.radius * 0.5,
        GizmoShape::StormCell,
    ));
    for axis in [Vec3::X, Vec3::Z] {
        lines.push(GizmoLine {
            from: center - axis * cell.radius * 0.1,
            to: center + axis * cell.radius * 0.1,
            shape: GizmoShape::StormCell,
        });
    }
    lines
}

/// A `wind_motor`'s reach, and an arrow the way a directional motor blows.
pub fn wind_motor_lines(
    transform: &Transform,
    motor: &ackee_engine::scene::weather_map::WindMotorDesc,
) -> Vec<GizmoLine> {
    use ackee_engine::scene::weather_map::WindMotorKindDesc;
    let center = transform.translation;
    let mut lines = circle(
        center,
        Vec3::X,
        Vec3::Z,
        motor.radius,
        GizmoShape::WindMotor,
    );
    if let WindMotorKindDesc::Directional = motor.kind {
        let forward = transform.rotation * Vec3::NEG_Z;
        let tip = center + forward * motor.radius;
        let side = transform.rotation * Vec3::X * motor.radius * 0.15;
        let back = tip - forward * motor.radius * 0.2;
        for (from, to) in [(center, tip), (tip, back + side), (tip, back - side)] {
            lines.push(GizmoLine {
                from,
                to,
                shape: GizmoShape::WindMotor,
            });
        }
    } else {
        lines.extend(circle(
            center,
            Vec3::X,
            Vec3::Y,
            motor.radius,
            GizmoShape::WindMotor,
        ));
    }
    lines
}

/// A `reverb_zone`'s box or sphere, and inside it where the zone is heard at full strength.
pub fn reverb_zone_lines(
    transform: &Transform,
    zone: &ackee_engine::scene::format::ReverbZoneDesc,
) -> Vec<GizmoLine> {
    use ackee_engine::scene::format::ReverbZoneShapeDesc;
    let matrix = transform.matrix();
    // The blend is metres in the world, whatever the entity's scale (as the engine measures
    // it), so the inner shape is pulled in by the blend over the scale.
    let blend = zone.blend.max(0.0);
    let scale = transform.scale.abs().max(Vec3::splat(1e-6));
    let mut lines = Vec::new();
    match zone.shape {
        ReverbZoneShapeDesc::Box => {
            let half = Vec3::from(zone.half_extents).abs();
            lines.extend(box_lines(&matrix, half, GizmoShape::ReverbZone));
            let inner = half - Vec3::splat(blend) / scale;
            if blend > 0.0 && inner.min_element() > 0.0 {
                lines.extend(box_lines(&matrix, inner, GizmoShape::ReverbZoneInner));
            }
        }
        ReverbZoneShapeDesc::Sphere => {
            let radius = zone.radius.abs();
            let inner = radius - blend * 3.0 / (scale.x + scale.y + scale.z);
            lines.extend(sphere_lines(&matrix, radius, GizmoShape::ReverbZone));
            if blend > 0.0 && inner > 0.0 {
                lines.extend(sphere_lines(&matrix, inner, GizmoShape::ReverbZoneInner));
            }
        }
    }
    lines
}

/// A `streaming_volume`'s box, and around it the margin in which its levels preload (metres in
/// the world, as the engine measures it).
pub fn streaming_volume_lines(
    transform: &Transform,
    volume: &ackee_engine::scene::format::StreamingVolumeDesc,
) -> Vec<GizmoLine> {
    let matrix = transform.matrix();
    let half = Vec3::from(volume.half_extents).abs();
    let scale = transform.scale.abs().max(Vec3::splat(1e-6));
    let mut lines = box_lines(&matrix, half, GizmoShape::StreamingVolume);
    if volume.margin > 0.0 {
        let outer = half + Vec3::splat(volume.margin) / scale;
        lines.extend(box_lines(&matrix, outer, GizmoShape::StreamingMargin));
    }
    lines
}

/// A `room`'s box: its half extents about its offset, in the entity's frame.
pub fn room_lines(
    transform: &Transform,
    room: &ackee_engine::scene::format::RoomDesc,
) -> Vec<GizmoLine> {
    let matrix = transform.matrix() * Mat4::from_translation(Vec3::from(room.offset));
    box_lines(
        &matrix,
        Vec3::from(room.half_extents).abs(),
        GizmoShape::Room,
    )
}

/// A `portal`'s opening in the entity's X and Y, a tick along its +Z (the side it calls its
/// front), and across it, when it is shut, a cross.
pub fn portal_lines(
    transform: &Transform,
    portal: &ackee_engine::scene::format::PortalDesc,
) -> Vec<GizmoLine> {
    let matrix = transform.matrix();
    let (w, h) = (portal.size[0].abs() * 0.5, portal.size[1].abs() * 0.5);
    let shape = match portal.open {
        true => GizmoShape::Portal,
        false => GizmoShape::PortalShut,
    };
    let corners = [(-w, -h), (w, -h), (w, h), (-w, h)]
        .map(|(x, y)| matrix.transform_point3(Vec3::new(x, y, 0.0)));
    let mut lines: Vec<GizmoLine> = (0..4)
        .map(|i| line(corners[i], corners[(i + 1) % 4], shape))
        .collect();
    if !portal.open {
        lines.push(line(corners[0], corners[2], shape));
        lines.push(line(corners[1], corners[3], shape));
    }
    let centre = matrix.transform_point3(Vec3::ZERO);
    let front = transform.rotation * Vec3::Z;
    lines.push(line(centre, centre + front * 0.4, shape));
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

// ----- Characters ------------------------------------------------------------------------

/// How long a socket's axes are drawn, metres.
pub const SOCKET_AXIS_LENGTH: f32 = 0.08;

/// Which of a character's gizmos the view draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharacterGizmos {
    pub skeleton: bool,
    pub sockets: bool,
    pub rig: bool,
    pub hair: bool,
}

impl Default for CharacterGizmos {
    /// The skeleton and the sockets: what is worth seeing while placing a character, without
    /// the rig's chains over the top of it.
    fn default() -> Self {
        Self {
            skeleton: true,
            sockets: true,
            rig: false,
            hair: false,
        }
    }
}

impl CharacterGizmos {
    pub const ALL: Self = Self {
        skeleton: true,
        sockets: true,
        rig: true,
        hair: true,
    };

    pub const NONE: Self = Self {
        skeleton: false,
        sockets: false,
        rig: false,
        hair: false,
    };

    pub fn any(self) -> bool {
        self.skeleton || self.sockets || self.rig || self.hair
    }
}

/// How long a joint's cross is when the joint has no child to measure against, metres.
const LONE_JOINT: f32 = 0.02;
/// The share of a bone's length the cross at its head takes.
const JOINT_SHARE: f32 = 0.12;

/// A cross at a point, sized to the bone below it.
fn joint_cross(at: Vec3, size: f32, shape: GizmoShape) -> Vec<GizmoLine> {
    [Vec3::X, Vec3::Y, Vec3::Z]
        .into_iter()
        .map(|axis| GizmoLine {
            from: at - axis * size,
            to: at + axis * size,
            shape,
        })
        .collect()
}

/// A skeleton's bones: a line from every joint to each of its children, and a cross at each
/// joint. `selected` marks one joint, whose own cross and bones come back as
/// [`GizmoShape::JointSelected`] so the view can pick them out.
///
/// `globals` is the skeleton's model-space joint transforms — the animator's while a clip is
/// playing, the rest pose's otherwise — and `entity_world` puts them where the entity is.
pub fn skeleton_lines(
    entity_world: Mat4,
    skeleton: &Skeleton,
    globals: &[Mat4],
    selected: Option<usize>,
) -> Vec<GizmoLine> {
    let origin = |joint: usize| -> Option<Vec3> {
        let global = globals.get(joint)?;
        Some((entity_world * *global).transform_point3(Vec3::ZERO))
    };
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); skeleton.joints.len()];
    for (index, joint) in skeleton.joints.iter().enumerate() {
        if let Some(parent) = joint.parent
            && parent < children.len()
        {
            children[parent].push(index);
        }
    }
    let mut lines = Vec::new();
    for (joint, below) in children.iter().enumerate() {
        let Some(head) = origin(joint) else { continue };
        let picked = selected == Some(joint);
        let shape = if picked {
            GizmoShape::JointSelected
        } else {
            GizmoShape::Bone
        };
        let mut longest = 0.0f32;
        for &child in below {
            let Some(tail) = origin(child) else { continue };
            longest = longest.max(head.distance(tail));
            lines.push(GizmoLine {
                from: head,
                to: tail,
                shape,
            });
        }
        let size = if longest > 0.0 {
            longest * JOINT_SHARE
        } else {
            LONE_JOINT
        };
        lines.extend(joint_cross(
            head,
            size,
            if picked {
                GizmoShape::JointSelected
            } else {
                GizmoShape::Joint
            },
        ));
    }
    lines
}

/// The three axes of a socket: where the joint is, turned by the socket's own rotation and
/// moved by its offset. `length` is how long each axis is drawn, in metres.
pub fn socket_axis_lines(
    entity_world: Mat4,
    joint_global: Mat4,
    translation: Vec3,
    rotation: Quat,
    length: f32,
) -> Vec<GizmoLine> {
    let world =
        entity_world * joint_global * Mat4::from_rotation_translation(rotation, translation);
    let at = world.transform_point3(Vec3::ZERO);
    [Vec3::X, Vec3::Y, Vec3::Z]
        .into_iter()
        .map(|axis| GizmoLine {
            from: at,
            to: at + world.transform_vector3(axis).normalize_or_zero() * length,
            shape: GizmoShape::SocketAxis,
        })
        .collect()
}

/// A rig's chains and what they are being pulled to.
///
/// The chains come from the `*.rig.ron` (or the one detected from the skeleton), which is
/// what names the joints and the pole; the targets come from the [`Rig`] on the entity, which
/// is where gameplay and the editor put them. Drawing them apart means a character with a rig
/// and no targets still shows its chains, which is the thing worth seeing while authoring.
pub fn rig_lines(
    entity_world: Mat4,
    skeleton: &Skeleton,
    globals: &[Mat4],
    asset: &RigAsset,
    rig: Option<&Rig>,
) -> Vec<GizmoLine> {
    let place = |point: Vec3| entity_world.transform_point3(point);
    let origin = |name: &str| -> Option<Vec3> {
        let joint = skeleton.joint_index(name)?;
        Some((entity_world * *globals.get(joint)?).transform_point3(Vec3::ZERO))
    };
    let mut lines = Vec::new();
    for limb in &asset.limbs {
        let (Some(root), Some(mid), Some(end)) =
            (origin(&limb.root), origin(&limb.mid), origin(&limb.end))
        else {
            continue;
        };
        lines.push(GizmoLine {
            from: root,
            to: mid,
            shape: GizmoShape::IkChain,
        });
        lines.push(GizmoLine {
            from: mid,
            to: end,
            shape: GizmoShape::IkChain,
        });
        // The pole is a direction in model space; it is drawn from the middle joint, which
        // is the joint it decides the bend of.
        let pole = entity_world
            .transform_vector3(Vec3::from(limb.pole))
            .normalize_or_zero();
        let reach = root.distance(mid).max(1e-3);
        lines.push(GizmoLine {
            from: mid,
            to: mid + pole * reach * 0.5,
            shape: GizmoShape::IkPole,
        });
        if let Some(target) = rig
            .and_then(|rig| rig.targets.get(&limb.name))
            .filter(|target| target.weight > 0.0)
        {
            let at = place(target.position);
            lines.push(GizmoLine {
                from: end,
                to: at,
                shape: GizmoShape::IkTarget,
            });
            lines.extend(joint_cross(at, reach * 0.12, GizmoShape::IkTarget));
        }
    }
    for look in &asset.look_at {
        let Some(head) = look.joints.first().and_then(|link| origin(&link.joint)) else {
            continue;
        };
        for link in &look.joints {
            if let Some(at) = origin(&link.joint) {
                lines.extend(joint_cross(at, LONE_JOINT, GizmoShape::IkChain));
            }
        }
        if let Some(&(point, weight)) = rig.and_then(|rig| rig.look_targets.get(&look.name))
            && weight > 0.0
        {
            let at = place(point);
            lines.push(GizmoLine {
                from: head,
                to: at,
                shape: GizmoShape::LookAtTarget,
            });
            lines.extend(joint_cross(at, LONE_JOINT * 2.0, GizmoShape::LookAtTarget));
        }
    }
    // Each foot's ground ray: down from the ankle by as far as it is allowed to step.
    for foot in &asset.feet {
        let Some(limb) = asset.limbs.iter().find(|limb| limb.name == foot.limb) else {
            continue;
        };
        let Some(ankle) = origin(&limb.end) else {
            continue;
        };
        let down = entity_world
            .transform_vector3(Vec3::NEG_Y)
            .normalize_or_zero();
        lines.push(GizmoLine {
            from: ankle,
            to: ankle + down * foot.max_step.max(1e-3),
            shape: GizmoShape::FootRay,
        });
    }
    lines
}

/// A groom's guide strands: every strand as a polyline, in the space of the joint it rides
/// on. `joint_global` is that joint's model-space transform.
pub fn groom_lines(entity_world: Mat4, joint_global: Mat4, groom: &Groom) -> Vec<GizmoLine> {
    let world = entity_world * joint_global;
    let mut lines = Vec::new();
    for strand in 0..groom.strand_count() {
        let points = groom.strand(strand);
        for pair in points.windows(2) {
            lines.push(GizmoLine {
                from: world.transform_point3(Vec3::from(pair[0])),
                to: world.transform_point3(Vec3::from(pair[1])),
                shape: GizmoShape::HairStrand,
            });
        }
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
            if let Some(link) = &desc.nav_link {
                lines.extend(nav_link_lines(&transform, link));
            }
            if let Some(area) = &desc.nav_area {
                lines.extend(nav_area_lines(&transform, area));
            }
            if let Some(zone) = &desc.reverb_zone {
                lines.extend(reverb_zone_lines(&transform, zone));
            }
            if let Some(volume) = &desc.streaming_volume {
                lines.extend(streaming_volume_lines(&transform, volume));
            }
            if let Some(room) = &desc.room {
                lines.extend(room_lines(&transform, room));
            }
            if let Some(portal) = &desc.portal {
                lines.extend(portal_lines(&transform, portal));
            }
            if let Some(volume) = &desc.weather_volume {
                lines.extend(weather_volume_lines(&transform, volume));
            }
            if let Some(cell) = &desc.storm_cell {
                lines.extend(storm_cell_lines(&transform, cell));
            }
            if let Some(motor) = &desc.wind_motor {
                lines.extend(wind_motor_lines(&transform, motor));
            }
        }
        if let Some((_, body)) = self.water_body(entity) {
            lines.extend(crate::water::water_lines(transform.translation, &body));
        }
        lines
    }

    /// Whether an entity is a light the weather turns: the sun or the moon.
    pub fn is_celestial_light(&self, entity: Entity) -> bool {
        self.world()
            .get::<ackee_engine::render::DirectionalLight>(entity)
            .is_some_and(|light| light.sun || light.moon)
    }

    /// The day's arc for the scene's weather, centred on `at` or on the scene's origin.
    ///
    /// Empty when the scene has no weather, which is most scenes: the arc is a picture of a
    /// clock, and a scene without one has no time of day to draw. The radius follows the
    /// camera's distance rather than being a number in metres, because the arc is a direction
    /// and wants to fill the view at any zoom.
    pub fn day_arc_lines(&self, at: Option<Entity>) -> Vec<GizmoLine> {
        let clock = match self.weather() {
            Some(weather) => Some((weather.latitude, weather.date, weather.time_of_day)),
            None => self
                .environment()
                .weather
                .map(|desc| (desc.latitude, desc.date, desc.time_of_day)),
        };
        let Some((latitude, date, time_of_day)) = clock else {
            return Vec::new();
        };
        let center = at
            .and_then(|entity| self.world_transform(entity))
            .map_or(Vec3::ZERO, |transform| transform.translation);
        let radius = (self.camera.distance * 0.45).clamp(4.0, 400.0);
        day_arc_lines(center, radius, latitude, date, time_of_day)
    }

    /// The entity's world matrix, its model and the model-space joint transforms the gizmos
    /// are drawn at: the animator's pose while one is playing, the rest pose otherwise.
    fn posed_skeleton(
        &mut self,
        entity: Entity,
    ) -> Option<(Mat4, std::sync::Arc<ModelData>, Vec<Mat4>)> {
        let transform = self.world_transform(entity)?;
        let model = self.character_model_of(entity)?;
        let skeleton = model.skeleton.as_ref()?;
        let globals = match self
            .world()
            .get::<ackee_engine::animation::Animator>(entity)
        {
            Some(animator) => animator.skeleton().global_poses(&animator.final_pose()),
            None => skeleton.global_poses(&skeleton.rest_pose()),
        };
        let world = Mat4::from_scale_rotation_translation(
            transform.scale,
            transform.rotation,
            transform.translation,
        );
        Some((world, model, globals))
    }

    /// An entity's model: its character's where it is one, else its glTF mesh's.
    pub fn character_model_of(&mut self, entity: Entity) -> Option<std::sync::Arc<ModelData>> {
        if let Some(asset) = self.character_asset(entity) {
            let path = self.asset_root().join(&asset.model);
            return self.load_model(&path);
        }
        self.model_of(entity)
    }

    /// The character file an entity wears, parsed.
    pub fn character_asset(&self, entity: Entity) -> Option<CharacterAsset> {
        let desc = self.description(entity)?;
        let character = desc.character?;
        CharacterAsset::load(&self.asset_root().join(&character.asset)).ok()
    }

    /// The rig a character's chains come from: its `*.rig.ron` where it names one, else the
    /// one its joint names suggest, which is what the engine would use.
    pub fn character_rig_asset(&mut self, entity: Entity) -> Option<RigAsset> {
        let asset = self.character_asset(entity);
        if let Some(file) = asset.as_ref().and_then(|asset| asset.rig.clone()) {
            let full = self.asset_root().join(&file);
            if let Ok(text) = std::fs::read_to_string(&full)
                && let Ok(rig) = RigAsset::parse(&text, &full)
            {
                return Some(rig);
            }
        }
        let model = self.character_model_of(entity)?;
        let skeleton = model.skeleton.as_ref()?;
        Some(RigAsset::detect(skeleton))
    }

    /// An entity's skeleton as gizmo lines, with one joint picked out.
    pub fn skeleton_lines(&mut self, entity: Entity, selected: Option<usize>) -> Vec<GizmoLine> {
        let Some((world, model, globals)) = self.posed_skeleton(entity) else {
            return Vec::new();
        };
        let Some(skeleton) = &model.skeleton else {
            return Vec::new();
        };
        skeleton_lines(world, skeleton, &globals, selected)
    }

    /// The axes of everything attached to an entity's skeleton: the sockets its character
    /// names, and the child entities that ride on a joint.
    pub fn socket_lines(&mut self, entity: Entity) -> Vec<GizmoLine> {
        let Some((world, model, globals)) = self.posed_skeleton(entity) else {
            return Vec::new();
        };
        let Some(skeleton) = &model.skeleton else {
            return Vec::new();
        };
        let mut attached: Vec<(String, Vec3, Quat)> = Vec::new();
        if let Some(asset) = self.character_asset(entity) {
            for socket in &asset.sockets {
                attached.push((
                    socket.joint.clone(),
                    Vec3::from(socket.translation),
                    Quat::from_array(socket.rotation).normalize(),
                ));
            }
        }
        for child in self.children_of(entity) {
            if let Some(socket) = self.description(child).and_then(|desc| desc.socket) {
                attached.push((
                    socket.joint.clone(),
                    Vec3::from(socket.translation),
                    Quat::from_array(socket.rotation).normalize(),
                ));
            }
        }
        // A socket may name one of the character's own sockets rather than a joint, in which
        // case the joint is the one that socket sits on.
        let character = self.character_asset(entity);
        let mut lines = Vec::new();
        for (name, translation, rotation) in attached {
            let joint = skeleton.joint_index(&name).or_else(|| {
                let socket = character
                    .as_ref()?
                    .sockets
                    .iter()
                    .find(|socket| socket.name == name)?;
                skeleton.joint_index(&socket.joint)
            });
            let Some(joint) = joint else { continue };
            let Some(global) = globals.get(joint) else {
                continue;
            };
            lines.extend(socket_axis_lines(
                world,
                *global,
                translation,
                rotation,
                SOCKET_AXIS_LENGTH,
            ));
        }
        lines
    }

    /// A character's inverse kinematics: its limb chains, their poles, whatever they are
    /// being pulled to and the rays its feet cast.
    pub fn rig_lines(&mut self, entity: Entity) -> Vec<GizmoLine> {
        let Some(asset) = self.character_rig_asset(entity) else {
            return Vec::new();
        };
        let Some((world, model, globals)) = self.posed_skeleton(entity) else {
            return Vec::new();
        };
        let Some(skeleton) = &model.skeleton else {
            return Vec::new();
        };
        let rig = self
            .world()
            .get::<ackee_engine::rigs::CharacterRig>(entity)
            .map(|character| &character.rig);
        rig_lines(world, skeleton, &globals, &asset, rig)
    }

    /// The guide strands of the grooms a character wears, on the joints they ride.
    pub fn groom_lines(&mut self, entity: Entity) -> Vec<GizmoLine> {
        let Some(asset) = self.character_asset(entity) else {
            return Vec::new();
        };
        let Some((world, model, globals)) = self.posed_skeleton(entity) else {
            return Vec::new();
        };
        let Some(skeleton) = &model.skeleton else {
            return Vec::new();
        };
        let root = self.asset_root().to_path_buf();
        let mut lines = Vec::new();
        for hair in &asset.hair {
            let Ok(bytes) = std::fs::read(root.join(&hair.groom)) else {
                continue;
            };
            let Ok(groom) = ackee_character::ackhair::decode(&bytes, hair.groom.clone()) else {
                continue;
            };
            // A groom's points are in the character's own space, so the joint only says
            // where it rides once the renderer moves it; here the joint is the identity for
            // a groom the bake wrote, and its transform for one authored on a joint.
            let joint = skeleton
                .joint_index(&hair.joint)
                .and_then(|joint| globals.get(joint).copied())
                .unwrap_or(Mat4::IDENTITY);
            let _ = joint;
            lines.extend(groom_lines(world, Mat4::IDENTITY, &groom));
        }
        lines
    }

    /// Everything Phase 20 draws over a character: its skeleton, its sockets, its rig and
    /// its hair.
    pub fn character_lines(
        &mut self,
        entity: Entity,
        selected_joint: Option<usize>,
        what: CharacterGizmos,
    ) -> Vec<GizmoLine> {
        let mut lines = Vec::new();
        if what.skeleton {
            lines.extend(self.skeleton_lines(entity, selected_joint));
        }
        if what.sockets {
            lines.extend(self.socket_lines(entity));
        }
        if what.rig {
            lines.extend(self.rig_lines(entity));
        }
        if what.hair {
            lines.extend(self.groom_lines(entity));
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
