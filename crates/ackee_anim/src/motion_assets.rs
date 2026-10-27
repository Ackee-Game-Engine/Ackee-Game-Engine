//! Motion-matching assets (Phase 80c): what the database editor writes and the engine builds
//! databases from, and the chooser tables that pick one.
//!
//! A [`MotionDatabaseAsset`] (`*.mmdb.ron`) lists clips, each with tags (`walk`, `turn`,
//! `crouch`) and whether a mirrored copy goes in too; the six feature channels' weights
//! ([`ChannelWeights`]); and the rate frames are taken at. [`MotionDatabaseAsset::clip_list`]
//! is the database's clips, mirrored copies (`<clip>.mirror`) after their originals, and
//! [`MotionDatabaseAsset::allowed`] which of them carry a set of tags, for
//! [`crate::MotionDatabase::search_where`].
//!
//! A [`ChooserTable`] (`*.chooser.ron`) is rows of conditions on graph parameters (`speed >
//! 3.5`, `stance == "Crouch"`, `armed == true`), each naming a database and the tags to search
//! it with; the first row whose conditions all hold is chosen, and `fallback` when none does.
//! Comparisons are plain `f32` and text equality, in row order, so a table picks the same row
//! on every machine.

use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::motion_matching::{DatabaseClip, FeatureWeights};

/// The suffix of a motion-matching database file.
pub const MOTION_DATABASE_SUFFIX: &str = ".mmdb.ron";

/// The suffix of a chooser table.
pub const CHOOSER_SUFFIX: &str = ".chooser.ron";

/// What a mirrored copy of a clip is called in the database.
pub const MIRROR_SUFFIX: &str = ".mirror";

fn yes() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// One clip of a database.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatabaseEntry {
    pub clip: String,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub looping: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Whether a mirrored copy of the clip (left made right) goes in as well.
    #[serde(default, skip_serializing_if = "is_false")]
    pub mirror: bool,
}

impl DatabaseEntry {
    pub fn new(clip: &str) -> Self {
        Self {
            clip: clip.to_owned(),
            looping: true,
            tags: Vec::new(),
            mirror: false,
        }
    }
}

/// How much each feature channel counts: [`FeatureWeights`] as a file writes it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChannelWeights {
    pub foot_position: f32,
    pub foot_velocity: f32,
    pub hip_position: f32,
    pub hip_velocity: f32,
    pub trajectory_position: f32,
    pub trajectory_direction: f32,
}

impl Default for ChannelWeights {
    fn default() -> Self {
        let w = FeatureWeights::default();
        Self {
            foot_position: w.foot_position,
            foot_velocity: w.foot_velocity,
            hip_position: w.hip_position,
            hip_velocity: w.hip_velocity,
            trajectory_position: w.trajectory_position,
            trajectory_direction: w.trajectory_direction,
        }
    }
}

impl ChannelWeights {
    /// The weights in [`crate::motion_matching::CHANNELS`] order.
    pub fn as_array(&self) -> [f32; 6] {
        [
            self.foot_position,
            self.foot_velocity,
            self.hip_position,
            self.hip_velocity,
            self.trajectory_position,
            self.trajectory_direction,
        ]
    }

    /// Mutable references in [`crate::motion_matching::CHANNELS`] order, for an editor.
    pub fn as_mut_array(&mut self) -> [&mut f32; 6] {
        [
            &mut self.foot_position,
            &mut self.foot_velocity,
            &mut self.hip_position,
            &mut self.hip_velocity,
            &mut self.trajectory_position,
            &mut self.trajectory_direction,
        ]
    }
}

impl From<ChannelWeights> for FeatureWeights {
    fn from(w: ChannelWeights) -> Self {
        Self {
            foot_position: w.foot_position,
            foot_velocity: w.foot_velocity,
            hip_position: w.hip_position,
            hip_velocity: w.hip_velocity,
            trajectory_position: w.trajectory_position,
            trajectory_direction: w.trajectory_direction,
        }
    }
}

fn default_rate() -> f32 {
    30.0
}

/// A motion-matching database as a file (`*.mmdb.ron`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MotionDatabaseAsset {
    pub clips: Vec<DatabaseEntry>,
    pub weights: ChannelWeights,
    #[serde(default = "default_rate")]
    pub rate: f32,
}

impl Default for MotionDatabaseAsset {
    fn default() -> Self {
        Self {
            clips: Vec::new(),
            weights: ChannelWeights::default(),
            rate: default_rate(),
        }
    }
}

