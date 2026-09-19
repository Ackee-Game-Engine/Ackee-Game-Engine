//! The mapping table: how a base's own expression targets become the fifty-two ARKit shapes.
//!
//! The engine's facial convention is the ARKit names (`ackee_asset::face::ARKIT_SHAPES`), and
//! a performance drives a character by them. A base human, though, rarely carries them: a
//! library of expression targets is as likely to hold `smile`, `browsUp` and `mouthOpen`, and
//! a shape like `mouthSmileLeft` is then half of one of those and none of another. This table
//! is that arithmetic, written down: each ARKit name is a weighted sum of the base's own
//! expression targets.
//!
//! The base this crate generates authors its expressions **under the ARKit names themselves**,
//! so its table is the identity and nothing is lost in translation. The table earns its keep
//! for imported bases, where [`crate::makehuman_import`] fills it in from the import table the
//! user wrote.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_asset::MorphTarget;
use ackee_asset::face::ARKIT_SHAPES;
use serde::{Deserialize, Serialize};

/// The suffix of a shapes side-car, written beside a baked character.
pub const SHAPES_SUFFIX: &str = ".shapes.ron";

/// Which of the base's expression targets make up each ARKit shape, and how much of each.
///
/// An ARKit name that is absent, or whose row is empty, is a shape the base cannot make; it
/// is still produced as a named target with no deltas, and reported as missing.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ArkitTable {
    pub shapes: BTreeMap<String, BTreeMap<String, f32>>,
}

impl ArkitTable {
    /// The table of a base whose expressions already carry the ARKit names.
    pub fn identity() -> Self {
        Self {
            shapes: ARKIT_SHAPES
                .iter()
                .map(|&name| (name.to_owned(), BTreeMap::from([(name.to_owned(), 1.0)])))
                .collect(),
        }
    }

    /// Whether every shape is simply itself.
    pub fn is_identity(&self) -> bool {
        *self == Self::identity()
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, String> {
        let table: Self = ron::from_str(text).map_err(|e| format!("`{}`: {e}", path.display()))?;
        if let Some(name) = table
            .shapes
            .keys()
            .find(|name| ackee_asset::face::arkit_index(name).is_none())
        {
            return Err(format!(
                "`{}`: `{name}` is not one of the fifty-two ARKit shapes",
                path.display()
            ));
        }
        Ok(table)
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("mapping tables always serialize")
    }

    /// The base's own expression targets the table draws on, sorted.
    pub fn sources(&self) -> Vec<String> {
        let mut sources: Vec<String> = self
            .shapes
            .values()
            .flat_map(|row| row.keys().cloned())
            .collect();
        sources.sort();
        sources.dedup();
        sources
    }

    /// The fifty-two ARKit targets over a mesh of `count` vertices, built from the base's own
    /// expression targets.
    ///
    /// Every one of the fifty-two comes back, in the order `ARKIT_SHAPES` lists them, so a
    /// character always has the whole vocabulary even where some of it is silent. The ones
    /// with nothing behind them come back empty, which is what [`missing`] reports.
    pub fn resolve(&self, expressions: &[MorphTarget], count: usize) -> Vec<MorphTarget> {
        ARKIT_SHAPES
            .iter()
            .map(|&name| {
                let mut dense = vec![[0.0f32; 3]; count];
                if let Some(row) = self.shapes.get(name) {
                    // A BTreeMap, so the sources are summed in name order on every machine.
                    for (source, &weight) in row {
                        let Some(target) = expressions.iter().find(|t| t.name == *source) else {
                            continue;
                        };
                        for (&vertex, delta) in target.indices.iter().zip(&target.positions) {
                            if let Some(into) = dense.get_mut(vertex as usize) {
                                (0..3).for_each(|k| into[k] += delta[k] * weight);
                            }
                        }
                    }
                }
                MorphTarget::from_dense(name, &dense, None, None)
            })
            .collect()
    }
}

/// The ARKit shapes a model's resolved targets have nothing behind them, in alphabetical
/// order: what a `.shapes.ron` calls `missing` and what a performance will not drive.
pub fn missing(targets: &[MorphTarget]) -> Vec<String> {
    ARKIT_SHAPES
        .iter()
        .filter(|&&name| {
            targets
                .iter()
                .find(|target| target.name == name)
                .is_none_or(|target| target.indices.is_empty())
        })
        .map(|&name| name.to_owned())
        .collect()
}

/// A `<stem>.shapes.ron`: the model's morph target names mapped to ARKit names, and the ARKit
/// shapes the model has nothing for.
///
/// A baked character names its targets after the ARKit shapes, so the map is each present
/// shape standing for itself. The file is still written, because it is where the loader looks
/// and because `missing` is the only place the silence is recorded.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShapesSidecar {
    pub shapes: BTreeMap<String, String>,
    pub missing: Vec<String>,
}

