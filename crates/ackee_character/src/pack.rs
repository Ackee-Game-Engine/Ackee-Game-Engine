//! The content pack: the base, the grooms, the outfits and the index that lists them.
//!
//! `content/humans` is a directory of ordinary assets — one glTF for the base, one glTF per
//! outfit, one `.ackhair` per groom, a `pack.ron` that lists them and a `LICENSES.md` that says
//! where they came from — so the editor loads it with the same code that loads anything else
//! and a game can ship it as it is.
//!
//! **An outfit has no file of its own beyond its mesh.** Its proxy binding to the base body and
//! the list of body vertices it covers are both functions of the two meshes, so they are
//! rebuilt when the pack is loaded rather than stored. That is one fewer format to specify and
//! one fewer thing to fall out of step with the base.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ackhair::{self, Groom};
use crate::base::{BaseOptions, HumanBase};
use crate::figure::Detail;
use crate::hair::{self, GroomOptions};
use crate::outfit::{self, ClothRegion, Outfit, OutfitOptions};
use crate::recipe::{CharacterRecipe, RecipeError};
use crate::skin::{EYE_COLOURS, SKIN_PRESETS};
use crate::sliders::{Group, Region};
use ackee_scene::format::{EyeDesc, MaterialTemplate};

/// The pack's index.
pub const PACK_INDEX: &str = "pack.ron";
/// The base's file inside the pack.
pub const BASE_FILE: &str = "base.humanbase.glb";

/// One slider, as the index lists it for the editor's panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SliderEntry {
    pub name: String,
    pub label: String,
    pub group: Group,
    pub region: Region,
    pub minimum: f32,
    pub maximum: f32,
    pub two_sided: bool,
}

/// One skin preset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkinEntry {
    pub name: String,
    pub label: String,
    pub melanin: f32,
    pub redness: f32,
    pub roughness: f32,
    /// A painted skin inside the pack, which the bake uses in place of the atlas the three
    /// numbers above would have generated. The numbers stay, because the roughness of the
    /// generated occlusion map is still read from them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<String>,
}

/// One eye colour, as linear RGB.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EyeEntry {
    pub name: String,
    pub colour: [f32; 3],
    /// A painted eye inside the pack, in place of the chart the colour would have generated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<String>,
}

/// One groom.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroomEntry {
    pub name: String,
    pub file: String,
    /// The joint it rides on.
    pub joint: String,
    /// Whether every character wears it, whatever the recipe says: brows and lashes.
    pub always: bool,
}

/// One material file a base wants beside the skin, the eyes and the teeth.
///
/// The image it names is the one the base's own glTF material carries, so the pack holds it
/// once rather than twice: this entry says how to shade it, and the `.glb` says what it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartEntry {
    /// The glTF material's name.
    pub material: String,
    pub template: MaterialTemplate,
    pub base_color: [f32; 4],
    pub roughness: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub double_sided: bool,
    #[serde(default = "half", skip_serializing_if = "is_half")]
    pub alpha_cutoff: f32,
    /// What the PNG written beside a baked character is called, after its stem.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eye: Option<EyeDesc>,
}

fn half() -> f32 {
    0.5
}

fn is_half(value: &f32) -> bool {
    *value == 0.5
}

/// One outfit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutfitEntry {
    pub name: String,
    pub label: String,
    pub file: String,
    /// How each simulated piece behaves, by the name of the piece's own mesh. Empty where none
    /// of the outfit simulates, which is the usual case.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cloth: Vec<ClothRegion>,
}

/// `pack.ron`: what is in the pack and what the editor should show.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PackIndex {
    pub name: String,
    pub base: String,
    pub sliders: Vec<SliderEntry>,
    pub skins: Vec<SkinEntry>,
    pub eyes: Vec<EyeEntry>,
    pub grooms: Vec<GroomEntry>,
    pub outfits: Vec<OutfitEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<PartEntry>,
    /// Whoever the pack's own files credit. Empty on a pack this repository generated, which
    /// is what makes its `LICENSES.md` the shorter of the two.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credits: Vec<String>,
}

impl PackIndex {
    pub fn parse(text: &str, path: &Path) -> Result<Self, PackError> {
        ron::from_str(text).map_err(|e| PackError::Parse {
            path: path.to_owned(),
            message: e.to_string(),
        })
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("pack indexes always serialize")
    }
}

