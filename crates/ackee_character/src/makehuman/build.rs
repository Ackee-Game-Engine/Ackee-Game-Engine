//! What MakeHuman's files add up to: a [`HumanBase`] and the
//! [`HumanPack`](crate::HumanPack) around it.
//!
//! # The figure the sliders move away from
//!
//! MakeHuman's macro system is not a set of independent shapes. Gender, age, muscle, weight,
//! height and proportions each interpolate between *named corner targets*, and the corners are
//! the product of every factor at once: setting the weight slider picks
//! `universal-female-young-averagemuscle-maxweight` and its five neighbours, not a "heavier"
//! shape that could be added to anything. A creator whose sliders are morph targets — which is
//! what this one is, and what a glTF can carry — cannot hold that.
//!
//! So the base is baked at one setting of the macros, the **neutral figure** (every factor at
//! a half, the three ethnicities at a third each, which is MakeHuman's own default human), and
//! each macro slider's target is the whole figure at that slider's corner *minus* the neutral
//! figure. At one slider the result is exact. At two it is the sum of two differences where
//! MakeHuman would have evaluated the corner of both, which is a smaller shape than the true
//! one by however much the two interact — a heavy, muscular figure comes out a little less of
//! each than MakeHuman would draw. That is the documented liberty, and it is the price of a
//! base that opens in any glTF viewer with its sliders as shape keys.
//!
//! The face sliders have no such problem: MakeHuman's detail targets *are* additive
//! displacement fields, applied at a weight, which is exactly what a morph target is. Those go
//! across unchanged.
//!
//! # Up, forward, and how big
//!
//! hm08 is Y-up in decimetres and faces +Z; this engine is Y-up in metres and its figures face
//! -Z. So every point and every delta is turned half a revolution about Y and scaled by a
//! tenth: `(x, y, z)` becomes `(-x / 10, y / 10, -z / 10)`. That is a rotation, so it keeps the
//! handedness and the triangle winding, and it puts MakeHuman's left — which is +X in the file
//! — on -X, where this engine's left is.
//!
//! The figure is then lifted so that its lowest vertex is on the ground.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ackee_asset::animation::Skeleton;
use ackee_asset::face::ARKIT_SHAPES;
use ackee_asset::{ImageData, MaterialData, MeshData, ModelData, MorphTarget, Primitive};

use super::obj::ObjFile;
use super::proxy::Mhclo;
use super::rig::{RigFile, VertexGroups, WeightsFile};
use super::{MakeHumanError, material, obj, proxy, rig, target};
use crate::arkit::ArkitTable;
use glam::Vec3;

use crate::base::{HumanBase, PartMaterial};
use crate::outfit::Outfit;

/// MakeHuman's decimetres, turned half a revolution about Y into this engine's metres.
fn convert(p: [f32; 3]) -> [f32; 3] {
    [-p[0] * 0.1, p[1] * 0.1, -p[2] * 0.1]
}

/// The drawn group of hm08. Everything else is helper shells and joint cubes.
const BODY: &str = "body";
/// The eight-vertex cube at the jaw, which is where the head stops.
const JAW_JOINT: &str = "joint-jaw";

// ----- The macros ---------------------------------------------------------------------------

/// One factor's parts, as `macrodetails/macro.json` lists them: the range, the corner below it
/// and the corner above. An empty corner is a part of the range that adds no target at all,
/// which is how height and proportions do nothing in the middle.
type Parts = &'static [(f32, f32, &'static str, &'static str)];

const GENDER: Parts = &[(-0.01, 1.01, "female", "male")];
const AGE: Parts = &[
    (-0.01, 0.1874998, "baby", "child"),
    (0.1874999, 0.49998, "child", "young"),
    (0.49999, 1.01, "young", "old"),
];
const MUSCLE: Parts = &[
    (-0.01, 0.49998, "minmuscle", "averagemuscle"),
    (0.49999, 1.01, "averagemuscle", "maxmuscle"),
];
const WEIGHT: Parts = &[
    (-0.01, 0.49998, "minweight", "averageweight"),
    (0.49999, 1.01, "averageweight", "maxweight"),
];
const HEIGHT: Parts = &[
    (-0.01, 0.49, "minheight", ""),
    (0.51, 1.01, "", "maxheight"),
];
const PROPORTIONS: Parts = &[
    (-0.01, 0.4999, "uncommonproportions", ""),
    (0.50, 1.01, "", "idealproportions"),
];

