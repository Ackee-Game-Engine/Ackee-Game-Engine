//! What a scene says about 2D physics (Phase 58b): bodies, colliders, joints and the
//! character controller, in the plane. `ackee_physics2d` simulates them with rapier2d.
//!
//! The plane is the world's XY: x right, y up, rotation about z. A 2D scene's entities keep
//! their 3D transforms, of which 2D physics reads and writes x, y and the angle about z.

use serde::{Deserialize, Serialize};

fn one() -> f32 {
    1.0
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

fn default_layer() -> String {
    "default".into()
}

fn is_default_layer(v: &str) -> bool {
    v == "default"
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Body2dKind {
    #[default]
    Dynamic,
    Fixed,
    Kinematic,
}

/// A 2D rigid body.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Body2dDesc {
    pub kind: Body2dKind,
    /// Overrides the mass computed from collider density.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mass: Option<f32>,
    pub linear_damping: f32,
    pub angular_damping: f32,
    /// Never turns.
    pub lock_rotation: bool,
    pub linear_velocity: [f32; 2],
    /// Radians a second, counter-clockwise.
    pub angular_velocity: f32,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub gravity_scale: f32,
    /// Continuous collision detection.
    pub ccd: bool,
}

impl Default for Body2dDesc {
    fn default() -> Self {
        Self {
            kind: Body2dKind::Dynamic,
            mass: None,
            linear_damping: 0.0,
            angular_damping: 0.0,
            lock_rotation: false,
            linear_velocity: [0.0; 2],
            angular_velocity: 0.0,
            gravity_scale: 1.0,
            ccd: false,
        }
    }
}

/// A 2D collision shape, in the entity's space (its scale is not applied).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Shape2dDesc {
    Box {
        half_extents: [f32; 2],
    },
    Circle {
        radius: f32,
    },
    /// Along y.
    Capsule {
        half_height: f32,
        radius: f32,
    },
    /// A convex polygon: the hull of these points.
    Polygon {
        points: Vec<[f32; 2]>,
    },
    /// A line through these points, closed back to the first when `closed`: what a
    /// tilemap's outline becomes.
    Chain {
        points: Vec<[f32; 2]>,
        closed: bool,
    },
}

impl Default for Shape2dDesc {
    fn default() -> Self {
        Self::Box {
            half_extents: [0.5, 0.5],
        }
    }
}

/// A 2D collider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Collider2dDesc {
    pub shape: Shape2dDesc,
    pub friction: f32,
    pub restitution: f32,
    /// Mass per square metre.
    pub density: f32,
    /// Detects overlaps but doesn't collide.
    pub sensor: bool,
    /// The collision layer, by name, as 3D colliders' are (`[physics.layers]`).
    #[serde(default = "default_layer", skip_serializing_if = "is_default_layer")]
    pub layer: String,
}

impl Default for Collider2dDesc {
    fn default() -> Self {
        Self {
            shape: Shape2dDesc::default(),
            friction: 0.5,
            restitution: 0.0,
            density: 1.0,
            sensor: false,
            layer: default_layer(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Joint2dKind {
    /// Holds the two bodies together.
    Fixed,
    /// Lets them turn about the anchor.
    #[default]
    Revolute,
    /// Lets them slide along `axis`.
    Prismatic,
}

/// A joint from this entity's body to `other`'s (by scene id) or to the world.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Joint2dDesc {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other: Option<u64>,
    pub kind: Joint2dKind,
    /// In this entity's space.
    pub anchor: [f32; 2],
    /// In the other entity's space (the world's for a world joint); by default where the
    /// anchor is when the joint is made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_anchor: Option<[f32; 2]>,
    /// The slide axis of a prismatic joint, in this entity's space.
    pub axis: [f32; 2],
    /// Limits: radians for a revolute joint, metres for a prismatic one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<[f32; 2]>,
}

impl Default for Joint2dDesc {
    fn default() -> Self {
        Self {
            other: None,
            kind: Joint2dKind::Revolute,
            anchor: [0.0; 2],
            other_anchor: None,
            axis: [1.0, 0.0],
            limits: None,
        }
    }
}

/// A character moved by gameplay against the 2D world.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Character2dDesc {
    pub max_slope_degrees: f32,
    /// Stays on the ground over drops this high.
    pub snap_to_ground: f32,
    /// Climbs steps this high.
    pub step_height: f32,
}

impl Default for Character2dDesc {
    fn default() -> Self {
        Self {
            max_slope_degrees: 45.0,
            snap_to_ground: 0.1,
            step_height: 0.0,
        }
    }
}

/// `environment.physics_2d`: the scene simulates in 2D. Its gravity, in metres a second
/// squared.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Physics2dSettings {
    pub gravity: [f32; 2],
}

impl Default for Physics2dSettings {
    fn default() -> Self {
        Self {
            gravity: [0.0, -9.81],
        }
    }
}

/// An entity's 2D physics, as a scene says it: any of a body, a collider, a joint and a
/// character controller.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Physics2dDesc {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<Body2dDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collider: Option<Collider2dDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub joint: Option<Joint2dDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub character: Option<Character2dDesc>,
}