impl ShapesSidecar {
    /// The side-car for a baked model's targets.
    pub fn of(targets: &[MorphTarget]) -> Self {
        let absent = missing(targets);
        Self {
            shapes: ARKIT_SHAPES
                .iter()
                .filter(|&&name| !absent.iter().any(|m| m == name))
                .map(|&name| (name.to_owned(), name.to_owned()))
                .collect(),
            missing: absent,
        }
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("shape side-cars always serialize")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn target(name: &str, vertex: u32, delta: [f32; 3]) -> MorphTarget {
        MorphTarget {
            name: name.to_owned(),
            indices: vec![vertex],
            positions: vec![delta],
            normals: Vec::new(),
            tangents: Vec::new(),
        }
    }

    #[test]
    fn the_identity_table_round_trips_and_names_only_arkit_shapes() {
        let table = ArkitTable::identity();
        assert!(table.is_identity());
        assert_eq!(table.shapes.len(), 52);
        let text = table.to_ron();
        assert_eq!(ArkitTable::parse(&text, Path::new("t.ron")).unwrap(), table);
        let wrong = "(shapes: {\"eyebrowWiggle\": {\"smile\": 1.0}})";
        assert!(
            ArkitTable::parse(wrong, Path::new("t.ron"))
                .unwrap_err()
                .contains("eyebrowWiggle")
        );
    }

    #[test]
    fn a_table_mixes_the_bases_own_shapes_into_the_fifty_two() {
        let table = ArkitTable {
            shapes: BTreeMap::from([
                (
                    "mouthSmileLeft".to_owned(),
                    BTreeMap::from([("smile".to_owned(), 0.5), ("cheeksUp".to_owned(), 0.25)]),
                ),
                (
                    "jawOpen".to_owned(),
                    BTreeMap::from([("mouthOpen".to_owned(), 1.0)]),
                ),
            ]),
        };
        assert_eq!(table.sources(), ["cheeksUp", "mouthOpen", "smile"]);
        let expressions = [
            target("smile", 0, [1.0, 0.0, 0.0]),
            target("cheeksUp", 0, [0.0, 4.0, 0.0]),
            target("mouthOpen", 1, [0.0, -2.0, 0.0]),
        ];
        let resolved = table.resolve(&expressions, 2);
        assert_eq!(resolved.len(), 52);
        let smile = resolved
            .iter()
            .find(|t| t.name == "mouthSmileLeft")
            .unwrap();
        assert_eq!(smile.indices, [0]);
        assert_eq!(smile.positions, [[0.5, 1.0, 0.0]]);
        let jaw = resolved.iter().find(|t| t.name == "jawOpen").unwrap();
        assert_eq!(jaw.positions, [[0.0, -2.0, 0.0]]);
        // Fifty of the fifty-two had nothing behind them and are reported as such.
        let side_car = ShapesSidecar::of(&resolved);
        assert_eq!(side_car.missing.len(), 50);
        assert_eq!(side_car.shapes.len(), 2);
        assert!(!side_car.missing.contains(&"jawOpen".to_owned()));
    }
}