/// The corners a factor's value falls between, and how much of each. A value in a gap between
/// two parts — which is where height and proportions sit at a half — belongs to neither and
/// comes back empty.
fn corners(parts: Parts, value: f32) -> Vec<(&'static str, f32)> {
    let mut out = Vec::new();
    for (lowest, highest, low, high) in parts {
        if value < *lowest || value > *highest {
            continue;
        }
        let span = highest - lowest;
        let t = if span > 1.0e-9 {
            ((value - lowest) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        for (name, weight) in [(*low, 1.0 - t), (*high, t)] {
            if !name.is_empty() && weight > 1.0e-6 {
                out.push((name, weight));
            }
        }
        break;
    }
    out
}

/// A setting of MakeHuman's macro sliders. Every factor runs 0 to 1; the three ethnicities are
/// a simplex and are normalised before they are used.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Macros {
    pub gender: f32,
    pub age: f32,
    pub muscle: f32,
    pub weight: f32,
    pub height: f32,
    pub proportions: f32,
    pub african: f32,
    pub asian: f32,
    pub caucasian: f32,
}

impl Default for Macros {
    /// MakeHuman's own default human: every factor at a half and the three ethnicities at a
    /// third each. This is the figure the base is baked at and the figure every slider is a
    /// difference from.
    fn default() -> Self {
        let third = 1.0 / 3.0;
        Self {
            gender: 0.5,
            age: 0.5,
            muscle: 0.5,
            weight: 0.5,
            height: 0.5,
            proportions: 0.5,
            african: third,
            asian: third,
            caucasian: third,
        }
    }
}

impl Macros {
    /// Every target file this setting asks for, with the weight it asks for it at, in a fixed
    /// order so that two evaluations add their floats up the same way.
    fn targets(&self) -> Vec<(String, f32)> {
        let gender = corners(GENDER, self.gender);
        let age = corners(AGE, self.age);
        let muscle = corners(MUSCLE, self.muscle);
        let weight = corners(WEIGHT, self.weight);
        let total = (self.african + self.asian + self.caucasian).max(1.0e-6);
        let race = [
            ("african", self.african / total),
            ("asian", self.asian / total),
            ("caucasian", self.caucasian / total),
        ];

        let mut out: Vec<(String, f32)> = Vec::new();
        let mut push = |file: String, weight: f32| {
            if weight > 1.0e-5 {
                out.push((file, weight));
            }
        };
        // `racegenderage`: the ethnic shape, which is the one the face lives in.
        for (r, rw) in race {
            for (g, gw) in &gender {
                for (a, aw) in &age {
                    push(format!("macrodetails/{r}-{g}-{a}.target.gz"), rw * gw * aw);
                }
            }
        }
        // `genderagemuscleweight`, and then height and proportions on top of the same corner.
        for (g, gw) in &gender {
            for (a, aw) in &age {
                for (m, mw) in &muscle {
                    for (w, ww) in &weight {
                        let stem = format!("{g}-{a}-{m}-{w}");
                        push(
                            format!("macrodetails/universal-{stem}.target.gz"),
                            gw * aw * mw * ww,
                        );
                        for (h, hw) in corners(HEIGHT, self.height) {
                            push(
                                format!("macrodetails/height/{stem}-{h}.target.gz"),
                                gw * aw * mw * ww * hw,
                            );
                        }
                        for (p, pw) in corners(PROPORTIONS, self.proportions) {
                            push(
                                format!("macrodetails/proportions/{stem}-{p}.target.gz"),
                                gw * aw * mw * ww * pw,
                            );
                        }
                    }
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}

/// What a slider's corner is made of.
enum Shape {
    /// The whole figure at another setting of the macros, less the neutral figure.
    Macro(Macros),
    /// Detail targets, added at their weights. These are what MakeHuman calls modifiers and
    /// they are already displacement fields, so they carry straight across.
    Detail(&'static [(&'static str, f32)]),
}

/// Every slider of the pack, in the order the editor lists them, and what each corner is.
///
/// The first three and the two the MakeHuman base adds are macros; the rest are MakeHuman's own
/// detail targets, which is why every one of them has a real shape in both directions rather
/// than one shape applied backwards.
fn shape(slider: &str, negative: bool) -> Option<Shape> {
    let mut macros = Macros::default();
    let detail = |targets: &'static [(&'static str, f32)]| Some(Shape::Detail(targets));
    match (slider, negative) {
        ("height", _) => {
            macros.height = if negative { 0.0 } else { 1.0 };
            Some(Shape::Macro(macros))
        }
        ("weight", _) => {
            macros.weight = if negative { 0.0 } else { 1.0 };
            Some(Shape::Macro(macros))
        }
        ("muscle", _) => {
            macros.muscle = if negative { 0.0 } else { 1.0 };
            Some(Shape::Macro(macros))
        }
        ("gender", _) => {
            macros.gender = if negative { 0.0 } else { 1.0 };
            Some(Shape::Macro(macros))
        }
        // Not the whole range: a creator's age slider that reaches a baby at one end is a
        // slider nobody can use, so the corners are a child and an old adult.
        ("age", _) => {
            macros.age = if negative { 0.1875 } else { 1.0 };
            Some(Shape::Macro(macros))
        }
        ("shoulderWidth", false) => detail(&[("torso/measure-shoulder-dist-incr", 1.0)]),
        ("shoulderWidth", true) => detail(&[("torso/measure-shoulder-dist-decr", 1.0)]),
        ("hipWidth", false) => detail(&[
            ("hip/hip-scale-horiz-incr", 1.0),
            ("torso/measure-hips-circ-incr", 0.5),
        ]),
        ("hipWidth", true) => detail(&[
            ("hip/hip-scale-horiz-decr", 1.0),
            ("torso/measure-hips-circ-decr", 0.5),
        ]),
        ("legLength", false) => detail(&[
            ("legs/upperlegs-height-incr", 1.0),
            ("legs/lowerlegs-height-incr", 1.0),
        ]),
        ("legLength", true) => detail(&[
            ("legs/upperlegs-height-decr", 1.0),
            ("legs/lowerlegs-height-decr", 1.0),
        ]),
        ("headSize", false) => detail(&[
            ("head/head-scale-vert-incr", 1.0),
            ("head/head-scale-horiz-incr", 1.0),
            ("head/head-scale-depth-incr", 1.0),
        ]),
        ("headSize", true) => detail(&[
            ("head/head-scale-vert-decr", 1.0),
            ("head/head-scale-horiz-decr", 1.0),
            ("head/head-scale-depth-decr", 1.0),
        ]),
        ("jawWidth", false) => {
            detail(&[("chin/chin-width-incr", 1.0), ("chin/chin-bones-incr", 0.6)])
        }
        ("jawWidth", true) => {
            detail(&[("chin/chin-width-decr", 1.0), ("chin/chin-bones-decr", 0.6)])
        }
        ("chinLength", false) => detail(&[("chin/chin-height-incr", 1.0)]),
        ("chinLength", true) => detail(&[("chin/chin-height-decr", 1.0)]),
        ("noseLength", false) => detail(&[("nose/nose-scale-vert-incr", 1.0)]),
        ("noseLength", true) => detail(&[("nose/nose-scale-vert-decr", 1.0)]),
        ("noseWidth", false) => detail(&[
            ("nose/nose-scale-horiz-incr", 1.0),
            ("nose/nose-nostrils-width-incr", 0.5),
        ]),
        ("noseWidth", true) => detail(&[
            ("nose/nose-scale-horiz-decr", 1.0),
            ("nose/nose-nostrils-width-decr", 0.5),
        ]),
        ("eyeSize", false) => detail(&[
            ("eyes/l-eye-scale-incr", 1.0),
            ("eyes/r-eye-scale-incr", 1.0),
        ]),
        ("eyeSize", true) => detail(&[
            ("eyes/l-eye-scale-decr", 1.0),
            ("eyes/r-eye-scale-decr", 1.0),
        ]),
        ("eyeSpacing", false) => {
            detail(&[("eyes/l-eye-trans-out", 1.0), ("eyes/r-eye-trans-out", 1.0)])
        }
        ("eyeSpacing", true) => {
            detail(&[("eyes/l-eye-trans-in", 1.0), ("eyes/r-eye-trans-in", 1.0)])
        }
        ("lipFullness", false) => detail(&[
            ("mouth/mouth-upperlip-volume-incr", 1.0),
            ("mouth/mouth-lowerlip-volume-incr", 1.0),
        ]),
        ("lipFullness", true) => detail(&[
            ("mouth/mouth-upperlip-volume-decr", 1.0),
            ("mouth/mouth-lowerlip-volume-decr", 1.0),
        ]),
        ("cheekbones", false) => detail(&[
            ("cheek/l-cheek-bones-incr", 1.0),
            ("cheek/r-cheek-bones-incr", 1.0),
        ]),
        ("cheekbones", true) => detail(&[
            ("cheek/l-cheek-bones-decr", 1.0),
            ("cheek/r-cheek-bones-decr", 1.0),
        ]),
        ("browHeight", false) => detail(&[("eyebrows/eyebrows-trans-up", 1.0)]),
        ("browHeight", true) => detail(&[("eyebrows/eyebrows-trans-down", 1.0)]),
        _ => None,
    }
}

/// The sliders the MakeHuman base carries, in the order the editor lists them.
pub const SLIDERS: [&str; 18] = [
    "gender",
    "age",
    "height",
    "weight",
    "muscle",
    "shoulderWidth",
    "hipWidth",
    "legLength",
    "headSize",
    "jawWidth",
    "chinLength",
    "noseLength",
    "noseWidth",
    "eyeSize",
    "eyeSpacing",
    "lipFullness",
    "cheekbones",
    "browHeight",
];

/// The eight ARKit shapes the base deliberately leaves empty.
///
/// MakeHuman's face-unit pack has all fifty-two, the four `eyeLook*` pairs included — but those
/// four turn the eyeball's geometry, and this engine turns the eye *joints* for a gaze. Keeping
/// both would turn the eye twice. The names still exist on the model, as the format requires;
/// they simply move nothing. `tongueOut` is not among them any more: the base has a tongue.
pub const EMPTY_SHAPES: [&str; 8] = [
    "eyeLookDownLeft",
    "eyeLookDownRight",
    "eyeLookInLeft",
    "eyeLookInRight",
    "eyeLookOutLeft",
    "eyeLookOutRight",
    "eyeLookUpLeft",
    "eyeLookUpRight",
];

// ----- The parts ----------------------------------------------------------------------------

/// A part fitted onto the base through a `.mhclo`.
struct PartSpec {
    /// The glTF primitive's name.
    primitive: &'static str,
    /// The glTF material's name, which is also what a `*.character.ron` keys its material on.
    material: &'static str,
    /// Relative to the library's root.
    mhclo: &'static str,
    kind: PartKind,
}

#[derive(Clone, Copy, PartialEq)]
enum PartKind {
    Eyes,
    Teeth,
    Tongue,
    /// An alpha-masked card sheet: brows and lashes.
    Card,
}

const PARTS: [PartSpec; 5] = [
    PartSpec {
        primitive: "Eyes",
        material: "Eyes",
        mhclo: "makehuman_system_assets_cc0/eyes/high-poly/high-poly.mhclo",
        kind: PartKind::Eyes,
    },
    PartSpec {
        primitive: "Teeth",
        material: "Teeth",
        mhclo: "makehuman_system_assets_cc0/teeth/teeth_base/teeth_base.mhclo",
        kind: PartKind::Teeth,
    },
    PartSpec {
        primitive: "Tongue",
        material: "Tongue",
        mhclo: "makehuman_system_assets_cc0/tongue/tongue01/tongue01.mhclo",
        kind: PartKind::Tongue,
    },
    PartSpec {
        primitive: "Brows",
        material: "Brows",
        mhclo: "makehuman_system_assets_cc0/eyebrows/eyebrow010/eyebrow010.mhclo",
        kind: PartKind::Card,
    },
    PartSpec {
        primitive: "Lashes",
        material: "Lashes",
        mhclo: "makehuman_system_assets_cc0/eyelashes/eyelashes01/eyelashes01.mhclo",
        kind: PartKind::Card,
    },
];

// ----- The library --------------------------------------------------------------------------

/// A directory somebody has unpacked MakeHuman's CC0 packs into.
#[derive(Debug)]
pub struct Library {
    root: PathBuf,
    /// The part of an eye painting the eyeball actually uses, found while the base was built.
    /// The pack crops every eye map to it, so that the map an eye material names is an eye and
    /// nothing else.
    eye_crop: Option<([f32; 2], [f32; 2])>,
    /// Where a target named by the build is looked for, in order: MPFB2's own library first,
    /// then the face-unit pack beside it, which is where the fifty-two ARKit shapes live.
    targets: Vec<PathBuf>,
    /// Every target read so far, by the path the caller named it with.
    cache: BTreeMap<String, target::Deltas>,
}

impl Library {
    /// Opens a library, or says what is missing.
    pub fn at(root: impl AsRef<Path>) -> Result<Self, MakeHumanError> {
        let root = root.as_ref().to_owned();
        let data = root.join("mpfb2/src/mpfb/data");
        let base = data.join("3dobjs/base.obj");
        if !base.is_file() {
            return Err(MakeHumanError::Missing { path: base });
        }
        Ok(Self {
            eye_crop: None,
            targets: vec![data.join("targets"), root.join("faceunits01/targets")],
            root,
            cache: BTreeMap::new(),
        })
    }

    /// Whether a library is unpacked at a path, without saying anything about it.
    pub fn is_at(root: impl AsRef<Path>) -> bool {
        root.as_ref()
            .join("mpfb2/src/mpfb/data/3dobjs/base.obj")
            .is_file()
    }

    fn data(&self, relative: &str) -> PathBuf {
        self.root.join("mpfb2/src/mpfb/data").join(relative)
    }

    /// A target, read once and kept. `file` is relative to the target library and may name a
    /// `.target` or a `.target.gz`; the `.gz` is tried first because that is what MakeHuman's
    /// own library ships.
    fn target(&mut self, file: &str) -> Result<&target::Deltas, MakeHumanError> {
        if !self.cache.contains_key(file) {
            // Gzipped or not, in either root: MakeHuman's own library ships `.target.gz` and
            // the community packs ship `.target`, and neither says which in the file it names.
            let plain = file.strip_suffix(".gz").unwrap_or(file);
            let candidates = [plain.to_owned(), format!("{plain}.gz")];
            let path = self
                .targets
                .iter()
                .flat_map(|root| candidates.iter().map(|name| root.join(name)))
                .find(|path| path.is_file())
                .unwrap_or_else(|| self.targets[0].join(file));
            let deltas = target::read(&path)?;
            self.cache.insert(file.to_owned(), deltas);
        }
        Ok(&self.cache[file])
    }

    /// The deltas a list of target files and weights adds up to, over the whole base mesh.
    fn sum(
        &mut self,
        files: &[(String, f32)],
        vertices: usize,
    ) -> Result<Vec<[f32; 3]>, MakeHumanError> {
        let mut field = vec![[0.0f32; 3]; vertices];
        for (file, weight) in files {
            let deltas = self.target(file)?.clone();
            target::accumulate(&deltas, *weight, &mut field);
        }
        Ok(field)
    }
}

/// The figure the base is built on: the whole hm08 mesh at one setting of the macros, in
/// MakeHuman's own units, plus everything needed to read a part or a bone off it.
#[derive(Debug)]
pub struct Figure {
    pub obj: ObjFile,
    pub groups: VertexGroups,
    pub rig: RigFile,
    pub weights: WeightsFile,
    /// All 19,158 vertices, macro-neutral, still in MakeHuman's decimetres.
    pub neutral: Vec<[f32; 3]>,
    /// How far the converted figure rises to stand on the ground, in metres. Everything fitted
    /// to it — a part, a garment, a groom's scalp — is lifted by the same amount, or it would
    /// be left standing where MakeHuman's origin was.
    pub lift: f32,
}

impl Library {
    /// Reads the mesh, the metadata and the rig, and morphs the mesh to the neutral figure.
    pub fn figure(&mut self) -> Result<Figure, MakeHumanError> {
        let obj = obj::parse(&super::read_to_string(&self.data("3dobjs/base.obj"))?)?;
        let groups_path = self.data("mesh_metadata/basemesh_vertex_groups.json");
        let groups = rig::parse_groups(&super::read_to_string(&groups_path)?, &groups_path)?;
        let rig_path = self.data("rigs/standard/rig.default.json");
        let rig = rig::parse_rig(&super::read_to_string(&rig_path)?, &rig_path)?;
        let weights_path = self.data("rigs/standard/weights.default.json");
        let weights = rig::parse_weights(&super::read_to_string(&weights_path)?, &weights_path)?;

        let count = obj.positions.len();
        let deltas = self.sum(&Macros::default().targets(), count)?;
        let neutral: Vec<[f32; 3]> = obj
            .positions
            .iter()
            .zip(&deltas)
            .map(|(p, d)| [p[0] + d[0], p[1] + d[1], p[2] + d[2]])
            .collect();
        // The ground is under the drawn body's lowest vertex, not under a helper shell's: the
        // tights helper reaches below the soles.
        let lift = -groups
            .get(BODY)
            .into_iter()
            .flatten()
            .filter_map(|vertex| neutral.get(*vertex as usize))
            .map(|p| convert(*p)[1])
            .fold(f32::MAX, f32::min)
            .min(0.0);
        Ok(Figure {
            obj,
            groups,
            rig,
            weights,
            neutral,
            lift,
        })
    }
}

/// The body's drawn mesh, and which base vertex each of its vertices came from.
///
/// hm08's face is a texture chart of its own, so a corner is split on its texture coordinate as
/// well as on its vertex: welding the two would pull the cheek's texture across the seam and
/// smear it over the ear. The map back to the base vertex is what carries the morph targets and
/// the skin weights over the split.
fn body_mesh(obj: &ObjFile) -> (MeshData, Vec<u32>) {
    let mut lookup: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    let mut source: Vec<u32> = Vec::new();
    let mut uvs: Vec<[f32; 2]> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    for face in obj.group_faces(BODY) {
        let corners: Vec<u32> = face
            .iter()
            .map(|(vertex, uv)| {
                let key = (*vertex, uv.unwrap_or(u32::MAX));
                *lookup.entry(key).or_insert_with(|| {
                    let index = source.len() as u32;
                    source.push(*vertex);
                    uvs.push(
                        uv.and_then(|uv| obj.texture.get(uv as usize).copied())
                            .unwrap_or([0.0, 0.0]),
                    );
                    index
                })
            })
            .collect();
        // A fan, which is right for the convex quads hm08 is made of.
        for corner in 1..corners.len() - 1 {
            indices.extend_from_slice(&[corners[0], corners[corner], corners[corner + 1]]);
        }
    }
    let mesh = MeshData {
        positions: vec![[0.0; 3]; source.len()],
        uvs,
        indices,
        ..Default::default()
    };
    (mesh, source)
}

/// A part's own mesh, from its OBJ. A part's OBJ is written in whatever pose the author left
/// it in; only its topology and its texture coordinates are used, and the positions come from
/// the `.mhclo`.
fn part_mesh(file: &ObjFile, ties: usize) -> (MeshData, Vec<u32>) {
    let mut lookup: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    let mut source: Vec<u32> = Vec::new();
    let mut uvs: Vec<[f32; 2]> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    for face in &file.faces {
        let corners: Vec<u32> = face
            .iter()
            .map(|(vertex, uv)| {
                let key = (*vertex, uv.unwrap_or(u32::MAX));
                *lookup.entry(key).or_insert_with(|| {
                    let index = source.len() as u32;
                    source.push(*vertex);
                    uvs.push(
                        uv.and_then(|uv| file.texture.get(uv as usize).copied())
                            .unwrap_or([0.0, 0.0]),
                    );
                    index
                })
            })
            .collect();
        // A face the proxy has no tie for cannot be placed, so it is dropped -- by the *base*
        // vertex it names, not by the index it ended up with here, which counts split corners
        // and is a different number entirely.
        if face.iter().any(|(vertex, _)| *vertex as usize >= ties) {
            continue;
        }
        for corner in 1..corners.len() - 1 {
            indices.extend_from_slice(&[corners[0], corners[corner], corners[corner + 1]]);
        }
    }
    let mesh = MeshData {
        positions: vec![[0.0; 3]; source.len()],
        uvs,
        indices,
        ..Default::default()
    };
    (mesh, source)
}

/// Picks the vertices a mesh names out of a field indexed by base vertex.
fn gather(source: &[u32], from: &[[f32; 3]]) -> Vec<[f32; 3]> {
    source
        .iter()
        .map(|vertex| from.get(*vertex as usize).copied().unwrap_or([0.0; 3]))
        .collect()
}

/// MakeHuman's units turned into the engine's, and the figure stood on the ground.
fn to_world(points: &[[f32; 3]], lift: f32) -> Vec<[f32; 3]> {
    points
        .iter()
        .map(|p| {
            let p = convert(*p);
            [p[0], p[1] + lift, p[2]]
        })
        .collect()
}

/// The same, for a displacement: a delta is turned but not lifted.
fn to_world_delta(points: &[[f32; 3]]) -> Vec<[f32; 3]> {
    points.iter().map(|p| convert(*p)).collect()
}

/// Merges the influences of the base vertices a part's vertex is tied to.
fn part_influences(
    mhclo: &Mhclo,
    source: &[u32],
    base: &[Vec<(u16, f32)>],
) -> Vec<Vec<(u16, f32)>> {
    source
        .iter()
        .map(|vertex| {
            let mut merged: Vec<(u16, f32)> = Vec::new();
            let mut add =
                |joint: u16, weight: f32| match merged.iter_mut().find(|(j, _)| *j == joint) {
                    Some(entry) => entry.1 += weight,
                    None => merged.push((joint, weight)),
                };
            match mhclo.ties.get(*vertex as usize) {
                Some(proxy::Tie::Pinned { vertex }) => {
                    for (joint, weight) in base.get(*vertex as usize).into_iter().flatten() {
                        add(*joint, *weight);
                    }
                }
                Some(proxy::Tie::Woven {
                    vertices, weights, ..
                }) => {
                    for (corner, share) in vertices.iter().zip(weights) {
                        for (joint, weight) in base.get(*corner as usize).into_iter().flatten() {
                            add(*joint, *weight * *share);
                        }
                    }
                }
                None => {}
            }
            merged.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            merged.truncate(crate::proxy::MAX_INFLUENCES);
            let total: f32 = merged.iter().map(|(_, weight)| *weight).sum();
            if total > 0.0 {
                for entry in &mut merged {
                    entry.1 /= total;
                }
            }
            merged
        })
        .collect()
}

/// Writes a mesh's two sets of four influences.
fn dress_skin(mesh: &mut MeshData, rows: &[Vec<(u16, f32)>]) {
    let eight = rows.iter().any(|row| row.len() > 4);
    mesh.joints.clear();
    mesh.weights.clear();
    mesh.joints1.clear();
    mesh.weights1.clear();
    for row in rows {
        let (mut joints, mut weights) = ([0u16; 4], [0.0f32; 4]);
        let (mut joints1, mut weights1) = ([0u16; 4], [0.0f32; 4]);
        rig::write_influences(row, &mut joints, &mut weights, &mut joints1, &mut weights1);
        mesh.joints.push(joints);
        mesh.weights.push(weights);
        if eight {
            mesh.joints1.push(joints1);
            mesh.weights1.push(weights1);
        }
    }
}

/// One image, decoded and shrunk to at most `most` across.
fn image(path: &Path, most: u32) -> Result<ImageData, MakeHumanError> {
    Ok(shrink(&read_image(path)?, most))
}

fn read_image(path: &Path) -> Result<ImageData, MakeHumanError> {
    ackee_asset::load_image(path).map_err(|error| MakeHumanError::Io {
        path: path.to_owned(),
        message: error.to_string(),
    })
}

/// An image halved until it is at most `most` across, by averaging each block of texels.
///
/// Halving rather than resampling to an arbitrary size keeps this a plain integer average, which
/// is what makes it give the same bytes on every machine.
pub fn shrink(image: &ImageData, most: u32) -> ImageData {
    let mut factor = 1u32;
    while image.width / factor > most || image.height / factor > most {
        factor *= 2;
    }
    if factor == 1 {
        return image.clone();
    }
    let width = (image.width / factor).max(1);
    let height = (image.height / factor).max(1);
    let mut rgba8 = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let mut total = [0u32; 4];
            let mut count = 0u32;
            for dy in 0..factor {
                for dx in 0..factor {
                    let (sx, sy) = (x * factor + dx, y * factor + dy);
                    if sx >= image.width || sy >= image.height {
                        continue;
                    }
                    let pixel = image.pixel(sx, sy);
                    for channel in 0..4 {
                        total[channel] += u32::from(pixel[channel]);
                    }
                    count += 1;
                }
            }
            let count = count.max(1);
            for value in total {
                rgba8.push((value / count) as u8);
            }
        }
    }
    ImageData {
        width,
        height,
        rgba8,
    }
}

