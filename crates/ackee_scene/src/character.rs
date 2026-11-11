//! Character assets (`*.character.ron`): everything one character is made of, by name.
//!
//! A character is not one file. It is a model, the lower levels of detail that share its
//! skeleton, a ragdoll, an animation graph and a rig, grooms of hair, cloth regions, the
//! materials its primitives wear, a face map and the places things attach. Each of those is
//! an asset of its own with its own editor; this file is the list that says which ones make
//! up *this* character, so a scene names one file and gets the whole person.
//!
//! Every field but `model` is optional, and a character file that names only a model
//! behaves exactly like a `Gltf` mesh with an animator: the pieces arrive phase by phase and
//! a file written today keeps loading as they do.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::format::SceneError;

/// The suffix of a character file.
pub const CHARACTER_SUFFIX: &str = ".character.ron";

/// The suffix of an ARKit shape side-car.
pub const SHAPES_SUFFIX: &str = ".shapes.ron";

/// The suffix of a level-of-detail side-car.
pub const LODS_SUFFIX: &str = ".lods.ron";

/// The suffix of a cloth side-car.
pub const CLOTH_SUFFIX: &str = ".cloth.ron";

/// The suffix of a groom of strand hair.
pub const GROOM_SUFFIX: &str = ".ackhair";

/// The suffix of a character creator recipe.
///
/// A recipe is what a character was *made from*. The editor reopens one; a shipped game never
/// reads one, which is why the cook leaves them out of the pack the way it leaves out saves.
pub const RECIPE_SUFFIX: &str = ".creator.ron";

/// One lower level of detail: a model with the same skeleton and fewer triangles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterLod {
    pub model: String,
    /// The level is used while the character covers less than this fraction of the screen's
    /// height. Levels are listed from the largest fraction to the smallest.
    pub screen_height: f32,
}

/// A groom: strands (`*.ackhair`) or cards, growing from a joint.
///
/// A character may name several -- scalp hair, brows, lashes, a beard -- and each becomes a
/// groom of its own rooted on the joint it names. What is optional here is everything but the
/// file and the joint: a groom that says nothing else is shaded with the colours in its own
/// file and moves the way the renderer and `ackee_anim` both default to.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CharacterHair {
    pub groom: String,
    /// The joint the groom rides on; the head, for the hair of one.
    pub joint: String,
    /// Reserved, and parsed so that a file naming one still loads.
    ///
    /// It was meant to be a `*.material.ron` with a hair template, and there is no such thing:
    /// hair is not a surface and is not shaded by the material system at all. Nothing writes
    /// it -- the character baker leaves it `None` -- and nothing reads it. Use [`colour`] for
    /// the two colours a groom is usually retinted by, and [`look`] for the rest of the
    /// shading model.
    ///
    /// [`colour`]: CharacterHair::colour
    /// [`look`]: CharacterHair::look
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    /// The colours at the scalp and at the tip, linear, over the groom file's own: what makes
    /// one bob blonde and the next one black without a second `.ackhair`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colour: Option<HairColourDesc>,
    /// The whole of the shading model, for a groom that wants more than a retint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look: Option<crate::format::HairMaterialDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub physics: Option<crate::format::HairPhysicsDesc>,
    /// Whether the strands move. `None` lets the engine decide by what the groom is: brows and
    /// lashes hold their groomed shape, everything else swings. Say so to override it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub simulate: Option<bool>,
}

/// The two colours a groom is retinted by, linear.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HairColourDesc {
    pub root: [f32; 3],
    pub tip: [f32; 3],
}

/// A named place to attach things: a joint, and an offset in that joint's space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterSocket {
    pub name: String,
    pub joint: String,
    #[serde(default)]
    pub translation: [f32; 3],
    /// A quaternion, `[x, y, z, w]`.
    #[serde(default = "identity_rotation")]
    pub rotation: [f32; 4],
}

fn identity_rotation() -> [f32; 4] {
    [0.0, 0.0, 0.0, 1.0]
}

/// A named moment in one of the character's clips: a footstep, the frame a sword connects.
///
/// The same shape as `ackee_anim::ClipEvent`, written here because the scene crate sits
/// below the animation runtime and a character file has to be readable by the editor and the
/// cook without either of them linking an evaluator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipEvent {
    /// Seconds from the clip's start.
    pub time: f32,
    pub name: String,
}