/// What can go wrong reading a pack.
#[derive(Debug, Clone, PartialEq)]
pub enum PackError {
    Io { path: PathBuf, message: String },
    Parse { path: PathBuf, message: String },
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, message } => write!(f, "cannot read `{}`: {message}", path.display()),
            Self::Parse { path, message } => write!(f, "`{}`: {message}", path.display()),
        }
    }
}

impl std::error::Error for PackError {}

/// How the pack is generated.
#[derive(Debug, Clone, PartialEq)]
pub struct PackOptions {
    pub name: String,
    pub detail: Detail,
    pub grooms: GroomOptions,
    pub outfits: OutfitOptions,
}

impl Default for PackOptions {
    fn default() -> Self {
        Self {
            name: "ackee".into(),
            detail: Detail::default(),
            grooms: GroomOptions::default(),
            outfits: OutfitOptions::detailed(),
        }
    }
}

impl PackOptions {
    /// A pack small enough to build inside a test.
    pub fn coarse() -> Self {
        Self {
            name: "test".into(),
            detail: Detail::coarse(),
            grooms: GroomOptions::coarse(),
            outfits: OutfitOptions::coarse(),
        }
    }
}

/// Everything the creator draws on.
#[derive(Debug, Clone, PartialEq)]
pub struct HumanPack {
    pub index: PackIndex,
    pub base: HumanBase,
    pub grooms: BTreeMap<String, Groom>,
    pub outfits: BTreeMap<String, Outfit>,
    /// Painted maps the index names, by their path inside the pack.
    pub textures: BTreeMap<String, ackee_asset::ImageData>,
}