// ----- The base -----------------------------------------------------------------------------

/// A part, read and placed.
struct Part {
    spec: &'static PartSpec,
    mhclo: Mhclo,
    mesh: MeshData,
    /// Which vertex of the `.mhclo` each of the mesh's vertices came from.
    source: Vec<u32>,
    image: Option<ImageData>,
    credits: Vec<String>,
}

/// How big a part's own texture is kept. Brows and lashes are alpha sheets a few centimetres
/// across on screen, and half a megapixel of one is already more than a portrait lens resolves.
const PART_MAP: u32 = 1024;

/// Where a sheet of hair cards stops being hair. See [`PartKind::Card`]'s arm of `assemble`.
const CARD_CUTOFF: f32 = 0.06;

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

impl Library {
    /// Reads every part of the base.
    fn parts(&self) -> Result<Vec<Part>, MakeHumanError> {
        let mut parts = Vec::new();
        for spec in &PARTS {
            let path = self.root.join(spec.mhclo);
            let key = path.display().to_string();
            let mhclo = proxy::parse(&super::read_to_string(&path)?, &key)?;
            let directory = path.parent().unwrap_or(&self.root).to_owned();
            let file = obj::parse(&super::read_to_string(&directory.join(&mhclo.obj_file))?)?;
            let (mesh, source) = part_mesh(&file, mhclo.ties.len());
            let mut image = None;
            let mut credits = Vec::new();
            if let Some(relative) = &mhclo.material {
                let mhmat_path = directory.join(relative);
                let mhmat = material::read(&mhmat_path)?;
                credits = mhmat.credits.clone();
                // A card's painting is the one the character wears; an eye's is read only to
                // find where its pupil was painted, and the pack's own eye maps take it from
                // there.
                if matches!(spec.kind, PartKind::Card | PartKind::Eyes)
                    && let Some(texture) = &mhmat.diffuse_texture
                {
                    let folder = mhmat_path.parent().unwrap_or(&directory).to_owned();
                    image = Some(self::image(&folder.join(texture), PART_MAP)?);
                }
            }
            parts.push(Part {
                spec,
                mhclo,
                mesh,
                source,
                image,
                credits,
            });
        }
        Ok(parts)
    }

    /// Builds the base human out of the library.
    pub fn base(&mut self, name: &str) -> Result<HumanBase, MakeHumanError> {
        let figure = self.figure()?;
        self.base_of(&figure, name)
    }

