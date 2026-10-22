//! What a scene says about water (Phase 52): a `water_body` names a `*.water.ron` (its shape,
//! level, waves and colours, `ackee_water::WaterBody`), placed at the entity; `buoyancy` makes a
//! dynamic body float on it; `swimmer` lets a character controller swim.

use ackee_reflect::Reflect;
use serde::{Deserialize, Serialize};

/// A `water_body` entity section.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct WaterBodyDesc {
    /// The `*.water.ron`, under the asset directory.
    pub asset: String,
}

/// A `buoyancy` entity section: the body floats on its collider's box, its four bottom-centre
/// corners as pontoons.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct BuoyancyDesc {
    /// The water's density, kg/m³.
    #[reflect(range(100.0, 2000.0), step = 10.0)]
    pub density: f32,
    /// Drag per (m/s) of the water past it, as a share of its mass a second.
    #[reflect(range(0.0, 10.0), step = 0.05)]
    pub linear_drag: f32,
    #[reflect(range(0.0, 10.0), step = 0.05)]
    pub angular_drag: f32,
}

impl Default for BuoyancyDesc {
    fn default() -> Self {
        Self {
            density: 1000.0,
            linear_drag: 1.0,
            angular_drag: 0.5,
        }
    }
}

/// A `swimmer` entity section, beside a `character_controller`: where the water's surface is
/// more than `depth` above the character's origin it swims, its origin held `float_depth` under
/// the surface.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct SwimmerDesc {
    /// The surface this far above the character's origin makes it swim, metres.
    #[reflect(range(0.1, 5.0), step = 0.05)]
    pub depth: f32,
    /// How far under the surface its origin floats while it swims.
    #[reflect(range(0.0, 3.0), step = 0.05)]
    pub float_depth: f32,
    /// Swimming speed as a share of what it is asked to move.
    #[reflect(range(0.0, 2.0), step = 0.05)]
    pub speed: f32,
}

impl Default for SwimmerDesc {
    fn default() -> Self {
        Self {
            depth: 0.6,
            float_depth: 0.5,
            speed: 0.5,
        }
    }
}
