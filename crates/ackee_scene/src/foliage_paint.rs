//! Painted foliage (Phase 77f): instanced meshes painted onto any surface, kept in a file of
//! their own rather than as entities.
//!
//! An entity's `painted_foliage` section names a [`PaintedFoliage`] file (`*.painted.ron`):
//! the foliage *types* that can be painted -- each a `*.foliage.ron` layer for its meshes,
//! levels of detail and impostor, with the density, spacing, slope, height and scale rules
//! the brush places it by -- and the instances placed so far, each in world space. A game
//! draws them as a terrain's trees are drawn, in instanced patches culled by distance, and
//! never spawns an entity for one: a forest of fifty thousand trees is fifty thousand rows of
//! a buffer, not fifty thousand entities.
//!
//! A `foliage_volume` section fills a box with types from such a file: the editor scatters
//! them over every surface in it on a seeded lattice ([`lattice_hash`]), so the same volume
//! fills to the same instances, and filling again replaces only what the volume placed.

use serde::{Deserialize, Serialize};

use crate::format::{SceneError, is_default};

/// The suffix of a painted foliage file.
pub const PAINTED_SUFFIX: &str = ".painted.ron";

/// The entity section naming a painted foliage file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PaintedFoliageDesc {
    /// The `*.painted.ron` file, relative to the asset directory.
    pub file: String,
}

/// A procedural foliage volume: a box (in the entity's frame, scaled with it) the editor fills
/// with types from a painted foliage file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FoliageVolumeDesc {
    pub half_extents: [f32; 3],
    /// The `*.painted.ron` file the volume's instances go into.
    pub file: String,
    /// The types it places, by name; empty places every type.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
    /// Multiplies each type's density.
    pub density: f32,
    pub seed: u64,
}

impl Default for FoliageVolumeDesc {
    fn default() -> Self {
        Self {
            half_extents: [16.0, 8.0, 16.0],
            file: String::new(),
            types: Vec::new(),
            density: 1.0,
            seed: 0,
        }
    }
}

/// One kind of foliage the brush paints, and the rules it places it by.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FoliageTypeDesc {
    pub name: String,
    /// The `*.foliage.ron` layer it draws with (meshes, levels of detail, impostor, cull
    /// distance, wind), relative to the asset directory.
    pub foliage: String,
    /// Instances per hundred square metres at full strength.
    pub density: f32,
    /// The least distance between two instances of this type, in metres.
    pub spacing: f32,
    /// The surface slopes it grows on, in degrees from level.
    pub slope: [f32; 2],
    /// The heights it grows between, in metres.
    pub height: [f32; 2],
    /// The least and greatest scale.
    pub scale: [f32; 2],
    /// How far it leans with the surface: 0 upright, 1 along the normal.
    #[serde(skip_serializing_if = "is_default")]
    pub align_to_normal: f32,
    /// Metres it is sunk into the surface.
    #[serde(skip_serializing_if = "is_default")]
    pub sink: f32,
}

impl Default for FoliageTypeDesc {
    fn default() -> Self {
        Self {
            name: String::new(),
            foliage: String::new(),
            density: 4.0,
            spacing: 1.0,
            slope: [0.0, 35.0],
            height: [-10_000.0, 10_000.0],
            scale: [0.8, 1.2],
            align_to_normal: 0.0,
            sink: 0.0,
        }
    }
}

impl FoliageTypeDesc {
    /// Whether a surface point of this height and normal is one the type grows on.
    pub fn accepts(&self, height: f32, normal: [f32; 3]) -> bool {
        let ny = normal[1].clamp(-1.0, 1.0);
        let slope = ny.acos().to_degrees();
        (self.slope[0]..=self.slope[1]).contains(&slope)
            && (self.height[0]..=self.height[1]).contains(&height)
    }
}

/// One painted instance, in world space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PaintedInstance {
    /// Its type's index in [`PaintedFoliage::types`].
    pub kind: u16,
    pub position: [f32; 3],
    /// A unit quaternion (x, y, z, w).
    pub rotation: [f32; 4],
    pub scale: f32,
    /// The volume that placed it (its entity id), or 0 for the brush.
    #[serde(skip_serializing_if = "is_default")]
    pub volume: u64,
}