    /// The same, on a figure already read, which is what building the whole pack does.
    pub fn base_of(&mut self, figure: &Figure, name: &str) -> Result<HumanBase, MakeHumanError> {
        let vertices = figure.obj.positions.len();
        let mut parts = self.parts()?;

        let (mut body, body_source) = body_mesh(&figure.obj);
        body.positions = to_world(&gather(&body_source, &figure.neutral), figure.lift);

        let neutral_fits: Vec<Vec<[f32; 3]>> = parts
            .iter()
            .map(|part| part.mhclo.fit(&figure.neutral))
            .collect();
        for (part, fitted) in parts.iter_mut().zip(&neutral_fits) {
            part.mesh.positions = to_world(&gather(&part.source, fitted), figure.lift);
        }
        let mut iris_centre = [0.5, 0.5];
        let mut iris_pupil = crate::skin::PAINTED_PUPIL;
        if let Some(index) = PARTS.iter().position(|part| part.kind == PartKind::Eyes) {
            let part = &mut parts[index];
            let island = eyeball_island(&part.mesh);
            let corneas = close_eyeballs(&mut part.mesh, &mut part.source);
            project_eye_uvs(&mut part.mesh, &corneas);
            // The painting is read to find the eyeball in it and to measure the pupil somebody
            // painted, which is the number the template dilates the iris around. The pack
            // rewrites every eye map into the same chart and the character wears those.
            if let Some(painting) = &part.image {
                let found = painted_iris(painting, island);
                iris_pupil = (found.pupil / found.iris.max(1e-3)).clamp(0.12, 0.60);
            }
            part.image = None;
            iris_centre = crate::figure::IRIS_CENTRE;
            self.eye_crop = Some(island);
        }

        // The skeleton, measured on the figure the base is baked at rather than read out of the
        // file's default positions, so that a shaped body gets a fitted skeleton.
        let world = to_world(&figure.neutral, figure.lift);
        let (skeleton, joint_index) = rig::skeleton(&figure.rig, &world, &figure.groups)?;
        let per_vertex = rig::influences(&figure.weights, &joint_index, vertices);
        dress_skin(&mut body, &gather_rows(&body_source, &per_vertex));
        for part in parts.iter_mut() {
            let rows = part_influences(&part.mhclo, &part.source, &per_vertex);
            dress_skin(&mut part.mesh, &rows);
        }

        // The morph targets: the sliders, then the fifty-two.
        let mut morph_names: Vec<String> = Vec::new();
        let mut targets: Vec<Vec<MorphTarget>> = vec![Vec::new(); parts.len() + 1];
        for slider in SLIDERS {
            let group = crate::sliders::slider(slider).map_or("body", |s| s.group.prefix());
            for negative in [false, true] {
                let Some(shape) = shape(slider, negative) else {
                    continue;
                };
                let field = self.field(&shape, vertices)?;
                let target = format!("{group}.{slider}{}", if negative { '-' } else { '+' });
                morph_names.push(target.clone());
                spread(
                    &target,
                    &field,
                    &figure.neutral,
                    &body_source,
                    &parts,
                    &neutral_fits,
                    &mut targets,
                );
            }
        }
        for shape in ARKIT_SHAPES {
            let mut field = vec![[0.0f32; 3]; vertices];
            if !EMPTY_SHAPES.contains(&shape) {
                let deltas = self.target(&format!("faceunits/{shape}.target"))?.clone();
                target::accumulate(&deltas, 1.0, &mut field);
            }
            morph_names.push(shape.to_owned());
            spread(
                shape,
                &field,
                &figure.neutral,
                &body_source,
                &parts,
                &neutral_fits,
                &mut targets,
            );
        }

        open_the_lids(&mut body, &targets[0]);
        for (part, list) in parts.iter_mut().zip(&targets[1..]) {
            open_the_lids(&mut part.mesh, list);
        }

        crate::surface::smooth_normals(&mut body);
        crate::surface::finish(&mut body);
        for part in &mut parts {
            crate::surface::smooth_normals(&mut part.mesh);
            crate::surface::finish(&mut part.mesh);
        }

        let (head, eyes) = head_points(figure);
        let scalp = crate::hair::Scalp::head(&head, eyes);
        let credits = credits(&parts);
        let (model, part_materials) = assemble(
            body,
            targets,
            parts,
            skeleton,
            morph_names,
            IrisChart {
                centre: iris_centre,
                radius: crate::figure::IRIS_RADIUS[0],
                pupil: iris_pupil,
            },
        );
        let mut base = HumanBase::from_model(name, model).map_err(|error| MakeHumanError::Rig {
            message: error.to_string(),
        })?;
        base.arkit = ArkitTable::identity();
        base.parts = part_materials;
        base.scalp = Some(scalp);
        base.credits = credits;
        Ok(base)
    }

    /// The displacement one corner of one slider asks for, over the whole base mesh.
    fn field(&mut self, shape: &Shape, vertices: usize) -> Result<Vec<[f32; 3]>, MakeHumanError> {
        match shape {
            Shape::Macro(macros) => {
                let corner = self.sum(&macros.targets(), vertices)?;
                let neutral = self.sum(&Macros::default().targets(), vertices)?;
                Ok(corner
                    .iter()
                    .zip(&neutral)
                    .map(|(a, b)| [a[0] - b[0], a[1] - b[1], a[2] - b[2]])
                    .collect())
            }
            Shape::Detail(files) => {
                let named: Vec<(String, f32)> = files
                    .iter()
                    .map(|(file, weight)| (format!("{file}.target.gz"), *weight))
                    .collect();
                self.sum(&named, vertices)
            }
        }
    }
}

/// Picks the influences a mesh's vertices name out of the per-base-vertex table.
fn gather_rows(source: &[u32], rows: &[Vec<(u16, f32)>]) -> Vec<Vec<(u16, f32)>> {
    source
        .iter()
        .map(|vertex| rows.get(*vertex as usize).cloned().unwrap_or_default())
        .collect()
}

/// Turns one displacement of the base mesh into a morph target on the body and on every fitted
/// part.
///
/// A part is refitted to the displaced figure and the difference taken, rather than the
/// displacement being copied onto it. That is what makes a lash follow a blink and a brow follow
/// a brow raise: both are tied to the skin that moved, and the fit is what knows it.
fn spread(
    name: &str,
    field: &[[f32; 3]],
    neutral: &[[f32; 3]],
    body_source: &[u32],
    parts: &[Part],
    neutral_fits: &[Vec<[f32; 3]>],
    into: &mut [Vec<MorphTarget>],
) {
    let body = to_world_delta(&gather(body_source, field));
    into[0].push(MorphTarget::from_dense(name, &body, None, None));
    let moved: Vec<[f32; 3]> = neutral
        .iter()
        .zip(field)
        .map(|(p, d)| [p[0] + d[0], p[1] + d[1], p[2] + d[2]])
        .collect();
    for (index, part) in parts.iter().enumerate() {
        let after = part.mhclo.fit(&moved);
        let before = &neutral_fits[index];
        let deltas: Vec<[f32; 3]> = part
            .source
            .iter()
            .map(|vertex| {
                let slot = *vertex as usize;
                let (a, b) = (
                    after.get(slot).copied().unwrap_or([0.0; 3]),
                    before.get(slot).copied().unwrap_or([0.0; 3]),
                );
                convert([a[0] - b[0], a[1] - b[1], a[2] - b[2]])
            })
            .collect();
        into[index + 1].push(MorphTarget::from_dense(name, &deltas, None, None));
    }
}

/// The part of the eye painting one eyeball uses: the larger of its texture islands.
///
/// MakeHuman's eye sheet holds two painted eyeballs and a small square its two clear corneas
/// share. What a character wears is one eyeball, stretched to fill its own map, because the
/// `Eye` template's iris is one circle in the middle of the map it is given.
fn eyeball_island(mesh: &MeshData) -> ([f32; 2], [f32; 2]) {
    let islands = islands(mesh);
    let count = islands.iter().copied().max().map_or(0, |last| last + 1);
    let mut sizes: Vec<(usize, usize)> = (0..count)
        .map(|island| {
            (
                islands.iter().filter(|which| **which == island).count(),
                island,
            )
        })
        .collect();
    sizes.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let Some((_, largest)) = sizes.first().copied() else {
        return ([0.0, 0.0], [1.0, 1.0]);
    };
    let mut low = [f32::MAX; 2];
    let mut high = [f32::MIN; 2];
    for (vertex, uv) in mesh.uvs.iter().enumerate() {
        if islands[vertex] != largest {
            continue;
        }
        for axis in 0..2 {
            low[axis] = low[axis].min(uv[axis]);
            high[axis] = high[axis].max(uv[axis]);
        }
    }
    (low, high)
}

/// Keeps the two eyeballs of an eye mesh and closes the hole each has in its front.
///
/// MakeHuman's high-poly eye is a sclera shell with a hole where the iris would be and a clear
/// cornea dome plugging it. Drawn as it stands, the dome is opaque and the iris is behind it;
/// drawn without the dome, the hole shows the inside of the back of the eyeball, which is the
/// pale rim of the map -- and either way the character has two boiled eggs where her eyes are.
/// So the domes go, and the hole each leaves is capped with a fan to a point on the sphere the
/// rest of the shell describes. What is left is a closed eyeball with an iris on the front of
/// it, which is what an eye is and what the `Eye` template shades.
fn close_eyeballs(mesh: &mut MeshData, source: &mut Vec<u32>) -> Vec<Cornea> {
    let mut corneas: Vec<Cornea> = Vec::new();
    let islands = islands(mesh);
    let count = islands.iter().copied().max().map_or(0, |last| last + 1);
    let mut sizes: Vec<(usize, usize)> = (0..count)
        .map(|island| {
            (
                islands.iter().filter(|which| **which == island).count(),
                island,
            )
        })
        .collect();
    sizes.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    if sizes.len() < 2 {
        return corneas;
    }
    let keep = [sizes[0].1, sizes[1].1];

    // The shells, without the domes.
    let mut slot: Vec<Option<u32>> = vec![None; mesh.positions.len()];
    let (mut positions, mut uvs, mut kept) = (Vec::new(), Vec::new(), Vec::new());
    for vertex in 0..mesh.positions.len() {
        if !keep.contains(&islands[vertex]) {
            continue;
        }
        slot[vertex] = Some(positions.len() as u32);
        positions.push(mesh.positions[vertex]);
        uvs.push(mesh.uvs[vertex]);
        kept.push(source[vertex]);
    }
    let mut indices: Vec<u32> = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter_map(|triangle| {
            let moved: Vec<u32> = triangle
                .iter()
                .filter_map(|vertex| slot[*vertex as usize])
                .collect();
            (moved.len() == 3).then_some(moved)
        })
        .flatten()
        .collect();

    // The rim of each hole: the directed edges that only one triangle uses.
    let mut once: BTreeMap<(u32, u32), bool> = BTreeMap::new();
    for triangle in indices.as_chunks::<3>().0.iter() {
        for corner in 0..3 {
            let (a, b) = (triangle[corner], triangle[(corner + 1) % 3]);
            let key = (a.min(b), a.max(b));
            *once.entry(key).or_insert(true) = false;
        }
    }
    let mut rim: BTreeMap<u32, u32> = BTreeMap::new();
    for triangle in indices.as_chunks::<3>().0.iter() {
        for corner in 0..3 {
            let (a, b) = (triangle[corner], triangle[(corner + 1) % 3]);
            if once.get(&(a.min(b), a.max(b))) == Some(&true) {
                rim.insert(a, b);
            }
        }
    }
    // Walk each loop from its lowest vertex, so the caps are built in a fixed order.
    let mut walked: BTreeSet<u32> = BTreeSet::new();
    let starts: Vec<u32> = rim.keys().copied().collect();
    for start in starts {
        if walked.contains(&start) {
            continue;
        }
        let mut loop_of: Vec<u32> = Vec::new();
        let mut at = start;
        while walked.insert(at) {
            loop_of.push(at);
            match rim.get(&at) {
                Some(next) => at = *next,
                None => break,
            }
        }
        if loop_of.len() < 3 {
            continue;
        }
        // The apex: the rim's middle, pushed out to the sphere the rim sits on. The eyeball's
        // own centre is the middle of the shell this rim belongs to, and the radius is how far
        // the rim is from it.
        let centre: Vec3 = loop_of
            .iter()
            .map(|vertex| Vec3::from(positions[*vertex as usize]))
            .sum::<Vec3>()
            / loop_of.len() as f32;
        let ball: Vec3 = {
            let mut low = Vec3::splat(f32::MAX);
            let mut high = Vec3::splat(f32::MIN);
            for position in &positions {
                let position = Vec3::from(*position);
                if (position - centre).length() < 0.05 {
                    low = low.min(position);
                    high = high.max(position);
                }
            }
            (low + high) * 0.5
        };
        let radius = loop_of
            .iter()
            .map(|vertex| (Vec3::from(positions[*vertex as usize]) - ball).length())
            .sum::<f32>()
            / loop_of.len() as f32;
        let apex = ball + (centre - ball).normalize_or(Vec3::NEG_Z) * radius;
        // Where this eye looks, which is the one thing about an eyeball that cannot be guessed
        // from its bounding box. The hole the cornea plugged is the pupil, so the plane its rim
        // lies in is square to the optical axis and the rim's own normal *is* that axis --
        // measured rather than assumed, because MakeHuman's eyeballs are not modelled looking
        // straight down -Z and a chart drawn as though they were puts the pupil behind a lid.
        // Newell's method, which needs no vertex to be in general position.
        let mut normal = Vec3::ZERO;
        for corner in 0..loop_of.len() {
            let a = Vec3::from(positions[loop_of[corner] as usize]);
            let b = Vec3::from(positions[loop_of[(corner + 1) % loop_of.len()] as usize]);
            normal += Vec3::new(
                (a.y - b.y) * (a.z + b.z),
                (a.z - b.z) * (a.x + b.x),
                (a.x - b.x) * (a.y + b.y),
            );
        }
        let normal = normal.normalize_or(Vec3::NEG_Z);
        corneas.push(Cornea {
            centre,
            forward: match normal.dot(centre - ball) >= 0.0 {
                true => normal,
                false => -normal,
            },
        });
        let slot = positions.len() as u32;
        positions.push(apex.to_array());
        uvs.push([0.0, 0.0]);
        kept.push(kept[loop_of[0] as usize]);
        for corner in 0..loop_of.len() {
            let a = loop_of[corner];
            let b = loop_of[(corner + 1) % loop_of.len()];
            // The rim runs the way its own triangle does, so the cap faces the other way.
            indices.extend_from_slice(&[b, a, slot]);
        }
    }

    mesh.positions = positions;
    mesh.uvs = uvs;
    mesh.indices = indices;
    *source = kept;
    corneas.sort_by(|a, b| a.centre.x.total_cmp(&b.centre.x));
    corneas
}

