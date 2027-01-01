//! Things built from parts (ABI 1.67, ADR 0168): the parts (`*.part.ron`), what a scene or a file
//! (`*.assembly.ron`) says is built of them, and the limits a game sets (`*.limits.ron`).
//!
//! What a part does is said in named numbers and curves. The names belong to the game but for those
//! the engine reads, which start with `engine.`, `vehicle.`, `axles.`, `front.`, `rear.` and
//! `axle1.` on.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_reflect::Reflect;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::format::SceneError;

/// What the files are called after their own names.
pub const PART_SUFFIX: &str = ".part.ron";
pub const ASSEMBLY_SUFFIX: &str = ".assembly.ron";
pub const LIMITS_SUFFIX: &str = ".limits.ron";

/// The most parts of one assembly, and how deep they go.
pub const MAX_PARTS: usize = 512;
pub const MAX_DEPTH: usize = 16;

/// What a part does to a number: the last that sets it counts, what is added is added to that, and
/// then it is multiplied.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Change {
    Set(f32),
    Add(f32),
    Times(f32),
}

/// What a part does to a curve, a list of `(x, value)` with rising x: the same, at every x.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CurveChange {
    Set(Vec<[f32; 2]>),
    Add(Vec<[f32; 2]>),
    Times(Vec<[f32; 2]>),
}

impl CurveChange {
    pub fn points(&self) -> &[[f32; 2]] {
        match self {
            Self::Set(points) | Self::Add(points) | Self::Times(points) => points,
        }
    }
}

/// What a part wears by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WornBy {
    /// Hours.
    #[default]
    Time,
    /// Hours of the engine giving all it can; an idle one wears hardly any.
    Work,
    /// Kilometres.
    Distance,
}

/// How a part wears.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WearDesc {
    pub by: WornBy,
    /// How many of those it lasts.
    pub life: f32,
    /// How many times faster it wears with the engine as hot as it may be and hotter, knocking by
    /// one octane, and turned a tenth past its limit. 0 does nothing.
    pub heat: f32,
    pub knock: f32,
    pub over_rev: f32,
    /// How worn it is when it fails, 0 to 1; it never does over 1.
    pub fails_at: f32,
    /// What is done to the numbers when it is wholly worn, and by as much as it is worn before.
    pub worn: BTreeMap<String, Change>,
    /// What is done to them once it has failed.
    pub failed: BTreeMap<String, Change>,
}

impl Default for WearDesc {
    fn default() -> Self {
        Self {
            by: WornBy::Time,
            life: 100.0,
            heat: 0.0,
            knock: 0.0,
            over_rev: 0.0,
            fails_at: 1.0,
            worn: BTreeMap::new(),
            failed: BTreeMap::new(),
        }
    }
}

/// A place on a part that another goes on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlaceDesc {
    pub name: String,
    /// The kinds of part, and what parts say they fit, that go here. Any does where it is empty.
    pub takes: Vec<String>,
    /// From the part this is on: metres, and Euler degrees.
    pub at: [f32; 3],
    pub rotation: [f32; 3],
    /// The assembly is not whole without a part here.
    pub needed: bool,
}

/// A part (`*.part.ron`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PartDesc {
    pub name: String,
    /// The game's word for what it is.
    pub kind: String,
    /// What else a place may ask for: a size, a make, a pattern of bolts.
    pub fits: Vec<String>,
    /// Kilograms, and where they are.
    pub mass: f32,
    pub centre: [f32; 3],
    /// Drawn where the part is; nothing without one.
    pub prefab: String,
    pub places: Vec<PlaceDesc>,
    pub values: BTreeMap<String, Change>,
    pub curves: BTreeMap<String, CurveChange>,
    /// Files of the game's by name: `front.tyre`, `rear.tyre` and the like are the vehicle's tyres.
    pub files: BTreeMap<String, String>,
    /// The numbers and curves that may be tuned with it on, and between what.
    pub tunes: BTreeMap<String, [f32; 2]>,
    pub wear: Option<WearDesc>,
}

/// A part that is on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct FittedDesc {
    /// The places it is under, from the first part's, with `/` between: `engine/turbo`. The first
    /// part's own is empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub place: String,
    /// A `*.part.ron`, relative to the asset directory.
    pub part: String,
    /// From 0, new, to 1, and whether it has failed.
    #[serde(skip_serializing_if = "is_default")]
    #[reflect(range(0.0, 1.0), step = 0.01)]
    pub wear: f32,
    #[serde(skip_serializing_if = "is_default")]
    pub failed: bool,
}

/// A number somebody tuned.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct TuneDesc {
    pub name: String,
    pub value: f32,
}

/// A curve somebody tuned.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct TuneCurveDesc {
    pub name: String,
    pub points: Vec<[f32; 2]>,
}

/// An `assembly` entity section, and a `*.assembly.ron`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct AssemblyDesc {
    /// In a scene: the `*.assembly.ron` that says the rest, where there are no `parts` here.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub file: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<FittedDesc>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tuning: Vec<TuneDesc>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub curves: Vec<TuneCurveDesc>,
}