/// A painted foliage file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PaintedFoliage {
    pub types: Vec<FoliageTypeDesc>,
    pub instances: Vec<PaintedInstance>,
}

impl PaintedFoliage {
    pub fn load(path: &std::path::Path) -> Result<Self, SceneError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| SceneError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }

    pub fn parse(text: &str, path: &std::path::Path) -> Result<Self, SceneError> {
        ron::from_str(text).map_err(|e| SceneError::Parse {
            path: path.into(),
            message: e.to_string(),
        })
    }

    /// The file's text: one instance a line, so a stroke's diff is the lines it placed.
    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        let mut out = String::from("(\n    types: [\n");
        for kind in &self.types {
            let text = ron::ser::to_string_pretty(kind, config.clone())
                .expect("a foliage type always serializes");
            for line in text.lines() {
                out.push_str("        ");
                out.push_str(line);
                out.push('\n');
            }
            out.pop();
            out.push_str(",\n");
        }
        out.push_str("    ],\n    instances: [\n");
        for instance in &self.instances {
            out.push_str("        ");
            out.push_str(&ron::to_string(instance).expect("an instance always serializes"));
            out.push_str(",\n");
        }
        out.push_str("    ],\n)\n");
        out
    }

    /// The type named `name`.
    pub fn kind(&self, name: &str) -> Option<u16> {
        self.types
            .iter()
            .position(|t| t.name == name)
            .map(|i| i as u16)
    }

    /// How many instances each type has.
    pub fn counts(&self) -> Vec<usize> {
        let mut counts = vec![0; self.types.len()];
        for instance in &self.instances {
            if let Some(count) = counts.get_mut(usize::from(instance.kind)) {
                *count += 1;
            }
        }
        counts
    }
}

/// A well-mixed hash of a lattice point and a seed (SplitMix64's finaliser), so that a point's
/// instance depends on where it is and not on the order a brush reached it in.
pub fn lattice_hash(x: i64, z: i64, seed: u64) -> u64 {
    let mut h = seed
        ^ (x as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ (z as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f);
    h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ (h >> 31)
}

/// The `index`-th number in [0, 1) drawn from a hash.
pub fn unit(hash: u64, index: u64) -> f32 {
    let h = lattice_hash(index as i64, 0, hash);
    (h >> 40) as f32 / (1u64 << 24) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slope_and_height_filters() {
        let t = FoliageTypeDesc {
            slope: [0.0, 30.0],
            height: [0.0, 100.0],
            ..Default::default()
        };
        assert!(t.accepts(10.0, [0.0, 1.0, 0.0]));
        let steep = 50f32.to_radians();
        assert!(!t.accepts(10.0, [steep.sin(), steep.cos(), 0.0]));
        assert!(!t.accepts(-1.0, [0.0, 1.0, 0.0]));
        assert!(
            !t.accepts(10.0, [0.0, -1.0, 0.0]),
            "an overhang is 180 degrees"
        );
    }

    #[test]
    fn a_file_round_trips() {
        let file = PaintedFoliage {
            types: vec![FoliageTypeDesc {
                name: "fern".into(),
                foliage: "foliage/fern.foliage.ron".into(),
                ..Default::default()
            }],
            instances: vec![PaintedInstance {
                kind: 0,
                position: [1.0, 2.0, 3.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: 1.1,
                volume: 7,
            }],
        };
        let back = PaintedFoliage::parse(&file.to_ron(), std::path::Path::new("f")).unwrap();
        assert_eq!(back, file);
        assert_eq!(back.kind("fern"), Some(0));
        assert_eq!(back.counts(), [1]);
    }

    #[test]
    fn the_lattice_hash_is_spread_and_fixed() {
        assert_eq!(lattice_hash(3, 4, 9), lattice_hash(3, 4, 9));
        assert_ne!(lattice_hash(3, 4, 9), lattice_hash(4, 3, 9));
        let mean: f32 = (0..1000)
            .map(|i| unit(lattice_hash(i, 0, 1), 1))
            .sum::<f32>()
            / 1000.0;
        assert!((mean - 0.5).abs() < 0.05, "{mean}");
    }
}