/// How far open the base's lids are baked, as a weight on the two `eyeWide` shapes.
///
/// MakeHuman's neutral face has the upper lid sitting **on the pupil**: measured on the eye
/// mesh, the highest point of the eyeball a lid leaves showing is eleven degrees below the
/// optical axis, so the whole of the pupil and the top half of the iris are behind a lid before
/// anything has blinked. What that looks like is a person who is falling asleep, and what it
/// does to the `Eye` template is worse -- the mask the template calls the iris lands on the
/// white, the pupil is never drawn at all, and the eye reads as a boiled egg however good the
/// painting behind it is.
///
/// So the base is baked with the lids part way towards MakeHuman's own `eyeWide` and the shapes
/// are left as they are: every expression is a delta from wherever the neutral is, so a blink
/// still shuts the eye and a raise still raises it. The one thing it costs is that a full blink
/// now travels a little further than the shape was authored to, which nothing can see.
const LIDS_OPEN: f32 = 0.60;

/// Opens the lids of one mesh by [`LIDS_OPEN`] of its own `eyeWide` shapes.
///
/// A primitive with no such shape -- the eyeballs, the teeth, the tongue -- is left alone, which
/// is the point: the lids move and the eye behind them does not.
fn open_the_lids(mesh: &mut MeshData, targets: &[MorphTarget]) {
    for target in targets {
        if target.name != "eyeWideLeft" && target.name != "eyeWideRight" {
            continue;
        }
        for (vertex, delta) in target.indices.iter().zip(&target.positions) {
            let Some(position) = mesh.positions.get_mut(*vertex as usize) else {
                continue;
            };
            for axis in 0..3 {
                position[axis] += delta[axis] * LIDS_OPEN;
            }
        }
    }
}

/// Where one eyeball's cornea was, and so which way that eye looks: the middle of the hole the
/// dome plugged and the normal of the plane its rim lies in.
#[derive(Debug, Clone, Copy)]
struct Cornea {
    centre: Vec3,
    forward: Vec3,
}

/// Gives each eyeball the texture coordinates the `Eye` template expects: the ball **seen face
/// on**, with the pupil in the middle of the chart. [`crate::figure::eye_uv`] is the projection
/// and says why it is that one.
///
/// MakeHuman's own layout cannot be used as it stands, and it is worth writing down why,
/// because the failure is silent and looks like a shading bug. Its high-poly eye is a sclera
/// shell with a **hole** in the front and a clear cornea plugging it, and the iris is painted
/// across that hole: the shell's own texture coordinates never reach the iris, so a template
/// that expects an eyeball with an iris on it finds white, shades white, and leaves the
/// character with two boiled eggs. Drawing the coordinates here instead makes both shells --
/// the sclera and the cornea in front of it -- read an eye map the way the template reads one,
/// and [`remap_eye_chart`] rewrites MakeHuman's painting into that same chart so that what is
/// on it is still the iris somebody painted.
fn project_eye_uvs(mesh: &mut MeshData, corneas: &[Cornea]) {
    for side in [-1.0f32, 1.0] {
        let mut low = Vec3::splat(f32::MAX);
        let mut high = Vec3::splat(f32::MIN);
        for position in mesh
            .positions
            .iter()
            .filter(|position| position[0] * side > 0.0)
        {
            low = low.min(Vec3::from(*position));
            high = high.max(Vec3::from(*position));
        }
        if low.x > high.x {
            continue;
        }
        // The middle of the ball, not the middle of its bounding box: the shell is capped at
        // the front and the cap bulges, so the box leans forward.
        let centre = eyeball_centre(&mesh.positions, side, (low + high) * 0.5);
        // Which way this eye looks. The cornea's rim is the measurement; -Z is only the
        // fallback for a mesh that had no hole to cap, and it is the wrong answer for hm08 by
        // eleven degrees -- which is the whole width of an iris, and is why the pupil used to
        // sit behind the upper lid with the white of the eye where the iris should have been.
        let forward = corneas
            .iter()
            .filter(|cornea| cornea.centre.x * side > 0.0)
            .map(|cornea| cornea.forward)
            .next()
            .unwrap_or(Vec3::NEG_Z);
        // The chart's own frame: the eye looks along -Z of it, +Y is up and +X is to its right.
        let up = (Vec3::Y - forward * forward.dot(Vec3::Y)).normalize_or(Vec3::Y);
        let right = forward.cross(up);
        for (position, uv) in mesh.positions.iter().zip(&mut mesh.uvs) {
            if position[0] * side <= 0.0 {
                continue;
            }
            let direction = (Vec3::from(*position) - centre).normalize_or(forward);
            *uv = crate::figure::eye_uv(Vec3::new(
                direction.dot(right),
                direction.dot(up),
                -direction.dot(forward),
            ));
        }
    }
}

/// The middle of an eyeball, as the point that makes its vertices most nearly a sphere.
///
/// Three rounds of Gauss-Newton from the bounding box's middle, which is plenty: the shell is
/// already a sphere with a lid on it and the start is within a millimetre. It is worth doing at
/// all because the whole eye chart is drawn about this point -- a millimetre out on an eleven
/// millimetre ball is five degrees, and five degrees is the difference between two eyes looking
/// at the lens and two eyes looking past it.
fn eyeball_centre(positions: &[[f32; 3]], side: f32, start: Vec3) -> Vec3 {
    let mut centre = start;
    for _ in 0..3 {
        let mut count = 0.0f32;
        let mut mean_radius = 0.0f32;
        let mut mean_direction = Vec3::ZERO;
        let mut mean_position = Vec3::ZERO;
        for position in positions.iter().filter(|p| p[0] * side > 0.0) {
            let to = Vec3::from(*position) - centre;
            let radius = to.length();
            if radius < 1e-6 {
                continue;
            }
            count += 1.0;
            mean_radius += radius;
            mean_direction += to / radius;
            mean_position += Vec3::from(*position);
        }
        if count < 4.0 {
            return centre;
        }
        mean_radius /= count;
        mean_direction /= count;
        mean_position /= count;
        centre = mean_position - mean_radius * mean_direction;
    }
    centre
}

/// Where the pupil and the rim of the iris are in a painting of an eyeball, in its own pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PaintedIris {
    centre: [f32; 2],
    pupil: f32,
    iris: f32,
}

/// Finds them, so that the chart can be drawn around the iris somebody painted rather than
/// around the middle of the box its texture coordinates happen to fill.
///
/// The old chart trusted that box and it was 0.043 of the sheet out in `v`, which is eight
/// degrees of eyeball -- enough that the mask the template calls the iris sat off the iris. The
/// pupil is the one feature every one of these nine paintings has in the same form: a disc of
/// near-black in the middle of a ring of colour. Finding it, and then the step up to the white
/// around it, pins the chart to the painting rather than to the layout.
fn painted_iris(painting: &ImageData, island: ([f32; 2], [f32; 2])) -> PaintedIris {
    let (low, high) = island;
    let width = painting.width as f32;
    let height = painting.height as f32;
    let box_low = [
        (low[0] * width).floor().max(0.0) as u32,
        (low[1] * height).floor().max(0.0) as u32,
    ];
    let box_high = [
        (high[0] * width).ceil().min(width) as u32,
        (high[1] * height).ceil().min(height) as u32,
    ];
    let luma = |x: u32, y: u32| {
        let [r, g, b, _] = painting.pixel(x, y);
        (f32::from(r) * 0.299 + f32::from(g) * 0.587 + f32::from(b) * 0.114) / 255.0
    };
    // The pupil: every pixel of the eyeball that is a hole rather than a colour. The threshold
    // is low because a brown iris is dark -- at a sixth of white, the whole of one is under it
    // and the "pupil" comes out three times the size it is.
    let mut sum = [0.0f32; 2];
    let mut count = 0.0f32;
    let mut brightest: Vec<f32> = Vec::new();
    for y in box_low[1]..box_high[1] {
        for x in box_low[0]..box_high[0] {
            let level = luma(x, y);
            if level < PUPIL_BLACK {
                sum[0] += x as f32 + 0.5;
                sum[1] += y as f32 + 0.5;
                count += 1.0;
            }
            brightest.push(level);
        }
    }
    // What the white of this painting reads, as the level nine tenths of the eyeball is under.
    brightest.sort_by(f32::total_cmp);
    let sclera = brightest
        .get(brightest.len() * 9 / 10)
        .copied()
        .unwrap_or(1.0);
    let half = [
        (high[0] - low[0]).max(1e-6) * width * 0.5,
        (high[1] - low[1]).max(1e-6) * height * 0.5,
    ];
    let reach = half[0].min(half[1]);
    if count < 16.0 {
        // No hole to find: fall back to the middle of the box, and an iris of the proportions
        // the rest of the library is painted at.
        return PaintedIris {
            centre: [
                (low[0] + high[0]) * 0.5 * width,
                (low[1] + high[1]) * 0.5 * height,
            ],
            pupil: reach * PAINTED_PUPIL_FALLBACK * ISLAND_IRIS,
            iris: reach * ISLAND_IRIS,
        };
    }
    let centre = [sum[0] / count, sum[1] / count];
    let ray_at = |ray: u32| {
        let angle = std::f32::consts::TAU * (f32::from(ray as u16) + 0.5) / 64.0;
        angle.sin_cos()
    };
    let along = |sin: f32, cos: f32, at: f32| {
        let x = (centre[0] + cos * at).clamp(0.0, width - 1.0) as u32;
        let y = (centre[1] + sin * at).clamp(0.0, height - 1.0) as u32;
        luma(x, y)
    };
    // The rim of the pupil, ray by ray: where the hole stops being a hole. Counting the dark
    // pixels and calling the square root of it a radius would be a radius of the limbus too,
    // because a dark ring is dark pixels; walking out until the black ends is not.
    let mut edges: Vec<f32> = Vec::with_capacity(64);
    for ray in 0..64u32 {
        let (sin, cos) = ray_at(ray);
        let mut step = 1.0f32;
        while step < reach && along(sin, cos, step) < PUPIL_BLACK {
            step += 1.0;
        }
        edges.push(step);
    }
    edges.sort_by(f32::total_cmp);
    let pupil = edges[edges.len() / 2];
    // The rim of the iris: where the limbus gives way to the white, which is the one level in
    // the picture that is the same whatever colour the eye is. Taken along the same sixty-four
    // rays and averaged by the median, so that a vein or a highlight on one side moves nothing.
    let white = sclera * LIMBUS_LEVEL;
    edges.clear();
    for ray in 0..64u32 {
        let (sin, cos) = ray_at(ray);
        let mut step = pupil * 1.4;
        while step < reach
            && !(along(sin, cos, step) > white
                && along(sin, cos, step + 2.0) > white
                && along(sin, cos, step + 4.0) > white)
        {
            step += 1.0;
        }
        edges.push(step.min(reach));
    }
    edges.sort_by(f32::total_cmp);
    PaintedIris {
        centre,
        pupil,
        iris: edges[edges.len() / 2],
    }
}

