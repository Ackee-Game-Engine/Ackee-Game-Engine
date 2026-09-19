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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterHair {
    pub groom: String,
    /// The joint the groom rides on; the head, for the hair of one.
    pub joint: String,
    /// A `*.material.ron` with the hair template, or the groom's own colours if `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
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
            ragdoll: Some("models/hero.ragdoll.ron".into()),
            animations: vec!["animations/locomotion.glb".into()],
            animation_graph: Some("hero.animgraph.ron".into()),
            rig: Some("hero.rig.ron".into()),
            retarget: Some("hero.retarget.ron".into()),
            hair: vec![CharacterHair {
                groom: "hair/bob.ackhair".into(),
                joint: "head".into(),
                material: Some("hair/brown.material.ron".into()),
            }],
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
            root_motion: true,
            recipe: Some("hero.creator.ron".into()),
            shapes: Some("hero.shapes.ron".into()),
        };
        let text = full.to_ron();
        assert_eq!(CharacterAsset::parse(&text, path).unwrap(), full);
        // Model, two levels of detail, ragdoll, clip library, animation graph, rig, retarget,
        // groom and its material, cloth, material, face map and shapes. The recipe is not a
        // reference: a shipped game never opens it.
        assert_eq!(full.references().len(), 14);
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
    }
}
