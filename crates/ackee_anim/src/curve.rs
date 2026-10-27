//! Keyed float curves with tangents (Phase 80a, 80d): [`ackee_curve`], which `ackee_scene`'s
//! sequences use too, and the named curve a clip carries.

pub use ackee_curve::{Curve, CurveKey, SAME_TIME, TangentMode};
use serde::{Deserialize, Serialize};

/// A named curve on a clip.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FloatCurve {
    pub name: String,
    pub keys: Curve,
}