/// A window of one of the character's clips (Phase 80a): an attack's hit window, a stretch
/// that cannot be interrupted. The same shape as `ackee_anim::NotifyState`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotifyStateDesc {
    pub name: String,
    /// Seconds from the clip's start.
    pub begin: f32,
    pub end: f32,
}

/// How a curve key's tangents are found; the same as `ackee_anim::TangentMode`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CurveTangent {
    #[default]
    Auto,
    Flat,
    Linear,
    Step,
    Free,
}

fn is_auto_tangent(mode: &CurveTangent) -> bool {
    *mode == CurveTangent::Auto
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

/// A key of a clip's float curve; the same as `ackee_anim::CurveKey`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurveKeyDesc {
    pub time: f32,
    pub value: f32,
    #[serde(default, skip_serializing_if = "is_auto_tangent")]
    pub mode: CurveTangent,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub in_tangent: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub out_tangent: f32,
}

/// A float curve keyed on one of the character's clips (Phase 80a).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipCurveDesc {
    pub name: String,
    pub keys: Vec<CurveKeyDesc>,
}

/// A morph target driven by how near a joint is to a pose (Phase 80f); the same as
/// `ackee_anim::CorrectiveShape`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrectiveShapeDesc {
    pub morph: String,
    pub joint: String,
    /// Degrees about X, then Y, then Z, from the joint's rest.
    pub pose: [f32; 3],
    /// Degrees from the pose at which the shape is gone.
    pub radius: f32,
}

/// The face: which file maps a performance onto this character's shapes, and which joints
/// are its jaw and eyes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CharacterFace {
    /// A `*.facemap.ron`, for a character that lacks some of the ARKit shapes or names them
    /// differently. `None` plays a performance onto the shapes of the same names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jaw: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_eye: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right_eye: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CharacterAsset {
    /// The model: a `.gltf` or `.glb`, relative to the asset root like every other path here.
    pub model: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lods: Vec<CharacterLod>,
    /// Every level is the whole character: each level's model carries all of its primitives
    /// (a boss's hide, its antlers and its lanterns), and each level draws its own, dressed
    /// by `materials` as the model is. Off, a level replaces the model's first primitive only
    /// and its further primitives draw at full detail at every level, as before levels had
    /// parts; a level whose primitives do not match the model's is then skipped.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub lod_primitives: bool,
    /// A `*.ragdoll.ron`; `None` generates one from the skeleton when a ragdoll is asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ragdoll: Option<String>,
    /// Models whose clips this character also plays (through the retarget profile where
    /// their skeletons differ): how one library of free clips serves every character.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub animations: Vec<String>,
    /// A `*.animgraph.ron`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub animation_graph: Option<String>,
    /// A `*.rig.ron`: IK chains, look-at chains and spring chains.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rig: Option<String>,
    /// A `*.retarget.ron`: which joint plays which humanoid role.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retarget: Option<String>,
    /// Named moments in the character's clips, by clip name. The animation graph fires them
    /// as it passes them, which is why they belong to the character rather than to the graph:
    /// one graph plays many characters, and where a footstep falls is the clip's business.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub events: BTreeMap<String, Vec<ClipEvent>>,
    /// Sync markers in the character's clips, by clip name: where each foot lands
    /// (`LeftFoot`, `RightFoot`) or any other point clips should meet at. Blend spaces and
    /// sync groups keep clips with the same markers in step, foot for foot.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sync_markers: BTreeMap<String, Vec<ClipEvent>>,
    /// Finds `LeftFoot` and `RightFoot` markers from the feet's contacts for every clip that
    /// `sync_markers` does not list. Off by default: markers change how blend spaces advance.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub foot_sync_markers: bool,
    /// Whether the travel the clips bake into the root joint moves the entity instead of the
    /// pose. Off by default, because a clip that walks on the spot is the older behaviour and
    /// turning this on for it would leave the character standing still.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub root_motion: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hair: Vec<CharacterHair>,
    /// `*.cloth.ron` side-cars: painted regions of the model's meshes that are simulated.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cloth: Vec<String>,
    /// Material files by the name of the glTF material they replace. A primitive whose
    /// material is not named here wears the one in the model.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub materials: BTreeMap<String, String>,
    /// The `KHR_materials_variants` variant worn to begin with: the outfit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub face: Option<CharacterFace>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sockets: Vec<CharacterSocket>,
    /// Morph weights to begin with, by target name: a body shape, a resting expression.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub morphs: BTreeMap<String, f32>,
    /// The `*.creator.ron` recipe this character was baked from, for the editor to reopen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipe: Option<String>,
    /// A `*.shapes.ron`: which of the model's morph targets each ARKit shape is, and which
    /// of the fifty-two this character cannot make.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shapes: Option<String>,
    /// Windows in the character's clips, by clip name (Phase 80a). The graph fires each one's
    /// beginning, every tick inside it and its end, as `<name>:begin`, `:tick` and `:end`
    /// events beside the clip's own.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub notify_states: BTreeMap<String, Vec<NotifyStateDesc>>,
    /// Float curves keyed on the character's clips, by clip name (Phase 80a): blended with the
    /// clips that carry them, and read from the graph's last tick.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub curves: BTreeMap<String, Vec<ClipCurveDesc>>,
    /// A `*.chainmap.ron` (Phase 80b): the clips of `animations` models whose skeletons
    /// differ are retargeted by its chains -- any skeleton, a quadruped's included -- instead
    /// of by humanoid roles.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain_map: Option<String>,
    /// Motion-matching databases and chooser tables (`*.mmdb.ron`, `*.chooser.ron`) the
    /// graph's Motion Match Database nodes may name (Phase 80c). The mirrored clips the
    /// databases ask for are made when the character loads.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub motion_databases: Vec<String>,
    /// Morph targets driven by joints' poses (Phase 80f), written over the graph's weights.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub correctives: Vec<CorrectiveShapeDesc>,
    /// Linked layers (Phase 80f): named sets of clip substitutions gameplay links at run time
    /// (a rifle's idle and walk over the unarmed ones), by layer name, each clip to the clip
    /// that plays instead.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub layers: BTreeMap<String, BTreeMap<String, String>>,
}