impl HumanPack {
    /// Builds the pack from nothing but arithmetic.
    pub fn generate(options: &PackOptions) -> Self {
        let base = HumanBase::generate(&BaseOptions {
            name: options.name.clone(),
            detail: options.detail,
        });
        let grooms: BTreeMap<String, Groom> = hair::library(options.grooms)
            .into_iter()
            .map(|groom| (groom.name.clone(), groom))
            .collect();
        let outfits: BTreeMap<String, Outfit> = outfit::library(&base, options.outfits)
            .into_iter()
            .map(|outfit| (outfit.name.clone(), outfit))
            .collect();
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
            skins: SKIN_PRESETS
                .iter()
                .map(|preset| SkinEntry {
                    name: preset.name.into(),
                    label: preset.label.into(),
                    melanin: preset.melanin,
                    redness: preset.redness,
                    roughness: preset.roughness,
                    texture: None,
                })
                .collect(),
            eyes: EYE_COLOURS
                .iter()
                .map(|(name, colour)| EyeEntry {
                    name: (*name).into(),
                    colour: *colour,
                    texture: None,
                })
                .collect(),
            grooms: hair::STYLES
                .iter()
                .map(|(name, style)| GroomEntry {
                    name: (*name).into(),
                    file: format!("hair/{name}{}", ackhair::SUFFIX),
                    joint: hair::joint_of(*style).into(),
                    always: hair::ALWAYS.contains(name),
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
            parts: Vec::new(),
            credits: Vec::new(),
        };
        Self {
            index,
            base,
            grooms,
            outfits,
            textures: BTreeMap::new(),
        }
    }

    /// The painted skin a preset names, if it has one.
    pub fn skin_texture(&self, preset: &str) -> Option<&ackee_asset::ImageData> {
        let entry = self.index.skins.iter().find(|skin| skin.name == preset)?;
        self.textures.get(entry.texture.as_deref()?)
    }

    /// The painted eye a colour names, if it has one.
    pub fn eye_texture(&self, colour: &str) -> Option<&ackee_asset::ImageData> {
        let entry = self.index.eyes.iter().find(|eye| eye.name == colour)?;
        self.textures.get(entry.texture.as_deref()?)
    }

    /// The grooms a recipe may choose from.
    pub fn groom_names(&self) -> Vec<String> {
        self.grooms.keys().cloned().collect()
    }

    /// The outfits a recipe may choose from.
    pub fn outfit_names(&self) -> Vec<String> {
        self.outfits.keys().cloned().collect()
    }

    /// The grooms every character wears whatever its recipe says: brows and lashes.
    pub fn always_worn(&self) -> Vec<&Groom> {
        self.index
            .grooms
            .iter()
            .filter(|entry| entry.always)
            .filter_map(|entry| self.grooms.get(&entry.name))
            .collect()
    }

    /// Whether a groom of this name is hair that moves, from the style the library gives it.
    /// Grooms the pack has never heard of swing, which is what most hair does.
    pub fn groom_swings(&self, name: &str) -> bool {
        hair::style(name).is_none_or(hair::swings)
    }

    /// The joint a groom rides on, from the index.
    pub fn groom_joint(&self, name: &str) -> &str {
        self.index
            .grooms
            .iter()
            .find(|entry| entry.name == name)
            .map_or("head", |entry| entry.joint.as_str())
    }

    /// Checks a recipe against this pack.
    pub fn validate(&self, recipe: &CharacterRecipe) -> Result<(), RecipeError> {
        recipe.validate(&self.base, &self.groom_names(), &self.outfit_names())
    }

    /// Every file of the pack, by the path it takes inside the pack's directory.
    ///
    /// Writing the pack is writing this map, which is also what makes the pack reproducible:
    /// the bytes are a pure function of the options.
    pub fn files(&self) -> BTreeMap<String, Vec<u8>> {
        let mut files = BTreeMap::new();
        files.insert(
            BASE_FILE.to_owned(),
            ackee_asset::export_glb(&self.base.model),
        );
        for entry in &self.index.grooms {
            if let Some(groom) = self.grooms.get(&entry.name) {
                files.insert(entry.file.clone(), ackhair::encode(groom));
            }
        }
        for entry in &self.index.outfits {
            if let Some(outfit) = self.outfits.get(&entry.name) {
                files.insert(
                    entry.file.clone(),
                    ackee_asset::export_glb(&outfit_model(outfit)),
                );
            }
        }
        for (name, image) in &self.textures {
            files.insert(name.clone(), crate::bake::png(image));
        }
        files.insert(PACK_INDEX.to_owned(), self.index.to_ron().into_bytes());
        files.insert("LICENSES.md".to_owned(), licenses(&self.index).into_bytes());
        files
    }

    /// Writes the pack into a directory, returning each file's path and size.
    pub fn write(&self, root: &Path) -> Result<Vec<(PathBuf, usize)>, PackError> {
        let mut written = Vec::new();
        for (name, bytes) in self.files() {
            let path = root.join(&name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| PackError::Io {
                    path: parent.to_owned(),
                    message: e.to_string(),
                })?;
            }
            std::fs::write(&path, &bytes).map_err(|e| PackError::Io {
                path: path.clone(),
                message: e.to_string(),
            })?;
            written.push((path, bytes.len()));
        }
        Ok(written)
    }

