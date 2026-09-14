//! Lines the scene view draws for lights and light probe volumes: how far a point light reaches,
//! a spot light's cones, and a probe volume's box and probes. All in world space.

use ackee_engine::asset::probes::ProbeVolumeData;
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::Entity;
use ackee_engine::render::{PointLight, SpotLight};
use ackee_engine::scene::Transform;
use ackee_engine::scene::format::LightProbesDesc;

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

impl Editor {
    /// The gizmo lines of an entity's lights and light probe volume.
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
        if let Some(probes) = self.description(entity).and_then(|d| d.light_probes) {
            lines.extend(probe_volume_lines(transform.translation, &probes));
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