impl CharacterAsset {
    /// Loads a character file.
    pub fn load(path: &Path) -> Result<Self, SceneError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| SceneError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        let asset: Self = ron::from_str(text).map_err(|e| SceneError::Parse {
            path: path.into(),
            message: e.to_string(),
        })?;
        asset.validate().map_err(|message| SceneError::Parse {
            path: path.into(),
            message,
        })?;
        Ok(asset)
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("character assets always serialize")
    }

    /// What can be checked without opening the files it names.
    pub fn validate(&self) -> Result<(), String> {
        if self.model.is_empty() {
            return Err("a character needs a `model`".into());
        }
        for (clip, states) in &self.notify_states {
            for state in states {
                let window = state.begin.is_finite()
                    && state.end.is_finite()
                    && state.begin >= 0.0
                    && state.end > state.begin;
                if state.name.is_empty() || !window {
                    return Err(format!(
                        "notify state `{}` of `{clip}` from {} to {} s: it needs a name, and an \
                         end after its beginning",
                        state.name, state.begin, state.end
                    ));
                }
            }
        }
        for (clip, curves) in &self.curves {
            for curve in curves {
                if curve.name.is_empty() || curve.keys.iter().any(|k| !k.time.is_finite()) {
                    return Err(format!(
                        "curve `{}` of `{clip}`: it needs a name, and keys at times",
                        curve.name
                    ));
                }
            }
        }
        for (clip, markers) in &self.sync_markers {
            for marker in markers {
                if !(marker.time.is_finite() && marker.time >= 0.0) || marker.name.is_empty() {
                    return Err(format!(
                        "sync marker `{}` of `{clip}` at {} s: it needs a name and a time",
                        marker.name, marker.time
                    ));
                }
            }
        }
        let mut last = f32::INFINITY;
        for lod in &self.lods {
            if !(lod.screen_height > 0.0 && lod.screen_height < last) {
                return Err(format!(
                    "level of detail `{}` switches at {} of the screen; levels run from the \
                     largest fraction to the smallest, each above zero",
                    lod.model, lod.screen_height
                ));
            }
            last = lod.screen_height;
        }
        for hair in &self.hair {
            // `groom` and `joint` have serde defaults so that the optional fields beside them
            // could be added without every older file losing them; leaving either out is still
            // a groom that cannot be placed, and better said here than as hair at the origin.
            if hair.groom.is_empty() {
                return Err("a groom names no `.ackhair` file".into());
            }
            if hair.joint.is_empty() {
                return Err(format!("the groom `{}` names no joint", hair.groom));
            }
            if !hair.groom.ends_with(GROOM_SUFFIX) {
                return Err(format!(
                    "the groom `{}` is not a `{GROOM_SUFFIX}`; hair is strands, and a mesh of \
                     hair belongs to the model",
                    hair.groom
                ));
            }
        }
        let mut names: Vec<&str> = self.sockets.iter().map(|s| s.name.as_str()).collect();
        names.sort_unstable();
        if let Some(pair) = names.windows(2).find(|pair| pair[0] == pair[1]) {
            return Err(format!("two sockets are named `{}`", pair[0]));
        }
        Ok(())
    }

    /// Every file the character names, for the cook to check and the packer to keep.
    pub fn references(&self) -> Vec<&str> {
        let mut files = vec![self.model.as_str()];
        files.extend(self.lods.iter().map(|lod| lod.model.as_str()));
        files.extend(self.ragdoll.as_deref());
        files.extend(self.animations.iter().map(String::as_str));
        files.extend(self.animation_graph.as_deref());
        files.extend(self.rig.as_deref());
        files.extend(self.retarget.as_deref());
        for hair in &self.hair {
            files.push(&hair.groom);
            files.extend(hair.material.as_deref());
        }
        files.extend(self.cloth.iter().map(String::as_str));
        files.extend(self.materials.values().map(String::as_str));
        files.extend(self.face.as_ref().and_then(|face| face.map.as_deref()));
        files.extend(self.shapes.as_deref());
        files.extend(self.chain_map.as_deref());
        files.extend(self.motion_databases.iter().map(String::as_str));
        // Not the recipe: it is what the character was made from, which the editor reopens and
        // a shipped game never reads, so requiring it in a pack would make a baked character
        // impossible to ship without its source.
        files
    }

    /// The models: the character's own, then its levels of detail, then its clip libraries.
    pub fn models(&self) -> Vec<&str> {
        let mut models = vec![self.model.as_str()];
        models.extend(self.lods.iter().map(|lod| lod.model.as_str()));
        models.extend(self.animations.iter().map(String::as_str));
        models
    }
}