    /// Reads a pack back out of a directory.
    pub fn load(root: &Path) -> Result<Self, PackError> {
        let read = |path: &Path| -> Result<Vec<u8>, PackError> {
            std::fs::read(path).map_err(|e| PackError::Io {
                path: path.to_owned(),
                message: e.to_string(),
            })
        };
        let index_path = root.join(PACK_INDEX);
        let text = String::from_utf8(read(&index_path)?).map_err(|e| PackError::Parse {
            path: index_path.clone(),
            message: e.to_string(),
        })?;
        let index = PackIndex::parse(&text, &index_path)?;

        let base_path = root.join(&index.base);
        let model = ackee_asset::load_gltf_slice(&base_path, &read(&base_path)?).map_err(|e| {
            PackError::Parse {
                path: base_path.clone(),
                message: e.to_string(),
            }
        })?;
        let mut base =
            HumanBase::from_model(index.name.clone(), model).map_err(|e| PackError::Parse {
                path: base_path.clone(),
                message: e.to_string(),
            })?;
        base.parts = index
            .parts
            .iter()
            .map(|entry| crate::base::PartMaterial {
                material: entry.material.clone(),
                template: entry.template,
                base_color: entry.base_color,
                roughness: entry.roughness,
                double_sided: entry.double_sided,
                alpha_cutoff: entry.alpha_cutoff,
                texture: entry.texture.clone().and_then(|name| {
                    let material = base
                        .model
                        .materials
                        .iter()
                        .find(|m| m.name.as_deref() == Some(entry.material.as_str()))?;
                    let slot = material.base_color_texture.as_ref()?.image;
                    Some((name, base.model.images.get(slot)?.image().into_owned()))
                }),
                eye: entry.eye.clone(),
            })
            .collect();
        base.credits = index.credits.clone();

        let mut grooms = BTreeMap::new();
        for entry in &index.grooms {
            let path = root.join(&entry.file);
            let groom = ackhair::decode(&read(&path)?, entry.name.clone()).map_err(|e| {
                PackError::Parse {
                    path: path.clone(),
                    message: e.to_string(),
                }
            })?;
            grooms.insert(entry.name.clone(), groom);
        }

        let mut outfits = BTreeMap::new();
        for entry in &index.outfits {
            let path = root.join(&entry.file);
            let model = ackee_asset::load_gltf_slice(&path, &read(&path)?).map_err(|e| {
                PackError::Parse {
                    path: path.clone(),
                    message: e.to_string(),
                }
            })?;
            if model.primitives.is_empty() {
                return Err(PackError::Parse {
                    path: path.clone(),
                    message: "an outfit is at least one mesh, and this file has none".into(),
                });
            }
            // One piece per primitive, named the way the glTF names it; a region of the index
            // belongs to the piece whose mesh it names.
            let pieces = model
                .primitives
                .iter()
                .enumerate()
                .map(|(index, primitive)| {
                    let name = primitive.name.clone().unwrap_or_else(|| match index {
                        0 => entry.name.clone(),
                        _ => format!("{}_{index}", entry.name),
                    });
                    outfit::OutfitPiece {
                        cloth: entry.cloth.iter().find(|r| r.mesh == name).cloned(),
                        name,
                        mesh: primitive.mesh.clone(),
                        binding: Default::default(),
                    }
                })
                .collect();
            let mut outfit = Outfit {
                name: entry.name.clone(),
                label: entry.label.clone(),
                pieces,
                material: model.materials.first().cloned().unwrap_or_default(),
                hides: Vec::new(),
            };
            outfit::rebind(&base, &mut outfit);
            outfits.insert(entry.name.clone(), outfit);
        }

        let mut textures = BTreeMap::new();
        for name in index
            .skins
            .iter()
            .filter_map(|skin| skin.texture.clone())
            .chain(index.eyes.iter().filter_map(|eye| eye.texture.clone()))
        {
            if textures.contains_key(&name) {
                continue;
            }
            let path = root.join(&name);
            let image = ackee_asset::load_image(&path).map_err(|e| PackError::Parse {
                path: path.clone(),
                message: e.to_string(),
            })?;
            textures.insert(name, image);
        }

        Ok(Self {
            index,
            base,
            grooms,
            outfits,
            textures,
        })
    }
}

/// An outfit as a model of its own, one primitive per piece, which is how it lives in the pack.
fn outfit_model(outfit: &Outfit) -> ackee_asset::ModelData {
    ackee_asset::ModelData {
        primitives: outfit
            .pieces
            .iter()
            .map(|piece| ackee_asset::Primitive {
                mesh: piece.mesh.clone(),
                material: Some(0),
                transform: [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0],
                ],
                name: Some(piece.name.clone()),
                variant_materials: Vec::new(),
            })
            .collect(),
        materials: vec![outfit.material.clone()],
        copyright: Some(crate::base::COPYRIGHT.into()),
        ..Default::default()
    }
}

