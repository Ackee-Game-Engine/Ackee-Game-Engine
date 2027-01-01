//! What a scene says of gates and snap points (ABI 1.64, ADR 0165).

use ackee_reflect::Reflect;
use serde::{Deserialize, Serialize};

fn is_zero(v: &u32) -> bool {
    *v == 0
}

/// A box that notes which moving bodies pass it, and in what order with the others of its group.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct GateDesc {
    /// Half its size about the entity's origin. Its forward is the entity's, -Z.
    pub half_extents: [f32; 3],
    /// The gates that belong together.
    #[serde(skip_serializing_if = "is_zero")]
    pub group: u32,
    /// Its place among them; gates of the same place are ways round each other.
    #[serde(skip_serializing_if = "is_zero")]
    pub order: u32,
    /// Passes count only along its forward.
    pub one_way: bool,
    /// The collision layers of the bodies it notes, a bit each; all at 0.
    #[serde(skip_serializing_if = "is_zero")]
    pub layers: u32,
}

impl Default for GateDesc {
    fn default() -> Self {
        Self {
            half_extents: [5.0, 3.0, 0.5],
            group: 0,
            order: 0,
            one_way: false,
            layers: 0,
        }
    }
}

/// How far an entity had come through a group of gates, in a save.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GateProgressDesc {
    pub group: u32,
    /// The place of the last gate it passed in order.
    pub last: u32,
    pub passed: u32,
    pub rounds: u32,
    pub out_of_order: u32,
    /// Seconds before the save that it began its round and passed its last gate.
    pub round_age: f64,
    pub last_age: f64,
    pub last_round: f32,
    pub best_round: f32,
}

/// A place on an entity that others snap to, in its own space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct SnapPointDesc {
    pub position: [f32; 3],
    /// The way out of the entity there: what snaps to it faces that way.
    pub direction: [f32; 3],
    /// Bits with the game's own meaning.
    pub kinds: u32,
}

impl Default for SnapPointDesc {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            direction: [0.0, 0.0, -1.0],
            kinds: 1,
        }
    }
}
