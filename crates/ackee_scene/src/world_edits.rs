//! What a save keeps of the changes a game made to the world's ground (ABI 1.62, ADR 0162): the
//! terrain's changed tiles, its tunnels and its water. Absent in every hand-written scene, and
//! in saves of projects that do not set `[game] save_world_edits`.
//!
//! The ground is written as what differs from its files (`ackee_terrain`'s tile patches, as
//! base64), tunnels and poured water as what they are made from: loading makes them again.

use serde::{Deserialize, Serialize};

/// Cells or metres in a row: the first's X and Z, and how many along X.
pub type Run = (i32, i32, u32);

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldEditsDesc {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub terrains: Vec<TerrainEditsDesc>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tunnels: Vec<TunnelEditDesc>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub roads: Vec<RoadEditDesc>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub junctions: Vec<JunctionEditDesc>,
    /// Networks of roads the game loaded (ABI 1.65).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub networks: Vec<crate::road_network::RoadNetworkPlace>,
    /// Where gameplay may change the world, as absolute X and Z: the least and the most.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds: Option<([f64; 2], [f64; 2])>,
    /// Water the scene placed, as it is now.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub placed_water: Vec<PlacedWaterDesc>,
    /// Water the game poured, in the order it was.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub poured_water: Vec<PouredWaterDesc>,
}

impl WorldEditsDesc {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerrainEditsDesc {
    /// The terrain entity's scene id.
    pub terrain: u64,
    /// Each changed tile, `(x, z, patch)`.
    pub tiles: Vec<(u32, u32, String)>,
}

/// A tunnel, in its terrain's space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TunnelEditDesc {
    pub terrain: u64,
    pub points: Vec<[f32; 3]>,
    pub radius: f32,
    /// The cells it opened, and so fills when it goes.
    pub opened: Vec<Run>,
    /// The lining's, the floor's and the outside's; the engine's concrete where there is none.
    #[serde(default)]
    pub materials: [Option<EditMaterialDesc>; 3],
    #[serde(default = "yes", skip_serializing_if = "Clone::clone")]
    pub collider: bool,
}

/// A road, from its middle, which is at an absolute position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoadEditDesc {
    pub at: [f64; 3],
    /// X, Y, Z and how it banks.
    pub points: Vec<[f32; 4]>,
    /// Offset, height and slot.
    pub section: Vec<(f32, f32, u32)>,
    pub structure: u32,
    pub deck: f32,
    pub bridge_above: f32,
    pub buried_below: f32,
    pub support_spacing: f32,
    pub support_width: f32,
    /// By slot; the engine's own where there is none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<Option<EditMaterialDesc>>,
    #[serde(default = "yes", skip_serializing_if = "Clone::clone")]
    pub collider: bool,
}

/// A junction, from its middle, which is at an absolute position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JunctionEditDesc {
    pub at: [f64; 3],
    /// The ends of the roads it joins.
    pub ends: Vec<RoadEndDesc>,
    pub surface: u32,
    pub line: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<Option<EditMaterialDesc>>,
    #[serde(default = "yes", skip_serializing_if = "Clone::clone")]
    pub collider: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoadEndDesc {
    pub middle: [f32; 3],
    pub heading: [f32; 3],
    pub edge: Vec<[f32; 3]>,
    pub slots: Vec<u32>,
}

fn yes() -> bool {
    true
}

/// A material a game made while it ran.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum EditMaterialDesc {
    /// A material file, relative to the asset directory.
    File(String),
    Params {
        flags: u32,
        base_color: [f32; 4],
        emissive: [f32; 3],
        roughness: f32,
        metallic: f32,
        uv_scale: [f32; 2],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        texture: Option<String>,
    },
}

/// What water looks like and what pours into it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct WaterLookDesc {
    pub absorption: [f32; 3],
    pub scattering: [f32; 3],
    /// Point (in the space the body is saved in), direction, speed and width.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inflows: Vec<([f32; 3], [f32; 3], f32, f32)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlacedWaterDesc {
    /// The water entity's scene id.
    pub water: u64,
    /// In the entity's space: where it stands, and where it is going.
    pub level: f32,
    pub target: f32,
    pub rate: f32,
    pub look: WaterLookDesc,
    /// Metres of ground an ocean is kept off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dry: Vec<Run>,
    /// It goes when it has drained.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removing: bool,
}

/// Poured water, in its terrain's space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PouredWaterDesc {
    pub terrain: u64,
    /// A corner of the ground it covers.
    pub source: (i32, i32),
    pub level: f32,
    pub target: f32,
    pub rate: f32,
    pub look: WaterLookDesc,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removing: bool,
}

/// Cells as runs along X, in order of Z then X.
pub fn runs_of(cells: impl IntoIterator<Item = (i32, i32)>) -> Vec<Run> {
    let mut cells: Vec<(i32, i32)> = cells.into_iter().map(|(x, z)| (z, x)).collect();
    cells.sort_unstable();
    cells.dedup();
    let mut runs: Vec<Run> = Vec::new();
    for (z, x) in cells {
        match runs.last_mut() {
            Some((x0, z0, n)) if *z0 == z && i64::from(*x0) + i64::from(*n) == i64::from(x) => {
                *n += 1;
            }
            _ => runs.push((x, z, 1)),
        }
    }
    runs
}

const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Bytes as base64, without padding.
pub fn to_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let word = (0..3).fold(0u32, |w, i| {
            w << 8 | u32::from(chunk.get(i).copied().unwrap_or(0))
        });
        for digit in 0..=chunk.len() {
            out.push(DIGITS[(word >> (18 - 6 * digit) & 63) as usize] as char);
        }
    }
    out
}

/// What [`to_base64`] wrote; `None` for anything else.
pub fn from_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3 + 2);
    for chunk in text.as_bytes().chunks(4) {
        if chunk.len() == 1 {
            return None;
        }
        let mut word = 0u32;
        for i in 0..4 {
            let digit = match chunk.get(i) {
                Some(c) => DIGITS.iter().position(|d| d == c)? as u32,
                None => 0,
            };
            word = word << 6 | digit;
        }
        out.extend_from_slice(&word.to_be_bytes()[1..chunk.len()]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_come_back_from_base64() {
        for len in 0..70usize {
            let bytes: Vec<u8> = (0..len).map(|i| (i * 89 + 7) as u8).collect();
            assert_eq!(from_base64(&to_base64(&bytes)), Some(bytes));
        }
        assert_eq!(to_base64(b"Man"), "TWFu");
        assert_eq!(from_base64("TW!u"), None);
        assert_eq!(from_base64("TWFuT"), None);
    }

    #[test]
    fn cells_become_runs() {
        let runs = runs_of([(3, 1), (1, 1), (2, 1), (-1, 0), (5, 1), (3, 1)]);
        assert_eq!(runs, [(-1, 0, 1), (1, 1, 3), (5, 1, 1)]);
    }
}