/// How much of the painted eyeball the iris takes across its radius, for a painting with no
/// pupil to find. None of the nine in the library needs it; it is here so that one that did
/// would still come out an eye.
const ISLAND_IRIS: f32 = 0.40;

/// How dark a texel of an eye painting has to be to be the hole in the middle of the iris
/// rather than the iris. MakeHuman paints the pupil at zero and the darkest brown iris of the
/// nine still reads a sixth of white, so anywhere between is safe and this is the middle of it.
const PUPIL_BLACK: f32 = 0.05;

/// The pupil an eye painting with no hole to measure is assumed to have been painted with.
const PAINTED_PUPIL_FALLBACK: f32 = 0.30;

/// Where between the limbus and the white the rim of the iris is called, as a fraction of what
/// the white of that painting reads.
const LIMBUS_LEVEL: f32 = 0.78;

/// How much darker the white of the eye is at the rim of the chart than beside the iris, and
/// where that darkening runs from and to across the chart's own disc.
///
/// The same lid shadow [`crate::skin::iris`] paints into the generated eye, for the same reason:
/// a sclera shaded only by the lamps is the brightest thing in a lit face and reads as porcelain.
const SCLERA_SHADING: f32 = 0.52;
const SCLERA_SHADE_FROM: f32 = 0.30;
const SCLERA_SHADE_TO: f32 = 0.72;

