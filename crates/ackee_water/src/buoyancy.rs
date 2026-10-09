//! Buoyancy (Phase 52f): what the water does to a floating body.
//!
//! A body floats on pontoons: points in its own space, each displacing an equal share of its
//! volume in proportion to how far under the surface it is, over the pontoon's height. Each
//! submerged pontoon is pushed up by the weight of the water it displaces, dragged by the water
//! moving past it, and carried by the flow. The forces are computed from the CPU surface alone,
//! so a body in waves replays to the same physics state on every machine.

use ackee_core::math::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::waves::G;

fn water() -> f32 {
    1000.0
}
fn drag() -> f32 {
    1.0
}
fn angular() -> f32 {
    0.5
}

/// A `Buoyancy` component's settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Buoyancy {
    /// Points in the body's space; empty takes the corners of its collider's bounds.
    #[serde(default)]
    pub pontoons: Vec<[f32; 3]>,
    /// The volume the body displaces fully submerged, m³.
    pub volume: f32,
    /// How tall the pontoons are: a pontoon this far under is fully submerged.
    pub height: f32,
    /// The water's density, kg/m³.
    #[serde(default = "water")]
    pub density: f32,
    /// Linear drag per submerged pontoon, per (m/s) of relative velocity, scaled by mass.
    #[serde(default = "drag")]
    pub linear_drag: f32,
    #[serde(default = "angular")]
    pub angular_drag: f32,
}

/// The water at a point, as the body sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterAt {
    pub height: f32,
    /// The water's own velocity there (flow and wave orbit).
    pub velocity: Vec3,
}

/// What the water does to a body this step: a force and a torque about its centre of mass,
/// and how submerged it is (0 to 1).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Forces {
    pub force: Vec3,
    pub torque: Vec3,
    pub submerged: f32,
}

impl Buoyancy {
    /// The forces on a body at `position` turned by `rotation`, moving at `velocity` and
    /// spinning at `angular_velocity`, with mass `mass`. `water` gives the water over a world
    /// XZ point, or `None` where there is none.
    pub fn forces(
        &self,
        position: Vec3,
        rotation: Quat,
        velocity: Vec3,
        angular_velocity: Vec3,
        mass: f32,
        water: impl Fn(f32, f32) -> Option<WaterAt>,
    ) -> Forces {
        let count = self.pontoons.len().max(1) as f32;
        let share = self.volume / count;
        let mut out = Forces::default();
        for pontoon in &self.pontoons {
            let offset = rotation * Vec3::from_array(*pontoon);
            let point = position + offset;
            let Some(at) = water(point.x, point.z) else {
                continue;
            };
            let depth = at.height - point.y;
            let submerged = (depth / self.height.max(1e-3) + 0.5).clamp(0.0, 1.0);
            if submerged <= 0.0 {
                continue;
            }
            out.submerged += submerged / count;
            let lift = Vec3::new(0.0, self.density * G * share * submerged, 0.0);
            let point_velocity = velocity + angular_velocity.cross(offset);
            let drag =
                (at.velocity - point_velocity) * (self.linear_drag * mass / count * submerged);
            let force = lift + drag;
            out.force += force;
            out.torque += offset.cross(force);
        }
        out.torque -= angular_velocity * (self.angular_drag * mass * out.submerged);
        out
    }

    /// Pontoons at the eight corners of a box of half extents `half` (or the four bottom
    /// corners of a flat one), for a body whose collider is that box.
    pub fn box_pontoons(half: Vec3) -> Vec<[f32; 3]> {
        let mut out = Vec::new();
        for sx in [-1.0, 1.0] {
            for sz in [-1.0, 1.0] {
                out.push([half.x * sx, 0.0, half.z * sz]);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box of half the water's density, dropped on still water, settles half under.
    #[test]
    fn a_box_of_half_the_waters_density_floats_half_under() {
        let half = Vec3::new(1.0, 0.5, 1.0);
        let volume = 8.0 * half.x * half.y * half.z;
        let mass = 0.5 * 1000.0 * volume;
        let buoyancy = Buoyancy {
            pontoons: Buoyancy::box_pontoons(half),
            volume,
            height: 2.0 * half.y,
            density: 1000.0,
            linear_drag: 1.0,
            angular_drag: 0.5,
        };
        let still = |_: f32, _: f32| {
            Some(WaterAt {
                height: 0.0,
                velocity: Vec3::ZERO,
            })
        };
        let (mut position, mut velocity) = (Vec3::new(0.0, 2.0, 0.0), Vec3::ZERO);
        let dt = 1.0 / 60.0;
        for _ in 0..1200 {
            let f = buoyancy.forces(position, Quat::IDENTITY, velocity, Vec3::ZERO, mass, still);
            velocity += (f.force / mass + Vec3::new(0.0, -G, 0.0)) * dt;
            position += velocity * dt;
        }
        // The pontoons are at the box's centre height, so half under is the centre at the
        // surface.
        assert!(position.y.abs() < 0.02, "settled at {}", position.y);
        let f = buoyancy.forces(position, Quat::IDENTITY, velocity, Vec3::ZERO, mass, still);
        assert!((f.submerged - 0.5).abs() < 0.02, "{}", f.submerged);
    }

    #[test]
    fn nothing_happens_out_of_the_water() {
        let buoyancy = Buoyancy {
            pontoons: Buoyancy::box_pontoons(Vec3::ONE),
            volume: 8.0,
            height: 2.0,
            density: 1000.0,
            linear_drag: 1.0,
            angular_drag: 0.5,
        };
        let f = buoyancy.forces(
            Vec3::new(0.0, 10.0, 0.0),
            Quat::IDENTITY,
            Vec3::ZERO,
            Vec3::ZERO,
            100.0,
            |_, _| {
                Some(WaterAt {
                    height: 0.0,
                    velocity: Vec3::ZERO,
                })
            },
        );
        assert_eq!(f, Forces::default());
        let dry = buoyancy.forces(
            Vec3::ZERO,
            Quat::IDENTITY,
            Vec3::ZERO,
            Vec3::ZERO,
            100.0,
            |_, _| None,
        );
        assert_eq!(dry, Forces::default());
    }
}