impl MotionDatabaseAsset {
    pub fn parse(text: &str, path: &Path) -> Result<Self, String> {
        let asset: Self = ron::from_str(text).map_err(|e| format!("`{}`: {e}", path.display()))?;
        if let Some(problem) = asset.problems().into_iter().next() {
            return Err(format!("`{}`: {problem}", path.display()));
        }
        Ok(asset)
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("databases always serialize")
    }

    /// What is wrong with the file, one line each.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for entry in &self.clips {
            if entry.clip.is_empty() {
                out.push("a database clip names no clip".to_owned());
            } else if !seen.insert(entry.clip.as_str()) {
                out.push(format!("`{}` is in the database twice", entry.clip));
            }
        }
        for (name, weight) in crate::motion_matching::CHANNELS
            .iter()
            .zip(self.weights.as_array())
        {
            if !(weight.is_finite() && weight >= 0.0) {
                out.push(format!(
                    "the weight of `{name}` is {weight}; it needs to be 0 or more"
                ));
            }
        }
        if !(self.rate.is_finite() && self.rate > 0.0) {
            out.push(format!("a rate of {} frames a second", self.rate));
        }
        out
    }

    /// The database's clips in order, each mirrored copy after its original.
    pub fn clip_list(&self) -> Vec<DatabaseClip> {
        let mut out = Vec::with_capacity(self.clips.len() * 2);
        for entry in &self.clips {
            out.push(DatabaseClip {
                name: entry.clip.clone(),
                looping: entry.looping,
            });
            if entry.mirror {
                out.push(DatabaseClip {
                    name: format!("{}{MIRROR_SUFFIX}", entry.clip),
                    looping: entry.looping,
                });
            }
        }
        out
    }

    /// The clips that need mirroring: each original and its mirrored copy's name.
    pub fn mirrors(&self) -> Vec<(String, String)> {
        self.clips
            .iter()
            .filter(|e| e.mirror)
            .map(|e| (e.clip.clone(), format!("{}{MIRROR_SUFFIX}", e.clip)))
            .collect()
    }

    /// Every tag the database's clips carry, in order.
    pub fn tags(&self) -> Vec<String> {
        let tags: BTreeSet<&String> = self.clips.iter().flat_map(|e| &e.tags).collect();
        tags.into_iter().cloned().collect()
    }

    /// For each clip of [`MotionDatabaseAsset::clip_list`], whether it carries every one of
    /// `tags` (a mirrored copy carries its original's).
    pub fn allowed(&self, tags: &[String]) -> Vec<bool> {
        let mut out = Vec::new();
        for entry in &self.clips {
            let ok = tags.iter().all(|t| entry.tags.contains(t));
            out.push(ok);
            if entry.mirror {
                out.push(ok);
            }
        }
        out
    }
}

/// How a chooser condition compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Compare {
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    Equal,
    NotEqual,
}

impl Compare {
    pub const ALL: [Self; 6] = [
        Self::Less,
        Self::LessOrEqual,
        Self::Greater,
        Self::GreaterOrEqual,
        Self::Equal,
        Self::NotEqual,
    ];

    pub fn symbol(self) -> &'static str {
        match self {
            Self::Less => "<",
            Self::LessOrEqual => "<=",
            Self::Greater => ">",
            Self::GreaterOrEqual => ">=",
            Self::Equal => "==",
            Self::NotEqual => "!=",
        }
    }
}

/// A value a condition compares a parameter with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ChooserValue {
    Bool(bool),
    Number(f32),
    Text(String),
}

impl ChooserValue {
    fn number(&self) -> Option<f32> {
        match self {
            Self::Number(v) => Some(*v),
            Self::Bool(v) => Some(f32::from(u8::from(*v))),
            Self::Text(_) => None,
        }
    }
}

/// `parameter op value`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    pub parameter: String,
    pub compare: Compare,
    pub value: ChooserValue,
}

impl Condition {
    /// Whether the condition holds for the parameter's value; a parameter the graph has not got
    /// holds nothing.
    pub fn holds(&self, value: Option<&ChooserValue>) -> bool {
        let Some(value) = value else {
            return false;
        };
        match (value, &self.value) {
            (ChooserValue::Text(a), ChooserValue::Text(b)) => match self.compare {
                Compare::Equal => a == b,
                Compare::NotEqual => a != b,
                _ => false,
            },
            _ => {
                let (Some(a), Some(b)) = (value.number(), self.value.number()) else {
                    return false;
                };
                match self.compare {
                    Compare::Less => a < b,
                    Compare::LessOrEqual => a <= b,
                    Compare::Greater => a > b,
                    Compare::GreaterOrEqual => a >= b,
                    Compare::Equal => a == b,
                    Compare::NotEqual => a != b,
                }
            }
        }
    }
}