/// `<stem>.shapes.ron`: which of the model's morph targets each ARKit shape is, and which of
/// the fifty-two the rig has nothing for.
///
/// The format is `docs/book/src/reference/character-sidecars.md`; this is the reader, and it
/// lives here rather than beside the character creator because the cook and the editor both
/// have to open one without linking a creator.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShapesSidecar {
    /// Morph target name, as the glTF carries it, to ARKit name.
    pub shapes: BTreeMap<String, String>,
    /// The ARKit shapes the rig has no key for, so an import report can say what a
    /// performance will not drive.
    pub missing: Vec<String>,
}

impl ShapesSidecar {
    pub fn load(path: &Path) -> Result<Self, SceneError> {
        Self::parse(&read(path)?, path)
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        parse_ron(text, path)
    }

    pub fn to_ron(&self) -> String {
        to_ron(self, "shape side-cars")
    }
}

/// `<stem>.lods.ron`: which meshes are drawn at which level of detail.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LodsSidecar {
    pub levels: Vec<LodLevel>,
}

/// One group of meshes, and the fraction of the screen it starts being drawn at.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LodLevel {
    /// 0 is the closest. Levels rise, and a gap is allowed: the loader reads the list rather
    /// than indexing it.
    pub level: u32,
    /// The glTF meshes drawn at this level, sorted. A mesh appears at one level only.
    pub meshes: Vec<String>,
    /// The fraction of the viewport's height the character covers at which this level starts
    /// being used, so the values fall as the level rises.
    pub screen_height: f32,
}

impl LodsSidecar {
    pub fn load(path: &Path) -> Result<Self, SceneError> {
        Self::parse(&read(path)?, path)
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        let sidecar: Self = parse_ron(text, path)?;
        sidecar.validate().map_err(|message| SceneError::Parse {
            path: path.into(),
            message,
        })?;
        Ok(sidecar)
    }

