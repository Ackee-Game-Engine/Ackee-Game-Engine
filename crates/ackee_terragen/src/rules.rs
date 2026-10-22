//! Painting by rule (Phase 51d).
//!
//! A `*.rules.ron` paints splat layers from what the ground below it is like: its slope,
//! height, curvature, how much water gathers there and the biome. As a stack layer it paints
//! over the layers under it, rule after rule, and hand painting can go on a layer above it.
//!
//! ```ron
//! (rules: [
//!     (layer: 1, height: Some((0.0, 0.08)), blend: 0.02),          // sand by the water
//!     (layer: 2, slope: Some((30.0, 45.0)), blend: 4.0),          // scree
//!     (layer: 3, slope: Some((45.0, 90.0)), blend: 0.0),          // rock on cliffs
//! ])
//! ```
//!
//! A condition is a range a mask must be in, fading over `blend` (in the mask's own units:
//! degrees for slope, normalized height for height) outside it. A rule's weight is the product
//! of its conditions times its `strength`. The flow a rule reads is a generator's `flow` output
//! from below it in the stack, routed over the whole terrain, so it has no seams at tile edges.

use serde::{Deserialize, Serialize};

use crate::field::Field;
use crate::graph::slope_degrees;

fn one() -> f32 {
    1.0
}

/// One rule: a layer and where it goes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub layer: usize,
    /// Degrees.
    #[serde(default)]
    pub slope: Option<(f32, f32)>,
    /// Normalized height, 0 to 1.
    #[serde(default)]
    pub height: Option<(f32, f32)>,
    /// About -1 (hollows) to 1 (ridges).
    #[serde(default)]
    pub curvature: Option<(f32, f32)>,
    /// Flow accumulation, 0 to 1.
    #[serde(default)]
    pub flow: Option<(f32, f32)>,
    /// Only in these biomes (indices into the biome map).
    #[serde(default)]
    pub biomes: Vec<u8>,
    #[serde(default)]
    pub blend: f32,
    #[serde(default = "one")]
    pub strength: f32,
}

/// A `*.rules.ron`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub rules: Vec<Rule>,
}

/// What the rules see of the ground.
#[derive(Debug)]
pub struct Ground<'a> {
    pub height: &'a Field,
    pub spacing: f32,
    pub height_range: f32,
    /// The biome at each sample, if the terrain has a biome map.
    pub biome: Option<&'a Field>,
    /// How much water gathers at each sample (a generator's flow output, routed over the whole
    /// terrain), if a layer below gives it.
    pub flow: Option<&'a Field>,
}

fn band(v: f32, (lo, hi): (f32, f32), blend: f32) -> f32 {
    if v >= lo && v <= hi {
        return 1.0;
    }
    if blend <= 0.0 {
        return 0.0;
    }
    let outside = if v < lo { lo - v } else { v - hi };
    (1.0 - outside / blend).max(0.0)
}

impl Rules {
    pub fn parse(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .expect("rules serialize")
    }

    /// Each rule's layer and weight at every sample, in order.
    pub fn masks(&self, ground: &Ground) -> Vec<(usize, Field)> {
        let needs = |f: fn(&Rule) -> bool| self.rules.iter().any(f);
        let slope = needs(|r| r.slope.is_some())
            .then(|| slope_degrees(ground.height, ground.spacing, ground.height_range));
        let curvature = needs(|r| r.curvature.is_some()).then(|| {
            crate::graph::curvature_of(ground.height, ground.spacing, ground.height_range)
        });
        self.rules
            .iter()
            .map(|rule| {
                let mut mask = ground.height.same_shape(rule.strength.clamp(0.0, 1.0));
                let mut narrow = |source: &Field, range: (f32, f32)| {
                    for (m, &v) in mask.data.iter_mut().zip(&source.data) {
                        *m *= band(v, range, rule.blend);
                    }
                };
                if let (Some(range), Some(s)) = (rule.slope, &slope) {
                    narrow(s, range);
                }
                if let Some(range) = rule.height {
                    narrow(ground.height, range);
                }
                if let (Some(range), Some(c)) = (rule.curvature, &curvature) {
                    narrow(c, range);
                }
                if let Some(range) = rule.flow {
                    match ground.flow {
                        Some(f) => narrow(f, range),
                        None => mask.data.fill(0.0),
                    }
                }
                if !rule.biomes.is_empty() {
                    match ground.biome {
                        Some(biome) => {
                            for (m, &b) in mask.data.iter_mut().zip(&biome.data) {
                                if !rule.biomes.contains(&(b.round().max(0.0) as u8)) {
                                    *m = 0.0;
                                }
                            }
                        }
                        None => mask.data.fill(0.0),
                    }
                }
                (rule.layer, mask)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_select_by_slope_and_height() {
        // A ramp: flat for x < 16, then rising at 60°.
        let rise = 60f32.to_radians().tan();
        let height = Field::from_fn((0, 0), 32, 8, |x, _| {
            if x < 16 {
                0.1
            } else {
                0.1 + (x - 16) as f32 * rise / 100.0
            }
        });
        let rules = Rules::parse(
            "(rules: [(layer: 3, slope: Some((45.0, 90.0))), (layer: 1, height: Some((0.0, 0.11)))])",
        )
        .unwrap();
        let masks = rules.masks(&Ground {
            height: &height,
            spacing: 1.0,
            height_range: 100.0,
            biome: None,
            flow: None,
        });
        assert_eq!(masks[0].0, 3);
        assert_eq!(masks[0].1.get(24, 4), 1.0);
        assert_eq!(masks[0].1.get(4, 4), 0.0);
        assert_eq!(masks[1].1.get(4, 4), 1.0);
        assert_eq!(masks[1].1.get(24, 4), 0.0);
        assert_eq!(Rules::parse(&rules.to_ron()).unwrap(), rules);
    }
}