/// Rewrites MakeHuman's painting of an eyeball -- a disc of it seen head on -- into the chart
/// [`project_eye_uvs`] gives the mesh.
///
/// The painting is read as a map of the ball whose radius is the angle off the pupil, scaled so
/// that the iris [`painted_iris`] measured lands on the [`crate::figure::IRIS_ANGLE`] an iris
/// of that size actually subtends. Everything further round the ball than the painting reaches
/// is the sclera at its rim, which is what the back of an eye looks like and is behind a lid in
/// every frame there is anyway.
fn remap_eye_chart(painting: &ImageData, island: ([f32; 2], [f32; 2]), size: u32) -> ImageData {
    let found = painted_iris(painting, island);
    let per_degree = found.iris / crate::figure::IRIS_ANGLE;
    let (low, high) = island;
    let reach = ((high[0] - low[0]) * painting.width as f32)
        .min((high[1] - low[1]) * painting.height as f32)
        * 0.5;
    let mut rgba8 = Vec::with_capacity((size * size * 4) as usize);
    for row in 0..size {
        for column in 0..size {
            let uv = [
                (column as f32 + 0.5) / size as f32,
                (row as f32 + 0.5) / size as f32,
            ];
            let direction = crate::figure::eye_direction(uv);
            let angle = (-direction.z).clamp(-1.0, 1.0).acos().to_degrees();
            let radius = (angle * per_degree).min(reach);
            let sideways = glam::Vec2::new(direction.x, direction.y).normalize_or(glam::Vec2::X);
            let x = ((found.centre[0] + radius * sideways.x) as i64)
                .clamp(0, i64::from(painting.width) - 1);
            let y = ((found.centre[1] - radius * sideways.y) as i64)
                .clamp(0, i64::from(painting.height) - 1);
            let mut pixel = painting.pixel(x as u32, y as u32);
            // The lids' shadow on the white, which is where on the ball a texel is rather than
            // where the light is, so it belongs in the map.
            let across = (glam::Vec2::new(uv[0] - 0.5, uv[1] - 0.5).length() * 2.0).min(1.0);
            let shade = 1.0
                - SCLERA_SHADING
                    * crate::surface::smoothstep(SCLERA_SHADE_FROM, SCLERA_SHADE_TO, across);
            for channel in &mut pixel[..3] {
                *channel = shade_srgb(*channel, shade);
            }
            rgba8.extend_from_slice(&pixel);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

/// Multiplies an sRGB byte by a factor in the light rather than in the encoding, because half
/// the light is not half the byte.
fn shade_srgb(value: u8, factor: f32) -> u8 {
    let encoded = f32::from(value) / 255.0;
    let linear = if encoded <= 0.040_45 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    } * factor;
    let back = if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (back.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Which connected piece of the mesh each vertex belongs to, numbered in the order the pieces
/// first appear.
fn islands(mesh: &MeshData) -> Vec<usize> {
    fn root(parent: &mut [usize], mut index: usize) -> usize {
        while parent[index] != index {
            parent[index] = parent[parent[index]];
            index = parent[index];
        }
        index
    }
    let mut parent: Vec<usize> = (0..mesh.positions.len()).collect();
    for triangle in mesh.indices.as_chunks::<3>().0.iter() {
        let first = root(&mut parent, triangle[0] as usize);
        for vertex in &triangle[1..] {
            let other = root(&mut parent, *vertex as usize);
            if other != first {
                parent[other] = first;
            }
        }
    }
    let mut numbers: BTreeMap<usize, usize> = BTreeMap::new();
    (0..mesh.positions.len())
        .map(|vertex| {
            let key = root(&mut parent, vertex);
            let next = numbers.len();
            *numbers.entry(key).or_insert(next)
        })
        .collect()
}

/// What the `Eye` template has to be told about the chart the eye map is drawn in: where the
/// iris is, how far it reaches, and what pupil the painting behind it was drawn with.
#[derive(Debug, Clone, Copy)]
struct IrisChart {
    centre: [f32; 2],
    radius: f32,
    pupil: f32,
}

/// How far behind the cornea the iris sits, as a fraction of the iris's own radius. The same
/// measurement [`crate::bake`] makes of the generated figure, and for the same reason.
const ANTERIOR_CHAMBER: f32 = 0.70;

/// What the white of the eye is multiplied down to. See the `Eyes` arm of [`assemble`].
const SCLERA_LEVEL: f32 = 0.60;

/// Puts the body, the parts, the skeleton and the targets together into a model, and says which
/// material files go beside it.
fn assemble(
    mut body: MeshData,
    mut targets: Vec<Vec<MorphTarget>>,
    parts: Vec<Part>,
    skeleton: Skeleton,
    morph_names: Vec<String>,
    iris: IrisChart,
) -> (ModelData, Vec<PartMaterial>) {
    use ackee_scene::format::{EyeDesc, MaterialTemplate};

    // The smallest primitive carries the shapes that have no content, so that all fifty-two
    // names exist on the model without a dense block of zeros on the body.
    let sizes: Vec<usize> = std::iter::once(body.positions.len())
        .chain(parts.iter().map(|part| part.mesh.positions.len()))
        .collect();
    let smallest = sizes
        .iter()
        .enumerate()
        .min_by_key(|(index, size)| (**size, *index))
        .map(|(index, _)| index)
        .unwrap_or(0);
    for (index, list) in targets.iter_mut().enumerate() {
        list.retain(|target| !target.indices.is_empty() || index == smallest);
    }

    body.morph_targets = std::mem::take(&mut targets[0]);
    let mut primitives = vec![Primitive {
        mesh: body,
        material: Some(0),
        transform: IDENTITY,
        name: Some("Body".into()),
        variant_materials: Vec::new(),
    }];
    let mut materials = vec![MaterialData {
        name: Some("Skin".into()),
        metallic_factor: 0.0,
        roughness_factor: 0.55,
        ..Default::default()
    }];
    let mut images: Vec<ackee_asset::TextureData> = Vec::new();
    let mut part_materials: Vec<PartMaterial> = Vec::new();

    for (index, mut part) in parts.into_iter().enumerate() {
        part.mesh.morph_targets = std::mem::take(&mut targets[index + 1]);
        let material = materials.len();
        let mut data = MaterialData {
            name: Some(part.spec.material.to_owned()),
            metallic_factor: 0.0,
            ..Default::default()
        };
        let mut desc = PartMaterial {
            material: part.spec.material.to_owned(),
            template: MaterialTemplate::Lit,
            base_color: [1.0; 4],
            roughness: 0.5,
            double_sided: false,
            alpha_cutoff: 0.5,
            texture: None,
            eye: None,
        };
        match part.spec.kind {
            PartKind::Eyes => {
                // A painted sclera is white, and a white ball under a portrait key is a white
                // ball. The map already carries the lids' own shadow on the white; this takes
                // the rest of the way down, so that the brightest thing in the picture is the
                // lit cheek and not the eye. It was three quarters and the eye out-read the
                // skin at every exposure the scene was graded for.
                data.base_color_factor = [SCLERA_LEVEL, SCLERA_LEVEL, SCLERA_LEVEL, 1.0];
                data.roughness_factor = 0.22;
                desc.template = MaterialTemplate::Eye;
                desc.base_color = [SCLERA_LEVEL, SCLERA_LEVEL, SCLERA_LEVEL, 1.0];
                desc.roughness = 0.22;
                desc.eye = Some(EyeDesc {
                    iris_centre: iris.centre,
                    iris_radius: iris.radius,
                    iris_depth: iris.radius * ANTERIOR_CHAMBER,
                    texture_pupil: iris.pupil,
                    // A painted iris already has its own caustic and its own dark limbus in it;
                    // the shader adding a second set of both over the top is what washes a real
                    // eye out to a boiled egg where a generated chart of flat colour needs them.
                    caustic: 0.15,
                    limbus_width: iris.radius * 0.11,
                    veins: 0.0,
                    // How far the pupil goes, as a fraction of the iris's radius, and it is a
                    // narrow range on purpose. The renderer's own 0.17 to 0.66 is the whole
                    // physiological span, and the template dilates by **stretching the
                    // painting**: everything inside the live pupil is pulled out to it. A
                    // painted eye already has its pupil where the painter put it, so a live
                    // pupil far from `texture_pupil` does not open an eye, it smears one. At
                    // the 0.60 this scene's light was asking for, the painted iris came out at
                    // twice its size with its outer half clipped away and its middle a black
                    // disc filled in by the reflection of the room -- which is exactly what
                    // "the eyes look dead" looks like. Kept near the painting, the warp is a
                    // nudge: 3.0 mm of pupil in the light and 5.2 mm in the dark, against an
                    // iris 11.7 mm across.
                    pupil_min: 0.26,
                    pupil_max: 0.44,
                    // And, for this pack, pinned: the pupil the painter drew is the pupil the
                    // eye has. Dilation is a real thing an eye does and the template does it
                    // well on a chart it generated itself; on somebody's painting it is a
                    // resampling of that painting, and a resampling of a photograph of an iris
                    // is worth less than the photograph.
                    pupil_override: Some(iris.pupil),
                    ..Default::default()
                });
            }
            PartKind::Teeth => {
                data.base_color_factor = [0.93, 0.91, 0.87, 1.0];
                data.roughness_factor = 0.28;
                desc.template = MaterialTemplate::Teeth;
                desc.base_color = [0.93, 0.91, 0.87, 1.0];
                desc.roughness = 0.28;
            }
            PartKind::Tongue => {
                data.base_color_factor = [0.42, 0.14, 0.13, 1.0];
                data.roughness_factor = 0.32;
                desc.base_color = [0.42, 0.14, 0.13, 1.0];
                desc.roughness = 0.32;
            }
            PartKind::Card => {
                // A brow is a few hundred painted hairs whose alpha fades to nothing at
                // every tip: nine texels in ten of the sheet are under a twentieth of opaque.
                // Cut it at the usual half and what is left is the dense core of the stroke,
                // which reads as one pencil line; cut it low and the whole brow survives. It is
                // cut rather than blended because blending a sheet this sparse leaves nothing
                // to see at all. The cards are one-sided, so they are drawn from both sides or
                // half of every card is missing.
                data.alpha_mode = ackee_asset::AlphaMode::Mask;
                data.alpha_cutoff = CARD_CUTOFF;
                data.double_sided = true;
                data.roughness_factor = 0.45;
                desc.template = MaterialTemplate::Masked;
                desc.roughness = 0.45;
                desc.double_sided = true;
                desc.alpha_cutoff = CARD_CUTOFF;
                if let Some(image) = part.image.take() {
                    let slot = images.len();
                    images.push(ackee_asset::TextureData::Image(image.clone()));
                    data.base_color_texture = Some(ackee_asset::TextureRef::new(slot));
                    desc.texture = Some((part.spec.primitive.to_ascii_lowercase(), image));
                }
            }
        }
        materials.push(data);
        part_materials.push(desc);
        primitives.push(Primitive {
            mesh: part.mesh,
            material: Some(material),
            transform: IDENTITY,
            name: Some(part.spec.primitive.to_owned()),
            variant_materials: Vec::new(),
        });
    }

    let animations = crate::base::clips(&skeleton);
    let model = ModelData {
        primitives,
        materials,
        images,
        morph_defaults: vec![0.0; morph_names.len()],
        morph_names,
        skeleton: Some(skeleton),
        animations,
        variants: Vec::new(),
        copyright: Some(crate::base::MAKEHUMAN_COPYRIGHT.into()),
    };
    (model, part_materials)
}

/// The head a groom is grown on.
///
/// Not the `helper-hair` shell, which is what it looks like it should be and is not: that shell
/// is the *volume* long hair is allowed to occupy and it hangs to the shoulders, so a head
/// measured from it has its middle in the chest. The head is the body's own vertices from a
/// little under the head joint upwards — the skull, the face, the ears and the jaw.
fn head_points(figure: &Figure) -> (Vec<[f32; 3]>, Vec3) {
    let world = |vertex: &u32| -> [f32; 3] {
        let p = convert(figure.neutral[*vertex as usize]);
        [p[0], p[1] + figure.lift, p[2]]
    };
    // Down to the chin and no further. A head measured into the neck is a head a tenth taller
    // than it is, and every proportion read off it -- the hairline most of all -- comes out low.
    let jaw: Vec<[f32; 3]> = figure
        .groups
        .get(JAW_JOINT)
        .into_iter()
        .flatten()
        .map(world)
        .collect();
    let floor = match jaw.is_empty() {
        true => f32::MIN,
        false => jaw.iter().map(|p| p[1]).sum::<f32>() / jaw.len() as f32 - 0.02,
    };
    let points = figure
        .groups
        .get(BODY)
        .into_iter()
        .flatten()
        .map(world)
        .filter(|p| p[1] >= floor)
        .collect();
    // Where the eyes are, which is the landmark the two heads are lined up at.
    let mut eyes = Vec3::ZERO;
    let mut count = 0.0f32;
    for group in ["joint-l-eye", "joint-r-eye"] {
        for vertex in figure.groups.get(group).into_iter().flatten() {
            eyes += Vec3::from(world(vertex));
            count += 1.0;
        }
    }
    (points, eyes / count.max(1.0))
}

/// Everyone the parts of the base credit, with no repeats.
fn credits(parts: &[Part]) -> Vec<String> {
    let mut credits: BTreeSet<String> = BTreeSet::new();
    for part in parts {
        credits.extend(part.credits.iter().cloned());
    }
    credits.into_iter().collect()
}

// ----- The pack -----------------------------------------------------------------------------

/// How big a painted skin is kept. The whole body shares one atlas and the face takes about a
/// fifth of it across, so 2,048 leaves the face four hundred texels wide — which is what a lens
/// two and a half metres from a head resolves, and no more.
const SKIN_MAP: u32 = 2048;
/// An eye chart is one eyeball with the iris a fifth of the way across it, so a 1,024 map gives
/// the iris four hundred texels -- which is what a close-up of a face asks for and what the
/// library paints its eyes at anyway, so nothing is invented to fill it.
const EYE_MAP: u32 = 1024;

/// A painted skin of the library, and which of the creator's presets wears it.
struct SkinSpec {
    preset: &'static str,
    file: &'static str,
}

const SKINS: [SkinSpec; 6] = [
    SkinSpec {
        preset: "porcelain",
        file: "makehuman_system_assets_cc0/skins/young_caucasian_female2/young_lightskinned_female_diffuse2.png",
    },
    SkinSpec {
        preset: "fair",
        file: "skins01_cc0/skins/onlytheghosts_young_eurasian_female/young_eurasian_female_diffuse.png",
    },
    SkinSpec {
        preset: "olive",
        file: "skins01_cc0/skins/callharvey3d_midtoned_female/harvey_midtoned_female_diffuse.png",
    },
    SkinSpec {
        preset: "tan",
        file: "makehuman_system_assets_cc0/skins/young_asian_female/young_lightskinned_female_diffuse3.png",
    },
    SkinSpec {
        preset: "brown",
        file: "skins01_cc0/skins/cutoff3d_indian_female_skin/indian_skin2e.png",
    },
    SkinSpec {
        preset: "deep",
        file: "makehuman_system_assets_cc0/skins/young_african_female/young_darkskinned_female_diffuse.png",
    },
];

/// The creator's six eye colours against the paintings MakeHuman's library has. It paints no
/// amber, so amber and hazel share its light brown; both entries name the one file, so the pack
/// carries it once.
const EYES: [(&str, &str); 6] = [
    ("brown", "brown"),
    ("hazel", "brownlight"),
    ("amber", "brownlight"),
    ("green", "green"),
    ("blue", "blue"),
    ("grey", "grey"),
];

/// A garment of the library, and what the pack calls it.
struct GarmentSpec {
    name: &'static str,
    label: &'static str,
    mhclo: &'static str,
    colour: [f32; 4],
    /// Where the garment is cut into a skinned part and a simulated one, as a fraction of the
    /// figure's height. `None` leaves it in one piece.
    skirt_at: Option<f32>,
}

const GARMENTS: [GarmentSpec; 3] = [
    GarmentSpec {
        name: "casual",
        label: "Casual suit",
        mhclo: "makehuman_system_assets_cc0/clothes/female_casualsuit01/female_casualsuit01.mhclo",
        colour: [0.640, 0.625, 0.600, 1.0],
        skirt_at: None,
    },
    GarmentSpec {
        name: "dress",
        label: "Elegant dress",
        mhclo: "makehuman_system_assets_cc0/clothes/female_elegantsuit01/female_elegantsuit01.mhclo",
        colour: [0.780, 0.735, 0.660, 1.0],
        // Just under the hip: the bodice stays skinned to the body and the skirt below it is
        // the piece the cloth solver takes over and the wind moves.
        skirt_at: Some(0.52),
    },
    GarmentSpec {
        name: "jacket",
        label: "Sports jacket",
        mhclo: "makehuman_system_assets_cc0/clothes/female_sportsuit01/female_sportsuit01.mhclo",
        colour: [0.255, 0.270, 0.300, 1.0],
        skirt_at: None,
    },
];

impl Library {
    /// Builds the whole pack: the base, the grooms grown on its scalp, the garments fitted to
    /// it, and the painted skins and eyes.
    pub fn pack(
        &mut self,
        options: &crate::pack::PackOptions,
    ) -> Result<crate::pack::HumanPack, MakeHumanError> {
        use crate::pack::{
            BASE_FILE, EyeEntry, GroomEntry, HumanPack, OutfitEntry, PackIndex, PartEntry,
            SkinEntry, SliderEntry,
        };

        let figure = self.figure()?;
        let base = self.base_of(&figure, &options.name)?;
        let scalp = base.scalp.clone().unwrap_or(crate::hair::Scalp::Figure);
        let grooms: BTreeMap<String, crate::ackhair::Groom> =
            crate::hair::library_on(options.grooms, &scalp)
                .into_iter()
                .map(|groom| (groom.name.clone(), groom))
                .collect();
        let outfits = self.garments(&figure, &base)?;

        let mut textures: BTreeMap<String, ImageData> = BTreeMap::new();
        let mut skins = Vec::new();
        for spec in &SKINS {
            let preset = crate::skin::preset(spec.preset).ok_or_else(|| MakeHumanError::Rig {
                message: format!("`{}` is not one of the creator's skin presets", spec.preset),
            })?;
            let file = format!("skins/{}.png", spec.preset);
            textures.insert(file.clone(), image(&self.root.join(spec.file), SKIN_MAP)?);
            skins.push(SkinEntry {
                name: preset.name.into(),
                label: preset.label.into(),
                melanin: preset.melanin,
                redness: preset.redness,
                roughness: preset.roughness,
                texture: Some(file),
            });
        }
        let mut eyes = Vec::new();
        for (name, painting) in EYES {
            let colour = crate::skin::eye_colour(name).ok_or_else(|| MakeHumanError::Rig {
                message: format!("`{name}` is not one of the creator's eye colours"),
            })?;
            let file = format!("eyes/{painting}.png");
            if !textures.contains_key(&file) {
                let source = self.root.join(format!(
                    "makehuman_system_assets_cc0/eyes/materials/{painting}_eye.png"
                ));
                let whole = read_image(&source)?;
                let eyeball = match self.eye_crop {
                    Some(island) => remap_eye_chart(&whole, island, EYE_MAP),
                    None => shrink(&whole, EYE_MAP),
                };
                textures.insert(file.clone(), eyeball);
            }
            eyes.push(EyeEntry {
                name: name.to_owned(),
                colour,
                texture: Some(file),
            });
        }

        let index = PackIndex {
            name: options.name.clone(),
            base: BASE_FILE.into(),
            sliders: base
                .sliders
                .iter()
                .map(|slider| SliderEntry {
                    name: slider.name.clone(),
                    label: slider.label.clone(),
                    group: slider.group,
                    region: slider.region,
                    minimum: slider.minimum,
                    maximum: slider.maximum,
                    two_sided: slider.two_sided,
                })
                .collect(),
            skins,
            eyes,
            grooms: grooms
                .keys()
                .map(|name| GroomEntry {
                    name: name.clone(),
                    file: format!("hair/{name}{}", crate::ackhair::SUFFIX),
                    joint: "head".into(),
                    // Brows and lashes are geometry on this base, fitted to the face by the
                    // library that drew them, so no groom is worn whatever the recipe says.
                    always: false,
                })
                .collect(),
            outfits: outfits
                .values()
                .map(|outfit| OutfitEntry {
                    name: outfit.name.clone(),
                    label: outfit.label.clone(),
                    file: format!("outfits/{}.glb", outfit.name),
                    cloth: outfit.cloth_regions(),
                })
                .collect(),
            parts: base
                .parts
                .iter()
                .map(|part| PartEntry {
                    material: part.material.clone(),
                    template: part.template,
                    base_color: part.base_color,
                    roughness: part.roughness,
                    double_sided: part.double_sided,
                    alpha_cutoff: part.alpha_cutoff,
                    texture: part.texture.as_ref().map(|(name, _)| name.clone()),
                    eye: part.eye.clone(),
                })
                .collect(),
            credits: base.credits.clone(),
        };
        Ok(HumanPack {
            index,
            base,
            grooms,
            outfits,
            textures,
        })
    }

    /// The garments, fitted to the neutral figure.
    fn garments(
        &self,
        figure: &Figure,
        base: &HumanBase,
    ) -> Result<BTreeMap<String, Outfit>, MakeHumanError> {
        let body = &base.model.primitives[base.body_primitive()].mesh;
        let ground = body.positions.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        let height = body.positions.iter().map(|p| p[1]).fold(f32::MIN, f32::max) - ground;

        let mut outfits = BTreeMap::new();
        for spec in &GARMENTS {
            let path = self.root.join(spec.mhclo);
            let key = path.display().to_string();
            let mhclo = proxy::parse(&super::read_to_string(&path)?, &key)?;
            let directory = path.parent().unwrap_or(&self.root).to_owned();
            let file = obj::parse(&super::read_to_string(&directory.join(&mhclo.obj_file))?)?;
            let (mut mesh, source) = part_mesh(&file, mhclo.ties.len());
            let fitted = mhclo.fit(&figure.neutral);
            mesh.positions = to_world(&gather(&source, &fitted), figure.lift);
            crate::surface::smooth_normals(&mut mesh);
            crate::surface::finish(&mut mesh);

            let material = MaterialData {
                name: Some(format!("Outfit{}", capitalise(spec.name))),
                base_color_factor: spec.colour,
                metallic_factor: 0.0,
                roughness_factor: 0.62,
                // A garment fitted from a `.mhclo` is a shell one triangle thick, so a hem seen
                // from underneath is the inside of the cloth and has to be drawn.
                double_sided: true,
                ..Default::default()
            };
            let pieces = match spec.skirt_at {
                Some(fraction) => split(&mesh, ground + height * fraction, spec.name),
                None => vec![crate::outfit::OutfitPiece {
                    name: spec.name.to_owned(),
                    mesh,
                    cloth: None,
                    binding: Default::default(),
                }],
            };
            outfits.insert(
                spec.name.to_owned(),
                Outfit {
                    name: spec.name.to_owned(),
                    label: spec.label.to_owned(),
                    pieces,
                    material,
                    hides: Vec::new(),
                },
            );
        }
        Ok(outfits)
    }
}

fn capitalise(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Cuts a garment in two at a height: what is above stays skinned to the body, and what is
/// below becomes the piece the cloth solver takes over.
///
/// A triangle belongs to the piece its centroid is in, and each piece keeps only the vertices
/// its own triangles name, so the two meet along the cut without either carrying the other's
/// geometry. The lower piece's cloth paint runs from nothing at the cut to free a quarter of
/// the way down, which is what pins a skirt to a waist and lets the hem swing.
fn split(mesh: &MeshData, at: f32, name: &str) -> Vec<crate::outfit::OutfitPiece> {
    let mut pieces = Vec::new();
    for (below, piece_name) in [
        (false, name.to_owned()),
        (true, crate::outfit::SKIRT.to_owned()),
    ] {
        let mut lookup: BTreeMap<u32, u32> = BTreeMap::new();
        let mut part = MeshData::default();
        for triangle in mesh.indices.as_chunks::<3>().0.iter() {
            let centroid = triangle
                .iter()
                .map(|vertex| mesh.positions[*vertex as usize][1])
                .sum::<f32>()
                / 3.0;
            if (centroid < at) != below {
                continue;
            }
            for vertex in triangle {
                let slot = *lookup.entry(*vertex).or_insert_with(|| {
                    let slot = part.positions.len() as u32;
                    part.positions.push(mesh.positions[*vertex as usize]);
                    part.uvs.push(mesh.uvs[*vertex as usize]);
                    part.normals.push(mesh.normals[*vertex as usize]);
                    slot
                });
                part.indices.push(slot);
            }
        }
        if part.indices.is_empty() {
            continue;
        }
        crate::surface::finish(&mut part);
        let cloth = if below {
            let hem = part.positions.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
            part.cloth = part
                .positions
                .iter()
                .map(|p| crate::surface::smoothstep(at, hem + (at - hem) * 0.75, p[1]))
                .collect();
            Some(crate::outfit::ClothRegion {
                mesh: piece_name.clone(),
                stiffness: 0.85,
                bending: 0.12,
                damping: 0.03,
                max_distance: 0.22,
                self_collision: false,
                wind: 1.0,
            })
        } else {
            None
        };
        pieces.push(crate::outfit::OutfitPiece {
            name: piece_name,
            mesh: part,
            cloth,
            binding: Default::default(),
        });
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_factor_in_the_middle_of_a_part_is_a_mix_of_its_two_corners() {
        // The ranges reach a hundredth past either end, which is MakeHuman's own padding, so
        // the end of the slider is ninety-nine per cent of the corner rather than all of it.
        let mostly = |corners: Vec<(&str, f32)>, name: &str| {
            let best = corners
                .iter()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .copied()
                .unwrap_or(("", 0.0));
            assert_eq!(best.0, name, "{corners:?}");
            assert!(best.1 > 0.97, "{corners:?}");
        };
        mostly(corners(GENDER, 0.0), "female");
        mostly(corners(GENDER, 1.0), "male");
        let half = corners(GENDER, 0.5);
        assert_eq!(half.len(), 2);
        assert!((half[0].1 - 0.5).abs() < 0.02 && (half[1].1 - 0.5).abs() < 0.02);
        // Height and proportions have a gap in the middle, which is how "leave it alone" is
        // said in a system whose every value names a corner.
        assert_eq!(corners(HEIGHT, 0.5), []);
        assert_eq!(corners(PROPORTIONS, 0.5), []);
        mostly(corners(HEIGHT, 1.0), "maxheight");
        // The far end of the age range is old rather than a mix of young and old.
        mostly(corners(AGE, 1.0), "old");
    }

    #[test]
    fn the_neutral_figure_is_makehumans_own_default_human() {
        let targets = Macros::default().targets();
        let names: Vec<&str> = targets.iter().map(|(file, _)| file.as_str()).collect();
        // Three ethnicities and two genders of the ethnic shape, and two of the universal one.
        assert_eq!(targets.len(), 8, "{names:?}");
        assert!(names.contains(&"macrodetails/caucasian-female-young.target.gz"));
        assert!(names.contains(&"macrodetails/african-male-young.target.gz"));
        assert!(names.contains(
            &"macrodetails/universal-female-young-averagemuscle-averageweight.target.gz"
        ));
        // No height and no proportions: both are in the gap at a half.
        assert!(!names.iter().any(|name| name.contains("height/")));
        assert!(!names.iter().any(|name| name.contains("proportions/")));
        // The ethnic shape sums to one and the universal one to one.
        let total: f32 = targets.iter().map(|(_, weight)| weight).sum();
        assert!((total - 2.0).abs() < 0.01, "{total}");
    }

    #[test]
    fn every_slider_of_the_pack_has_both_corners_and_a_label() {
        for slider in SLIDERS {
            for negative in [false, true] {
                assert!(shape(slider, negative).is_some(), "{slider} {negative}");
            }
            assert!(
                crate::sliders::slider(slider).is_some(),
                "{slider} has no label"
            );
        }
        assert!(shape("wobble", false).is_none());
    }

    #[test]
    fn makehumans_decimetres_become_metres_with_the_figure_turned_around() {
        // MakeHuman's left is +X and its front is +Z; this engine's are the opposite of both.
        assert_eq!(convert([10.0, 20.0, 30.0]), [-1.0, 2.0, -3.0]);
    }

    #[test]
    fn an_image_is_halved_until_it_fits() {
        let image = ImageData {
            width: 4,
            height: 4,
            rgba8: (0..64).map(|value| value as u8).collect(),
        };
        let small = shrink(&image, 2);
        assert_eq!((small.width, small.height), (2, 2));
        assert_eq!(shrink(&image, 4), image);
    }

    #[test]
    fn a_garment_is_cut_in_two_at_a_height_and_the_lower_half_is_pinned_at_the_cut() {
        let mut mesh = MeshData {
            positions: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [1.0, 1.0, 0.0],
                [0.0, 2.0, 0.0],
                [1.0, 2.0, 0.0],
            ],
            uvs: vec![[0.0, 0.0]; 6],
            normals: vec![[0.0, 0.0, 1.0]; 6],
            indices: vec![0, 1, 2, 2, 1, 3, 2, 3, 4, 4, 3, 5],
            ..Default::default()
        };
        crate::surface::finish(&mut mesh);
        let pieces = split(&mesh, 1.0, "dress");
        assert_eq!(pieces.len(), 2);
        assert_eq!(pieces[0].name, "dress");
        assert_eq!(pieces[1].name, crate::outfit::SKIRT);
        assert!(pieces[0].cloth.is_none());
        assert!(pieces[1].cloth.is_some());
        // The skirt is pinned where it meets the bodice and free at the hem.
        let top = pieces[1]
            .mesh
            .positions
            .iter()
            .zip(&pieces[1].mesh.cloth)
            .max_by(|a, b| a.0[1].total_cmp(&b.0[1]))
            .map(|(_, cloth)| *cloth)
            .unwrap();
        assert!(top < 0.01, "{top}");
        assert!(pieces[1].mesh.cloth.iter().any(|value| *value > 0.9));
    }
}