/// The pack's `LICENSES.md`.
pub fn licenses(index: &PackIndex) -> String {
    let makehuman = !index.credits.is_empty();
    let mut text = String::new();
    text.push_str("# What is in `content/humans`, and where it came from\n\n");
    if makehuman {
        text.push_str(
            "This pack is a processed subset of **MakeHuman's CC0 asset library**, put together \
             by `crates/ackee_engine/examples/make_human_assets`, which is code in this \
             repository. The base mesh, the morph targets, the rig and the skin weights come \
             from MPFB2's copy of MakeHuman's data; the eyes, the teeth, the tongue, the brows, \
             the lashes and the clothes from MakeHuman's system asset pack; the painted skins \
             from the community `skins01` pack; and the fifty-two ARKit expressions from the \
             `faceunits01` pack. **Every one of those was explicitly released as CC0**, which \
             is why they can be here at all.\n\n\
             What this repository adds is the processing: the mesh is turned the right way up \
             and scaled to metres, the sliders are differences between MakeHuman's own macro \
             corners, the skeleton is measured off the shaped figure, the parts are fitted \
             through their `.mhclo` proxies, the maps are cropped and scaled down, and the hair \
             is grown on the scalp by `ackee_character::hair`. All of that is this repository's \
             own work and is likewise released under \
             [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/), so every file below \
             is CC0 whichever half of it you look at: use it for anything, with or without \
             credit.\n\n\
             **MakeHuman's application code is AGPL-3.0 and MPFB's is GPL, and none of either \
             was read or ported.** What `ackee_character::makehuman` implements is six file \
             formats — Wavefront OBJ, `.target`, `.mhclo`, `.mhmat` and two JSON tables — from \
             the data files themselves and from the published description of each. Nothing here \
             downloads anything: `scripts/fetch-makehuman.ps1` and `scripts/fetch-makehuman.sh` \
             fetch the five packs and MPFB2's data directory into `target/makehuman-src/` for \
             whoever wants to rebuild this from source, and they are run by hand.\n\n",
        );
    } else {
        text.push_str(
            "Everything here was generated by \
             `crates/ackee_engine/examples/make_human_assets`, which is code in this \
             repository. Nothing was downloaded, scanned, bought or adapted from anywhere \
             else: the base human is arithmetic, its skin and its eyes are arithmetic, its \
             clothes are offset shells of its own surface and its hair is curves grown on its \
             scalp. Every file below is therefore this repository's own work and is released \
             under [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/): use it for \
             anything, with or without credit.\n\n",
        );
    }
    text.push_str("| File | What it is |\n|---|---|\n");
    let source = match makehuman {
        true => "From MakeHuman's CC0 library, processed here; CC0.",
        false => "Generated and CC0.",
    };
    text.push_str(&format!(
        "| `{}` | The base human: the figure in {} meshes with {} sliders and the fifty-two \
         ARKit expression shapes. {source} |\n",
        index.base,
        index.parts.len() + 1,
        index.sliders.len()
    ));
    for skin in &index.skins {
        if let Some(file) = &skin.texture {
            text.push_str(&format!(
                "| `{file}` | The `{}` skin, painted. From MakeHuman's CC0 library, scaled \
                 down here; CC0. |\n",
                skin.name
            ));
        }
    }
    let mut eyes: Vec<&str> = index
        .eyes
        .iter()
        .filter_map(|eye| eye.texture.as_deref())
        .collect();
    eyes.sort_unstable();
    eyes.dedup();
    for file in eyes {
        text.push_str(&format!(
            "| `{file}` | An eye, painted. From MakeHuman's CC0 library, rewritten here into \
             the chart the eye material reads; CC0. |\n"
        ));
    }
    for groom in &index.grooms {
        text.push_str(&format!(
            "| `{}` | The `{}` groom: guide strands grown on the base's scalp. Generated and \
             CC0. |\n",
            groom.file, groom.name
        ));
    }
    for outfit in &index.outfits {
        text.push_str(&format!(
            "| `{}` | The `{}` outfit, fitted to the base body. {source} |\n",
            outfit.file, outfit.label
        ));
    }
    text.push_str(&format!(
        "| `{PACK_INDEX}` | The index: the sliders with their ranges and panels, the skin \
         presets, the eye colours, the grooms and the outfits. |\n"
    ));
    text.push_str("| `LICENSES.md` | This file. |\n");
    if makehuman {
        text.push_str("\n## Credited in the files this was built from\n\n");
        text.push_str(
            "The `.mhmat` and `.mhclo` headers of the assets used name these copyright \
             holders, who released the work as CC0. They are reproduced because a CC0 \
             dedication does not require credit and giving it anyway costs nothing.\n\n",
        );
        for credit in &index.credits {
            text.push_str(&format!("- {credit}\n"));
        }
        text.push_str(
            "\nThe community packs credit their authors in the pack's own JSON: the painted \
             skins are by *onlytheghosts*, *callharvey3d*, *cutoff3d* and MakeHuman's own \
             system pack; the face units are the `faceunits01` pack. The `olive` skin in \
             particular is *young_african_female* by **callharvey3d** (`skins01`, node 802), \
             which is the sharpest natural young-female skin in the library by measured cheek \
             detail and is what the portrait sample wears. The `skins01`, `faceunits01`, \
             `eyebrows01` and `eyelashes01` packs and MakeHuman's system assets are all CC0 as \
             published on `files2.makehumancommunity.org`.\n\n\
             **No skin in either pack ships a normal, bump or specular map** -- several \
             `.mhmat` files set a `bump` or `normal` shader flag with nothing behind it, and \
             two more name a map in a commented-out line. Anything a character needs beyond a \
             diffuse is therefore generated or derived at bake time: \
             `ackee_character::head` derives a normal and a cavity from the diffuse's own \
             high-frequency luminance, and `ackee_character::skin` and \
             `ackee_character::weave` generate the pore and cloth maps from value noise. Both \
             are CC0 either way.\n",
        );
    } else {
        text.push_str(
            "\n## Bases this pack does not ship\n\n\
             MakeHuman's base mesh and target library and Blender Studio's human base meshes \
             are CC0, and either makes a fine base for the creator. `ackee_character::makehuman` \
             reads MakeHuman's whole library where it is unpacked; \
             `ackee_character::makehuman_import` reads a Wavefront OBJ and a directory of \
             `.target` files through a `*.humanbase.ron` table, which is the smaller door into \
             the same room.\n\n\
             MakeHuman's **application code** is AGPL-3.0 and MPFB's is GPL. None of it was \
             read and none of it was ported into this engine; what the importer implements is \
             file formats, from their documentation.\n",
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_generated_pack_lists_everything_it_holds() {
        let pack = HumanPack::generate(&PackOptions::coarse());
        assert_eq!(pack.index.sliders.len(), 16);
        assert_eq!(pack.index.skins.len(), 6);
        assert_eq!(pack.index.eyes.len(), 6);
        assert_eq!(pack.index.grooms.len(), 6);
        assert_eq!(pack.index.outfits.len(), 3);
        assert_eq!(pack.groom_names().len(), 6);
        assert_eq!(pack.always_worn().len(), 2);
        assert_eq!(pack.groom_joint("bob"), "head");
        let files = pack.files();
        assert!(files.contains_key(BASE_FILE));
        assert!(files.contains_key(PACK_INDEX));
        assert!(files.contains_key("LICENSES.md"));
        assert!(files.contains_key("hair/bob.ackhair"));
        assert!(files.contains_key("outfits/dress.glb"));
        let licences = String::from_utf8(files["LICENSES.md"].clone()).unwrap();
        assert!(licences.contains("CC0"));
        assert!(licences.contains("AGPL-3.0"));
        assert!(licences.contains("| File | What it is |"));
    }

    #[test]
    fn a_pack_written_out_reads_back_as_the_pack_it_was() {
        let pack = HumanPack::generate(&PackOptions::coarse());
        let root = std::env::temp_dir().join("ackee_character_pack_round_trip");
        let _ = std::fs::remove_dir_all(&root);
        pack.write(&root).unwrap();
        let read = HumanPack::load(&root).unwrap();
        assert_eq!(read.index, pack.index);
        assert_eq!(read.groom_names(), pack.groom_names());
        assert_eq!(read.grooms["bob"], pack.grooms["bob"]);
        assert_eq!(read.outfit_names(), pack.outfit_names());
        assert_eq!(read.base.sliders, pack.base.sliders);
        // Every piece comes back under its own name, with the region that names it, and the
        // binding is rebuilt from the two meshes and comes back the same.
        let (read_dress, dress) = (&read.outfits["dress"], &pack.outfits["dress"]);
        let piece_names = |outfit: &Outfit| -> Vec<String> {
            outfit.pieces.iter().map(|p| p.name.clone()).collect()
        };
        assert_eq!(piece_names(read_dress), ["dress", outfit::SKIRT]);
        assert_eq!(piece_names(read_dress), piece_names(dress));
        assert_eq!(read_dress.cloth_regions(), dress.cloth_regions());
        assert_eq!(read_dress.hides, dress.hides);
        for (read_piece, piece) in read_dress.pieces.iter().zip(&dress.pieces) {
            assert_eq!(read_piece.binding, piece.binding);
        }
        // Writing it again writes the same bytes.
        assert_eq!(
            pack.files(),
            HumanPack::generate(&PackOptions::coarse()).files()
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