/// A row of a chooser: when, which database, and with which tags.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChooserRow {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub when: Vec<Condition>,
    pub database: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// Rows tried in order (`*.chooser.ron`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChooserTable {
    pub rows: Vec<ChooserRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
}

/// What a chooser picked: the row (none for the fallback), the database and its tags.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice<'a> {
    pub row: Option<usize>,
    pub database: &'a str,
    pub tags: &'a [String],
}

impl ChooserTable {
    pub fn parse(text: &str, path: &Path) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| format!("`{}`: {e}", path.display()))
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("chooser tables always serialize")
    }

    /// The first row whose conditions all hold for the parameters `lookup` gives, or the
    /// fallback.
    pub fn choose(&self, lookup: impl Fn(&str) -> Option<ChooserValue>) -> Option<Choice<'_>> {
        for (index, row) in self.rows.iter().enumerate() {
            if row
                .when
                .iter()
                .all(|c| c.holds(lookup(&c.parameter).as_ref()))
            {
                return Some(Choice {
                    row: Some(index),
                    database: &row.database,
                    tags: &row.tags,
                });
            }
        }
        self.fallback.as_deref().map(|database| Choice {
            row: None,
            database,
            tags: &[],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_database_lists_mirrors_after_their_clips_and_filters_by_tag() {
        let mut asset = MotionDatabaseAsset::default();
        asset.clips.push(DatabaseEntry {
            tags: vec!["walk".into()],
            ..DatabaseEntry::new("Walk")
        });
        asset.clips.push(DatabaseEntry {
            tags: vec!["turn".into(), "walk".into()],
            mirror: true,
            ..DatabaseEntry::new("TurnLeft")
        });
        let names: Vec<String> = asset.clip_list().into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["Walk", "TurnLeft", "TurnLeft.mirror"]);
        assert_eq!(asset.allowed(&["turn".into()]), [false, true, true]);
        assert_eq!(asset.allowed(&[]), [true, true, true]);
        assert_eq!(asset.tags(), ["turn", "walk"]);
        let text = asset.to_ron();
        assert_eq!(
            MotionDatabaseAsset::parse(&text, Path::new("x")).unwrap(),
            asset
        );
        asset.clips.push(DatabaseEntry::new("Walk"));
        asset.weights.hip_velocity = -1.0;
        assert_eq!(asset.problems().len(), 2);
    }

    #[test]
    fn a_chooser_takes_the_first_row_that_holds() {
        let text = r#"(
            rows: [
                (when: [(parameter: "stance", compare: Equal, value: "Crouch")], database: "crouch.mmdb.ron"),
                (when: [(parameter: "speed", compare: Greater, value: 3.5), (parameter: "armed", compare: Equal, value: true)], database: "run.mmdb.ron", tags: ["armed"]),
                (when: [(parameter: "speed", compare: Greater, value: 3.5)], database: "run.mmdb.ron"),
            ],
            fallback: Some("walk.mmdb.ron"),
        )"#;
        let table = ChooserTable::parse(text, Path::new("x")).unwrap();
        let pick = |speed: f32, armed: bool, stance: &str| {
            let stance = stance.to_owned();
            let choice = table
                .choose(|name| match name {
                    "speed" => Some(ChooserValue::Number(speed)),
                    "armed" => Some(ChooserValue::Bool(armed)),
                    "stance" => Some(ChooserValue::Text(stance.clone())),
                    _ => None,
                })
                .unwrap();
            (choice.row, choice.database.to_owned(), choice.tags.to_vec())
        };
        assert_eq!(
            pick(1.0, false, "Stand"),
            (None, "walk.mmdb.ron".into(), vec![])
        );
        assert_eq!(pick(5.0, false, "Stand").0, Some(2));
        assert_eq!(pick(5.0, true, "Stand").2, ["armed"]);
        assert_eq!(pick(5.0, true, "Crouch").0, Some(0));
        let back = ChooserTable::parse(&table.to_ron(), Path::new("x")).unwrap();
        assert_eq!(back, table);
    }
}