    /// What can be checked without opening the model: rising levels, falling screen heights,
    /// and no mesh drawn at two of them.
    pub fn validate(&self) -> Result<(), String> {
        let mut previous: Option<&LodLevel> = None;
        for level in &self.levels {
            if let Some(previous) = previous {
                if level.level <= previous.level {
                    return Err(format!(
                        "level {} follows level {}; levels rise",
                        level.level, previous.level
                    ));
                }
                if level.screen_height >= previous.screen_height {
                    return Err(format!(
                        "level {} starts at {} of the screen, which is not below level {}'s {}",
                        level.level, level.screen_height, previous.level, previous.screen_height
                    ));
                }
            }
            if !(level.screen_height > 0.0 && level.screen_height <= 1.0) {
                return Err(format!(
                    "level {} starts at {} of the screen; that is a fraction above zero",
                    level.level, level.screen_height
                ));
            }
            previous = Some(level);
        }
        let mut meshes: Vec<&str> = self
            .levels
            .iter()
            .flat_map(|level| level.meshes.iter().map(String::as_str))
            .collect();
        meshes.sort_unstable();
        if let Some(pair) = meshes.windows(2).find(|pair| pair[0] == pair[1]) {
            return Err(format!("mesh `{}` is at two levels of detail", pair[0]));
        }
        Ok(())
    }

    pub fn to_ron(&self) -> String {
        to_ron(self, "level of detail side-cars")
    }
}

/// `<stem>.cloth.ron`: how a mesh painted with the `_CLOTH` attribute behaves.
///
/// The weights in the mesh say *where* it simulates; this says *how*. A mesh named here
/// without the attribute is ignored — the attribute is what turns simulation on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClothSidecar {
    pub regions: Vec<ClothRegion>,
}

/// One simulated mesh's parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClothRegion {
    /// The glTF mesh's name.
    pub mesh: String,
    /// How hard the distance constraints hold their rest length; 1 is inextensible.
    pub stiffness: f32,
    /// How hard the bending constraints resist folding; 0 is a rag, 1 is card.
    pub bending: f32,
    /// Velocity lost per step.
    pub damping: f32,
    /// How far a vertex may drift from where the skin would have put it, in metres, scaled by
    /// its own paint.
    pub max_distance: f32,
    /// Whether the solver keeps the mesh off itself; costs a broad phase.
    pub self_collision: bool,
    /// How much of the weather's wind reaches the mesh.
    pub wind: f32,
}

impl ClothRegion {
    /// The defaults the side-car reference gives, for a named mesh.
    pub fn new(mesh: impl Into<String>) -> Self {
        Self {
            mesh: mesh.into(),
            stiffness: 0.9,
            bending: 0.2,
            damping: 0.02,
            max_distance: 0.15,
            self_collision: false,
            wind: 1.0,
        }
    }
}

impl ClothSidecar {
    pub fn load(path: &Path) -> Result<Self, SceneError> {
        Self::parse(&read(path)?, path)
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        let sidecar: Self = parse_ron(text, path)?;
        sidecar.validate().map_err(|message| SceneError::Parse {
            path: path.into(),
            message,
        })?;
        Ok(sidecar)
    }

    pub fn validate(&self) -> Result<(), String> {
        for region in &self.regions {
            if region.mesh.is_empty() {
                return Err("a cloth region names no mesh".into());
            }
            let fraction = |name: &str, value: f32| match (0.0..=1.0).contains(&value) {
                true => Ok(()),
                false => Err(format!(
                    "`{}`'s {name} is {value}; it is a fraction from 0 to 1",
                    region.mesh
                )),
            };
            fraction("stiffness", region.stiffness)?;
            fraction("bending", region.bending)?;
            fraction("damping", region.damping)?;
            if !(region.max_distance >= 0.0 && region.max_distance.is_finite()) {
                return Err(format!(
                    "`{}`'s max_distance is {} metres",
                    region.mesh, region.max_distance
                ));
            }
        }
        Ok(())
    }

    pub fn to_ron(&self) -> String {
        to_ron(self, "cloth side-cars")
    }
}

