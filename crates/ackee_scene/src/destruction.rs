//! Entity sections for destruction and soft bodies (Phase 62), and the `*.fracture.ron` asset
//! that says how a mesh breaks.

use serde::{Deserialize, Serialize};

pub use ackee_destruction::{FractureSettings, Pattern, SoftSettings};

/// A `destructible` entity section: the entity's body breaks into the pieces its fracture
/// asset makes, when damage strains the connections between them past their limits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DestructibleDesc {
    /// The `*.fracture.ron` that says how it breaks.
    pub fracture: String,
    /// The pieces at its bottom stay where they are: a wall standing on the ground.
    pub anchored: bool,
    /// Contact forces under this many newtons do it no harm.
    pub force_threshold: f32,
    /// Damage per newton of contact force over the threshold.
    pub impact_damage: f32,
    /// Seconds a lone piece lies before it fades away.
    pub debris_seconds: f32,
    /// The connections broken so far: a save writes them, and a load breaks them again.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub broken: Vec<u32>,
}

impl Default for DestructibleDesc {
    fn default() -> Self {
        Self {
            fracture: String::new(),
            anchored: false,
            force_threshold: 500.0,
            impact_damage: 0.05,
            debris_seconds: 6.0,
            broken: Vec::new(),
        }
    }
}

/// The mesh a fracture asset breaks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FractureMesh {
    /// A box of these half-extents, in metres.
    Box { half_extents: [f32; 3] },
    /// The first mesh of a glTF model, relative to the asset root.
    Gltf(String),
}

impl Default for FractureMesh {
    fn default() -> Self {
        FractureMesh::Box {
            half_extents: [0.5, 0.5, 0.5],
        }
    }
}

/// A `*.fracture.ron` asset: a mesh, how it breaks, and how its broken faces look. The cook
/// breaks it into a geometry collection; loose, the engine breaks it when it loads.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FractureAsset {
    pub mesh: FractureMesh,
    pub settings: FractureSettings,
    /// The colour of the faces the breaks make (the outside keeps the entity's material).
    pub interior_color: Option<[f32; 4]>,
}

impl FractureAsset {
    pub fn parse(text: &str) -> Result<Self, String> {
        ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
            .from_str(text)
            .map_err(|e| format!("not a fracture asset: {e}"))
    }
}

/// A `soft_body` entity section: the entity's mesh, a cage of tetrahedra that squash and
/// spring back.
pub type SoftBodyDesc = SoftSettings;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fracture_asset_reads_with_defaults() {
        let asset = FractureAsset::parse(
            "(mesh: Box(half_extents: (2.0, 1.5, 0.15)), settings: (pattern: Clustered(clusters: 4, pieces: 6), seed: 9), interior_color: (0.5, 0.5, 0.5, 1.0))",
        )
        .unwrap();
        assert_eq!(asset.settings.seed, 9);
        assert_eq!(
            asset.settings.strength,
            FractureSettings::default().strength
        );
        assert!(asset.interior_color.is_some());
    }
}