/// The limits a game sets on what is built (`*.limits.ron`). What is empty allows anything.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LimitsDesc {
    /// Kinds of part it must have.
    pub needs: Vec<String>,
    /// The only kinds it may have.
    pub kinds: Vec<String>,
    /// The only parts it may have, and those it may not: files, or folders ending with `/`.
    pub parts: Vec<String>,
    pub not: Vec<String>,
    /// How many of a kind, at most.
    pub most: BTreeMap<String, u32>,
    /// Least and most of its numbers, `mass` and `engine.peak_power` among them.
    pub values: BTreeMap<String, [f32; 2]>,
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// A file of this kind, and what it is that is wrong with one.
pub trait AssemblyFile: DeserializeOwned {
    fn problem(&self) -> Option<String>;

    fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        let wrong = |message: String| SceneError::Parse {
            path: path.into(),
            message,
        };
        let file: Self = ron::from_str(text).map_err(|e| wrong(e.to_string()))?;
        match file.problem() {
            Some(problem) => Err(wrong(problem)),
            None => Ok(file),
        }
    }

    fn load_file(path: &Path) -> Result<Self, SceneError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| SceneError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }
}

/// Whether a curve is one: numbers, with rising x.
pub fn is_curve(points: &[[f32; 2]]) -> bool {
    !points.is_empty()
        && points.len() <= 256
        && points.iter().flatten().all(|v| v.is_finite())
        && points.windows(2).all(|pair| pair[0][0] < pair[1][0])
}

impl Change {
    fn is_sound(self) -> bool {
        let (Self::Set(v) | Self::Add(v) | Self::Times(v)) = self;
        v.is_finite()
    }
}

impl PartDesc {
    /// The game's files it names.
    pub fn references(&self) -> Vec<&str> {
        (self.files.values().chain([&self.prefab]))
            .filter(|file| !file.is_empty())
            .map(String::as_str)
            .collect()
    }
}

impl AssemblyDesc {
    /// The game's files it names.
    pub fn references(&self) -> Vec<&str> {
        (self.parts.iter().map(|part| &part.part).chain([&self.file]))
            .filter(|file| !file.is_empty())
            .map(String::as_str)
            .collect()
    }
}

impl LimitsDesc {
    /// The game's files it names; it names folders too, which are left out.
    pub fn references(&self) -> Vec<&str> {
        (self.parts.iter().chain(&self.not))
            .filter(|file| !file.ends_with('/'))
            .map(String::as_str)
            .collect()
    }
}

impl AssemblyFile for PartDesc {
    fn problem(&self) -> Option<String> {
        let numbers = (self.centre.iter().chain([&self.mass])).chain(
            self.places
                .iter()
                .flat_map(|p| p.at.iter().chain(&p.rotation)),
        );
        if !numbers.into_iter().all(|v| v.is_finite()) || self.mass < 0.0 {
            return Some("its mass, its centre and its places must be numbers".into());
        }
        for (i, place) in self.places.iter().enumerate() {
            if place.name.is_empty() || place.name.contains('/') {
                return Some(format!("place {i} needs a name without `/`"));
            }
            if self.places[..i].iter().any(|p| p.name == place.name) {
                return Some(format!("two places are called `{}`", place.name));
            }
        }
        let wear = self.wear.iter();
        let changes = wear.clone().flat_map(|w| w.worn.iter().chain(&w.failed));
        if let Some((name, _)) =
            (self.values.iter().chain(changes)).find(|(_, change)| !change.is_sound())
        {
            return Some(format!("`{name}` is no number"));
        }
        if let Some((name, _)) = self.curves.iter().find(|(_, c)| !is_curve(c.points())) {
            return Some(format!("the curve `{name}` needs points with rising x"));
        }
        let bounds = |b: &[f32; 2]| b.iter().all(|v| v.is_finite()) && b[0] <= b[1];
        if let Some((name, _)) = self.tunes.iter().find(|(_, b)| !bounds(b)) {
            return Some(format!("`{name}` is tuned between a least and a most"));
        }
        for w in wear {
            let all = [w.life, w.heat, w.knock, w.over_rev, w.fails_at];
            if !all.iter().all(|v| v.is_finite() && *v >= 0.0) || w.life <= 0.0 {
                return Some("its `life` must be over 0, and the rest of `wear` not below".into());
            }
        }
        None
    }
}

impl AssemblyFile for AssemblyDesc {
    fn problem(&self) -> Option<String> {
        if self.parts.len() > MAX_PARTS {
            return Some(format!("it has more than {MAX_PARTS} parts"));
        }
        if let Some(part) = self.parts.iter().find(|p| !p.wear.is_finite()) {
            return Some(format!("the wear of `{}` is no number", part.place));
        }
        for (i, part) in self.parts.iter().enumerate() {
            if self.parts[..i].iter().any(|p| p.place == part.place) {
                return Some(format!("two parts are at `{}`", part.place));
            }
            if part.place.split('/').count() > MAX_DEPTH {
                return Some(format!("`{}` is too deep", part.place));
            }
        }
        if let Some(tune) = self.tuning.iter().find(|t| !t.value.is_finite()) {
            return Some(format!("`{}` is tuned to no number", tune.name));
        }
        (self.curves.iter().find(|c| !is_curve(&c.points)))
            .map(|c| format!("the curve `{}` needs points with rising x", c.name))
    }
}

impl AssemblyFile for LimitsDesc {
    fn problem(&self) -> Option<String> {
        (self
            .values
            .iter()
            .find(|(_, b)| !b.iter().all(|v| !v.is_nan()) || b[0] > b[1]))
        .map(|(name, _)| format!("`{name}` needs a least and a most"))
    }
}