/// The eight bytes an `.ackhair` file starts with.
pub const GROOM_MAGIC: [u8; 8] = *b"ACKHAIR\0";

/// The only version of the groom format there is.
pub const GROOM_VERSION: u32 = 1;

/// The fixed part of a groom file, before the per-strand and per-point arrays.
const GROOM_HEADER: usize = 64;

/// Checks a groom's header and length without decoding its strands.
///
/// This is what the cook does to a `.ackhair` it is about to copy into a pack: the format is
/// a header and two arrays whose lengths the header gives, so a file whose length does not
/// match its own header is truncated or is not a groom at all, and either way it is better
/// found now than by a player whose character has no hair. The spec is
/// `docs/book/src/reference/character-sidecars.md`.
pub fn validate_groom(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < GROOM_HEADER || bytes[..8] != GROOM_MAGIC {
        return Err("not a groom: it does not begin with `ACKHAIR\\0`".into());
    }
    let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().expect("in range"));
    let version = word(8);
    if version != GROOM_VERSION {
        return Err(format!(
            "a groom of version {version}; this engine reads version {GROOM_VERSION}"
        ));
    }
    let (strands, points) = (word(12) as usize, word(16) as usize);
    let wanted = GROOM_HEADER + 4 * strands + 12 * points;
    if bytes.len() != wanted {
        return Err(format!(
            "a groom of {strands} strands and {points} points is {wanted} bytes, and this one \
             is {}",
            bytes.len()
        ));
    }
    Ok(())
}

fn read(path: &Path) -> Result<String, SceneError> {
    ackee_vfs::read_to_string(path).map_err(|source| SceneError::Io {
        path: path.into(),
        source,
    })
}

fn parse_ron<T: serde::de::DeserializeOwned>(text: &str, path: &Path) -> Result<T, SceneError> {
    ron::from_str(text).map_err(|e| SceneError::Parse {
        path: path.into(),
        message: e.to_string(),
    })
}

fn to_ron<T: Serialize>(value: &T, what: &str) -> String {
    let config = ron::ser::PrettyConfig::new().struct_names(false);
    ron::ser::to_string_pretty(value, config).unwrap_or_else(|e| panic!("{what} serialize: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_alone_is_a_character_and_the_rest_round_trips() {
        let path = Path::new("hero.character.ron");
        let minimal = CharacterAsset::parse("(model: \"models/hero.glb\")", path).unwrap();
        assert_eq!(minimal.references(), ["models/hero.glb"]);
        // Everything optional is left out of the file (RON ends lines the platform's way).
        assert_eq!(
            minimal.to_ron().replace("\r\n", "\n").trim(),
            "(\n    model: \"models/hero.glb\",\n)"
        );

        let full = CharacterAsset {
            model: "models/hero.glb".into(),
            lods: vec![
                CharacterLod {
                    model: "models/hero_lod1.glb".into(),
                    screen_height: 0.4,
                },
                CharacterLod {
                    model: "models/hero_lod2.glb".into(),
                    screen_height: 0.1,
                },
            ],
            lod_primitives: true,
            ragdoll: Some("models/hero.ragdoll.ron".into()),
            animations: vec!["animations/locomotion.glb".into()],
            animation_graph: Some("hero.animgraph.ron".into()),
            rig: Some("hero.rig.ron".into()),
            retarget: Some("hero.retarget.ron".into()),
            hair: vec![
                CharacterHair {
                    groom: "hair/bob.ackhair".into(),
                    joint: "head".into(),
                    material: Some("hair/brown.material.ron".into()),
                    colour: Some(HairColourDesc {
                        root: [0.09, 0.05, 0.03],
                        tip: [0.2, 0.12, 0.07],
                    }),
                    look: Some(crate::format::HairMaterialDesc {
                        scatter: 2.0,
                        ..Default::default()
                    }),
                    physics: Some(crate::format::HairPhysicsDesc {
                        shape: 0.3,
                        ..Default::default()
                    }),
                    simulate: None,
                },
                CharacterHair {
                    groom: "hair/brows.ackhair".into(),
                    joint: "head".into(),
                    simulate: Some(false),
                    ..Default::default()
                },
            ],
            cloth: vec!["models/hero.cloth.ron".into()],
            materials: BTreeMap::from([("Skin".into(), "skin/hero.material.ron".into())]),
            variant: Some("Formal".into()),
            face: Some(CharacterFace {
                map: Some("hero.facemap.ron".into()),
                jaw: Some("jaw".into()),
                ..Default::default()
            }),
            sockets: vec![CharacterSocket {
                name: "right_hand".into(),
                joint: "rightHand".into(),
                translation: [0.0, -0.02, 0.05],
                rotation: identity_rotation(),
            }],
            morphs: BTreeMap::from([("bodyHeavy".into(), 0.3)]),
            events: BTreeMap::from([(
                "Walk".into(),
                vec![
                    ClipEvent {
                        time: 0.15,
                        name: "Footstep".into(),
                    },
                    ClipEvent {
                        time: 0.65,
                        name: "Footstep".into(),
                    },
                ],
            )]),
            sync_markers: BTreeMap::from([(
                "Walk".into(),
                vec![
                    ClipEvent {
                        time: 0.1,
                        name: "LeftFoot".into(),
                    },
                    ClipEvent {
                        time: 0.6,
                        name: "RightFoot".into(),
                    },
                ],
            )]),
            foot_sync_markers: true,
            root_motion: true,
            recipe: Some("hero.creator.ron".into()),
            shapes: Some("hero.shapes.ron".into()),
            notify_states: BTreeMap::from([(
                "Swing".into(),
                vec![NotifyStateDesc {
                    name: "Hit".into(),
                    begin: 0.2,
                    end: 0.4,
                }],
            )]),
            curves: BTreeMap::from([(
                "Swing".into(),
                vec![ClipCurveDesc {
                    name: "Trail".into(),
                    keys: vec![CurveKeyDesc {
                        time: 0.3,
                        value: 1.0,
                        mode: CurveTangent::Free,
                        in_tangent: 0.5,
                        out_tangent: -0.5,
                    }],
                }],
            )]),
            chain_map: Some("hero.chainmap.ron".into()),
            motion_databases: vec!["moves.mmdb.ron".into()],
            correctives: vec![CorrectiveShapeDesc {
                morph: "elbowFix".into(),
                joint: "leftLowerArm".into(),
                pose: [0.0, 0.0, 120.0],
                radius: 40.0,
            }],
            layers: BTreeMap::from([(
                "Rifle".into(),
                BTreeMap::from([("Idle".into(), "RifleIdle".into())]),
            )]),
        };
        let text = full.to_ron();
        assert_eq!(CharacterAsset::parse(&text, path).unwrap(), full);
        // Model, two levels of detail, ragdoll, clip library, animation graph, rig, retarget,
        // two grooms and the first one's reserved material, cloth, material, face map,
        // shapes, the chain map and a motion-matching database. The recipe is not a
        // reference: a shipped game never opens it.
        assert_eq!(full.references().len(), 17);
        assert_eq!(full.models().len(), 4);
    }

    #[test]
    fn mistakes_are_named() {
        let path = Path::new("hero.character.ron");
        let error = |text: &str| CharacterAsset::parse(text, path).unwrap_err().to_string();
        assert!(error("()").contains("needs a `model`"));
        assert!(error("(model: \"a.glb\", modle: 1)").contains("modle"));
        let lods = "(model: \"a.glb\", lods: [(model: \"b.glb\", screen_height: 0.1), \
                    (model: \"c.glb\", screen_height: 0.4)])";
        assert!(error(lods).contains("largest fraction"), "{}", error(lods));
        let sockets = "(model: \"a.glb\", sockets: [(name: \"hand\", joint: \"l\"), \
                       (name: \"hand\", joint: \"r\")])";
        assert!(error(sockets).contains("two sockets"));
        let hair = "(model: \"a.glb\", hair: [(groom: \"bob.ackhair\")])";
        assert!(error(hair).contains("names no joint"), "{}", error(hair));
        let hair = "(model: \"a.glb\", hair: [(groom: \"bob.glb\", joint: \"head\")])";
        assert!(error(hair).contains("not a `.ackhair`"), "{}", error(hair));
        let hair = "(model: \"a.glb\", hair: [(joint: \"head\")])";
        assert!(error(hair).contains("names no `.ackhair`"));
        let markers = "(model: \"a.glb\", sync_markers: {\"Walk\": [(time: -1.0, name: \"L\")]})";
        assert!(error(markers).contains("sync marker"), "{}", error(markers));
    }

    #[test]
    fn the_side_cars_read_the_way_the_reference_writes_them() {
        let path = Path::new("hero.shapes.ron");
        let shapes = ShapesSidecar::parse(
            r#"(shapes: {"Jaw_Open": "jawOpen"}, missing: ["tongueOut"])"#,
            path,
        )
        .unwrap();
        assert_eq!(shapes.shapes["Jaw_Open"], "jawOpen");
        assert_eq!(shapes.missing, ["tongueOut"]);
        assert_eq!(
            ShapesSidecar::parse(&shapes.to_ron(), path).unwrap(),
            shapes
        );

        let path = Path::new("hero.lods.ron");
        let lods = LodsSidecar::parse(
            r#"(levels: [
                (level: 0, meshes: ["Body", "Head"], screen_height: 1.0),
                (level: 1, meshes: ["Body_low"], screen_height: 0.4),
            ])"#,
            path,
        )
        .unwrap();
        assert_eq!(lods.levels.len(), 2);
        assert_eq!(LodsSidecar::parse(&lods.to_ron(), path).unwrap(), lods);

        let path = Path::new("hero.cloth.ron");
        let cloth = ClothSidecar::parse(
            "(regions: [(mesh: \"Cape\", stiffness: 0.9, bending: 0.2, damping: 0.02, \
             max_distance: 0.15, self_collision: false, wind: 1.0)])",
            path,
        )
        .unwrap();
        assert_eq!(cloth.regions[0], ClothRegion::new("Cape"));
        assert_eq!(ClothSidecar::parse(&cloth.to_ron(), path).unwrap(), cloth);
    }

    #[test]
    fn a_side_car_that_cannot_be_right_is_named() {
        let lods = |text: &str| {
            LodsSidecar::parse(text, Path::new("hero.lods.ron"))
                .unwrap_err()
                .to_string()
        };
        assert!(
            lods(
                "(levels: [(level: 1, meshes: [], screen_height: 0.4), \
                  (level: 0, meshes: [], screen_height: 1.0)])"
            )
            .contains("levels rise")
        );
        assert!(
            lods(
                "(levels: [(level: 0, meshes: [], screen_height: 0.4), \
                  (level: 1, meshes: [], screen_height: 0.9)])"
            )
            .contains("not below")
        );
        assert!(
            lods(
                "(levels: [(level: 0, meshes: [\"Body\"], screen_height: 1.0), \
                  (level: 1, meshes: [\"Body\"], screen_height: 0.4)])"
            )
            .contains("two levels of detail")
        );
        let cloth = ClothSidecar::parse(
            "(regions: [(mesh: \"Cape\", stiffness: 4.0, bending: 0.2, damping: 0.02, \
             max_distance: 0.15, self_collision: false, wind: 1.0)])",
            Path::new("hero.cloth.ron"),
        )
        .unwrap_err()
        .to_string();
        assert!(cloth.contains("stiffness is 4"), "{cloth}");
    }

    /// A groom is copied into a pack byte for byte, so the only thing the cook can say about
    /// one is whether it is a groom at all and whether the whole of it is there.
    #[test]
    fn a_groom_is_checked_by_its_own_header() {
        let mut groom = Vec::new();
        groom.extend_from_slice(&GROOM_MAGIC);
        groom.extend_from_slice(&GROOM_VERSION.to_le_bytes());
        groom.extend_from_slice(&2u32.to_le_bytes());
        groom.extend_from_slice(&5u32.to_le_bytes());
        groom.resize(GROOM_HEADER + 4 * 2 + 12 * 5, 0);
        validate_groom(&groom).unwrap();

        assert!(validate_groom(&groom[..groom.len() - 1]).is_err());
        assert!(validate_groom(b"not a groom at all, and far too short").is_err());
        let mut wrong = groom.clone();
        wrong[8] = 2;
        assert!(validate_groom(&wrong).unwrap_err().contains("version 2"));
        // An empty groom is a header and nothing else, which is a groom.
        let mut empty = groom.clone();
        empty.truncate(GROOM_HEADER);
        empty[12..20].fill(0);
        validate_groom(&empty).unwrap();
    }
}
