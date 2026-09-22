//! The character creator without a window: one open `*.creator.ron` with the content pack it
//! draws on, its own undo history, a live preview model and the bake button.
//!
//! A [`CreatorSession`] is a document in the same sense a `GraphDocument` is: it holds a
//! [`CharacterRecipe`] rather than a scene, records every change as an [`Edit::Recipe`] in a
//! history of its own, and only touches the editor's scene when a baked character is placed
//! in it. That keeps the Character tab out of the scene's undo stack, where a slider drag has
//! no business being, and lets the tab be open while the scene is in play mode.
//!
//! **Nothing is clamped.** [`CharacterRecipe::validate`] refuses a slider outside its range by
//! name, and every setter here returns that message unchanged rather than pulling the value
//! back, so what the panel shows is what the recipe would bake.
//!
//! **What the preview is.** [`CreatorSession::preview`] is the morphed body with the hidden
//! triangles taken out and the chosen outfits fitted to it — the first half of [`bake`],
//! stopping before the skin atlas, the levels of detail and the side-cars, which are the
//! expensive half and have no business running once per frame of a slider drag. So the
//! preview has the right shape and the right clothes, and the base's own materials rather
//! than the generated skin and eyes. Hair is guide strands, drawn as gizmo lines by
//! [`crate::gizmos::groom_lines`], because a groom is curves and not a mesh until the
//! renderer expands it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ackee_character::bake::{BakeOptions, BakedCharacter, bake};
use ackee_character::morph;
use ackee_character::outfit::{self, Outfit};
use ackee_character::pack::{PACK_INDEX, SliderEntry};
use ackee_character::recipe::{EyeChoice, HairChoice, SkinChoice};
use ackee_character::sliders::Group;
use ackee_character::{CharacterRecipe, Groom, HumanPack};
use ackee_engine::asset::ModelData;
use ackee_engine::ecs::Entity;
use ackee_engine::scene::format::{AnimatorDesc, CharacterDesc, EntityDesc, TransformDesc};

use crate::Editor;
use crate::history::{Edit, History};

/// Where a pack lives inside a project or beside the engine.
pub const PACK_DIR: &str = "content/humans";

/// The environment variable that names a pack outright, for a project whose content is
/// somewhere neither rule below would look.
pub const PACK_ENV: &str = "ACKEE_HUMAN_PACK";

/// The suffix of a recipe file.
pub use ackee_character::recipe::CREATOR_SUFFIX;

/// Where the creator looked for a pack, in order, so a failure can say so.
pub fn pack_candidates(asset_root: &Path, project: Option<&Path>) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut push = |dir: PathBuf| {
        if !candidates.contains(&dir) {
            candidates.push(dir);
        }
    };
    if let Some(named) = std::env::var_os(PACK_ENV) {
        push(PathBuf::from(named));
    }
    push(asset_root.join(PACK_DIR));
    if let Some(project) = project {
        push(project.join(PACK_DIR));
    }
    // The engine's own pack: walking up finds it for a sample that lives inside the
    // repository, and finds nothing for a project that was copied out of it, which is
    // exactly the difference that matters.
    for start in [Some(asset_root), project].into_iter().flatten() {
        for parent in start.ancestors().skip(1) {
            push(parent.join(PACK_DIR));
        }
    }
    candidates
}

/// The first candidate that holds a `pack.ron`.
pub fn find_pack(asset_root: &Path, project: Option<&Path>) -> Result<PathBuf, String> {
    let candidates = pack_candidates(asset_root, project);
    for dir in &candidates {
        if dir.join(PACK_INDEX).is_file() {
            return Ok(dir.clone());
        }
    }
    let looked: Vec<String> = candidates
        .iter()
        .take(4)
        .map(|dir| format!("`{}`", dir.display()))
        .collect();
    Err(format!(
        "no character pack: there is no `{PACK_INDEX}` in {}, and none above them. Point \
         `{PACK_ENV}` at one, or generate one with the `make_human_assets` example.",
        looked.join(", ")
    ))
}

/// One slider group as the panel draws it: a heading and the sliders under it.
#[derive(Debug, Clone, PartialEq)]
pub struct SliderGroup {
    pub group: Group,
    pub label: &'static str,
    pub sliders: Vec<SliderEntry>,
}

/// What the creator is holding, for a panel or a tool that has to describe it.
#[derive(Debug, Clone, PartialEq)]
pub struct CreatorState {
    /// The recipe's file, relative to the asset root where it is under it.
    pub path: PathBuf,
    pub recipe: CharacterRecipe,
    pub dirty: bool,
    /// The recipe's own complaint, verbatim, or nothing when it would bake.
    pub error: Option<String>,
    pub undo: Option<String>,
    pub redo: Option<String>,
}

/// An open `*.creator.ron` with the pack it draws on.
pub struct CreatorSession {
    pack: HumanPack,
    pack_root: PathBuf,
    recipe: CharacterRecipe,
    path: PathBuf,
    history: History,
    saved_state: u64,
}

impl std::fmt::Debug for CreatorSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatorSession")
            .field("pack", &self.pack_root)
            .field("path", &self.path)
            .field("name", &self.recipe.name)
            .finish_non_exhaustive()
    }
}

impl CreatorSession {
    /// Opens the creator on a project's pack with a new, unnamed recipe.
    ///
    /// The recipe's file is `<name>.creator.ron` at the asset root until it is saved
    /// somewhere else, because that is where a baked character's files go and a recipe
    /// belongs beside what it made.
    pub fn new(asset_root: &Path, project: Option<&Path>) -> Result<Self, String> {
        let pack_root = find_pack(asset_root, project)?;
        Self::with_pack(&pack_root, asset_root.join("new.creator.ron"))
    }

    /// The same on a pack that is already known, which is what the tests and the tools use.
    pub fn with_pack(pack_root: &Path, path: PathBuf) -> Result<Self, String> {
        let pack = HumanPack::load(pack_root).map_err(|e| e.to_string())?;
        let recipe = CharacterRecipe {
            name: "New character".into(),
            ..Default::default()
        };
        let history = History::default();
        let saved_state = history.state_id();
        Ok(Self {
            pack,
            pack_root: pack_root.to_owned(),
            recipe,
            path,
            history,
            saved_state,
        })
    }

    /// Opens a saved recipe. The file is validated against the pack, and a recipe the pack
    /// cannot make is still opened — the panel shows the message so it can be fixed.
    pub fn open(
        asset_root: &Path,
        project: Option<&Path>,
        path: &Path,
    ) -> Result<(Self, Option<String>), String> {
        let pack_root = find_pack(asset_root, project)?;
        let mut session = Self::with_pack(&pack_root, path.to_owned())?;
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        session.recipe = CharacterRecipe::parse(&text, path).map_err(|e| e.to_string())?;
        session.saved_state = session.history.state_id();
        let complaint = session.validate().err();
        Ok((session, complaint))
    }

    pub fn pack(&self) -> &HumanPack {
        &self.pack
    }

    pub fn pack_root(&self) -> &Path {
        &self.pack_root
    }

    pub fn recipe(&self) -> &CharacterRecipe {
        &self.recipe
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn is_dirty(&self) -> bool {
        self.history.state_id() != self.saved_state
    }

    /// What the recipe is wrong about, in the pack's own words.
    pub fn validate(&self) -> Result<(), String> {
        self.pack.validate(&self.recipe).map_err(|e| e.to_string())
    }

    /// Everything a panel or a tool needs to draw the creator.
    pub fn state(&self) -> CreatorState {
        CreatorState {
            path: self.path.clone(),
            recipe: self.recipe.clone(),
            dirty: self.is_dirty(),
            error: self.validate().err(),
            undo: self.history.undo_label().map(str::to_owned),
            redo: self.history.redo_label().map(str::to_owned),
        }
    }

    /// The pack's sliders grouped into the panels they belong in, in the pack's order.
    pub fn slider_groups(&self) -> Vec<SliderGroup> {
        let mut groups: Vec<SliderGroup> = Vec::new();
        for entry in &self.pack.index.sliders {
            match groups.iter_mut().find(|g| g.group == entry.group) {
                Some(group) => group.sliders.push(entry.clone()),
                None => groups.push(SliderGroup {
                    group: entry.group,
                    label: group_label(entry.group),
                    sliders: vec![entry.clone()],
                }),
            }
        }
        groups
    }

    // ----- Editing -----------------------------------------------------------------------

    /// Changes a copy of the recipe and records it as one undo step (merged with the last
    /// while `merge_key` matches). A change the pack refuses is not recorded and the recipe
    /// is left as it was, so the panel never holds a recipe that will not bake.
    pub fn edit(
        &mut self,
        label: &str,
        merge_key: Option<&str>,
        change: impl FnOnce(&mut CharacterRecipe),
    ) -> Result<(), String> {
        let mut after = self.recipe.clone();
        change(&mut after);
        if after == self.recipe {
            return Ok(());
        }
        self.pack.validate(&after).map_err(|e| e.to_string())?;
        let before = std::mem::replace(&mut self.recipe, after.clone());
        self.history.push(
            Edit::Recipe {
                path: self.path.clone(),
                before: Box::new(before),
                after: Box::new(after),
            },
            label,
            merge_key.map(str::to_owned),
        );
        Ok(())
    }

    /// Ends a drag: the next change starts a new undo step.
    pub fn end_interaction(&mut self) {
        self.history.seal();
    }

    pub fn undo(&mut self) -> bool {
        self.step(History::undo)
    }

    pub fn redo(&mut self) -> bool {
        self.step(History::redo)
    }

    fn step(&mut self, pick: fn(&mut History) -> Option<Edit>) -> bool {
        match pick(&mut self.history) {
            Some(Edit::Recipe { after, .. }) => {
                self.recipe = *after;
                true
            }
            _ => false,
        }
    }

    pub fn set_name(&mut self, name: &str) -> Result<(), String> {
        let name = name.to_owned();
        self.edit("Rename character", Some("creator.name"), |recipe| {
            recipe.name = name
        })
    }

    /// Sets one slider. A value outside the slider's range is refused with the slider's name
    /// and its range, and the recipe does not move.
    pub fn set_slider(&mut self, name: &str, value: f32) -> Result<(), String> {
        if self.pack.base.slider(name).is_none() {
            return Err(format!("the base has no slider called `{name}`"));
        }
        let (name, key) = (name.to_owned(), format!("creator.slider.{name}"));
        self.edit("Slider", Some(&key), |recipe| {
            if value == 0.0 {
                recipe.sliders.remove(&name);
            } else {
                recipe.sliders.insert(name, value);
            }
        })
    }

    /// Every slider's value, the ones the recipe leaves out included (they are at zero).
    pub fn slider_values(&self) -> BTreeMap<String, f32> {
        self.pack
            .index
            .sliders
            .iter()
            .map(|entry| {
                (
                    entry.name.clone(),
                    self.recipe
                        .sliders
                        .get(&entry.name)
                        .copied()
                        .unwrap_or_default(),
                )
            })
            .collect()
    }

    /// The skin preset and the two pigment values and the roughness that move off it. A
    /// parameter left out keeps what the recipe had.
    pub fn set_skin(
        &mut self,
        preset: Option<&str>,
        melanin: Option<f32>,
        redness: Option<f32>,
        roughness: Option<f32>,
    ) -> Result<(), String> {
        let preset = preset.map(str::to_owned);
        self.edit("Skin", Some("creator.skin"), |recipe| {
            let skin = SkinChoice {
                preset: preset.unwrap_or_else(|| recipe.skin.preset.clone()),
                melanin: melanin.or(recipe.skin.melanin),
                redness: redness.or(recipe.skin.redness),
                roughness: roughness.or(recipe.skin.roughness),
            };
            recipe.skin = skin;
        })
    }

    /// A named eye colour, or a linear RGB tint for one the pack has not got.
    pub fn set_eyes(&mut self, colour: Option<&str>, tint: Option<[f32; 3]>) -> Result<(), String> {
        let colour = colour.map(str::to_owned);
        self.edit("Eyes", Some("creator.eyes"), |recipe| {
            recipe.eyes = EyeChoice {
                colour: colour.unwrap_or_else(|| recipe.eyes.colour.clone()),
                tint: tint.or(recipe.eyes.tint),
            };
        })
    }

    /// The groom on the head and the colour it fades from and to. No groom takes the hair off.
    pub fn set_hair(
        &mut self,
        groom: Option<&str>,
        root: Option<[f32; 3]>,
        tip: Option<[f32; 3]>,
    ) -> Result<(), String> {
        let groom = groom.map(str::to_owned);
        self.edit("Hair", Some("creator.hair"), |recipe| match groom {
            None => recipe.hair = None,
            Some(groom) => {
                let previous = recipe.hair.clone().unwrap_or_default();
                recipe.hair = Some(HairChoice {
                    groom,
                    root: root.or(previous.root),
                    tip: tip.or(previous.tip),
                });
            }
        })
    }

    /// The outfits worn together, in the order given.
    pub fn set_outfits(&mut self, outfits: &[String]) -> Result<(), String> {
        let outfits = outfits.to_vec();
        self.edit("Outfits", None, |recipe| recipe.outfits = outfits)
    }

    // ----- Files -------------------------------------------------------------------------

    /// Writes the recipe, to `path` when one is given (which becomes the session's file).
    pub fn save(&mut self, path: Option<&Path>) -> Result<PathBuf, String> {
        self.validate()?;
        if let Some(path) = path {
            self.path = path.to_owned();
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
        }
        std::fs::write(&self.path, self.recipe.to_ron())
            .map_err(|e| format!("cannot write `{}`: {e}", self.path.display()))?;
        self.saved_state = self.history.state_id();
        Ok(self.path.clone())
    }

    // ----- The preview -------------------------------------------------------------------

    /// The character as it looks now: the morphed body with what the outfits hide taken out,
    /// and the outfits fitted to it.
    ///
    /// This is the shape [`bake`] starts from, which is the point: the preview and the bake
    /// cannot disagree about what the sliders did.
    pub fn preview(&self) -> Result<ModelData, String> {
        self.validate()?;
        let base = &self.pack.base;
        let morphed = morph::apply(base, &self.recipe.sliders);
        let body_index = base.body_primitive();
        let before = morphed.before[body_index].clone();
        let after = morphed.model.primitives[body_index].mesh.positions.clone();
        let mut model = morphed.model;

        let worn: Vec<&Outfit> = self
            .recipe
            .outfits
            .iter()
            .filter_map(|name| self.pack.outfits.get(name))
            .collect();
        let hidden = outfit::hidden(&worn);
        if !hidden.is_empty() {
            outfit::strip_hidden(&mut model.primitives[body_index].mesh, &hidden);
        }
        let body_mesh = model.primitives[body_index].mesh.clone();
        for outfit in &worn {
            // One primitive per piece, exactly as the bake writes them, so the preview is the
            // character rather than a sketch of it.
            let material = model.materials.len();
            model.materials.push(outfit.material.clone());
            for piece in &outfit.pieces {
                model.primitives.push(ackee_engine::asset::Primitive {
                    mesh: piece.fit(&body_mesh, &before, &after),
                    material: Some(material),
                    transform: [
                        [1.0, 0.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0, 0.0],
                        [0.0, 0.0, 1.0, 0.0],
                        [0.0, 0.0, 0.0, 1.0],
                    ],
                    name: Some(piece.name.clone()),
                    variant_materials: Vec::new(),
                });
            }
        }
        Ok(model)
    }

    /// The grooms the character wears: the one the recipe chose and the ones every character
    /// wears (brows and lashes), by name.
    pub fn grooms(&self) -> Vec<&Groom> {
        let mut grooms = self.pack.always_worn();
        if let Some(hair) = &self.recipe.hair
            && let Some(groom) = self.pack.grooms.get(&hair.groom)
        {
            grooms.push(groom);
        }
        grooms
    }

    // ----- The bake ----------------------------------------------------------------------

    /// Bakes the character. Pure: the same recipe and pack give the same bytes on every run.
    pub fn bake(&self, options: &BakeOptions) -> Result<BakedCharacter, String> {
        bake(&self.pack.base, &self.recipe, &self.pack, options).map_err(|e| e.to_string())
    }
}

fn group_label(group: Group) -> &'static str {
    match group {
        Group::Body => "Body",
        Group::Face => "Face",
    }
}

/// What a bake wrote.
#[derive(Debug, Clone, PartialEq)]
pub struct BakeOutcome {
    /// The name every file shares.
    pub stem: String,
    /// The files written, relative to the asset root, sorted.
    pub files: Vec<PathBuf>,
    /// The `*.character.ron` a scene entity would name.
    pub character: String,
    pub bytes: usize,
    /// The entity the character was placed on, when it was.
    pub entity: Option<Entity>,
}

impl Editor {
    /// Writes a baked character into the asset root and, when `place` is set, puts it in the
    /// open scene as a new entity in one undo step.
    ///
    /// **Only the asset root.** A bake's files name each other by their bare names and a
    /// `*.character.ron` names its model relative to the asset directory, so the whole group
    /// belongs at the root of one; a bake written into a subdirectory would load as a
    /// character whose model is missing. A `into` that is anything else is refused rather
    /// than quietly rewritten.
    ///
    /// The files themselves are not undoable — a `.glb` is not text and the history holds
    /// text — so undo takes the entity back out of the scene and leaves the character on
    /// disk, which is what "delete the entity" means for every other asset too.
    pub fn write_bake(
        &mut self,
        baked: &BakedCharacter,
        into: Option<&Path>,
        place: Option<&str>,
    ) -> Result<BakeOutcome, String> {
        let root = self.asset_root().to_path_buf();
        if let Some(into) = into {
            let asked = ackee_project::normalize(into).unwrap_or_else(|_| into.to_owned());
            let here = ackee_project::normalize(&root).unwrap_or_else(|_| root.clone());
            if asked != here {
                return Err(format!(
                    "a baked character's files name each other by their bare names, so they \
                     go at the asset root (`{}`) and not in `{}`",
                    here.display(),
                    asked.display()
                ));
            }
        }
        let written = baked
            .write(&root)
            .map_err(|e| format!("cannot write the character into `{}`: {e}", root.display()))?;
        let mut files: Vec<PathBuf> = written
            .iter()
            .map(|(path, _)| {
                path.strip_prefix(&root)
                    .unwrap_or(path.as_path())
                    .to_path_buf()
            })
            .collect();
        files.sort();
        let character = format!(
            "{}{}",
            baked.stem,
            ackee_engine::scene::character::CHARACTER_SUFFIX
        );
        let entity = match place {
            Some(name) => Some(self.place_character(&character, name, None)?),
            None => None,
        };
        Ok(BakeOutcome {
            stem: baked.stem.clone(),
            files,
            character,
            bytes: baked.total_bytes(),
            entity: entity.map(|(entity, _)| entity),
        })
    }

    /// Adds an entity wearing a character file to the open scene, as one undo step.
    ///
    /// The entity gets an animator so that the character stands and moves rather than
    /// holding its bind pose: `clip` when one is named, else the character model's first
    /// clip, which for a baked character is `Walk`.
    pub fn place_character(
        &mut self,
        character: &str,
        name: &str,
        clip: Option<&str>,
    ) -> Result<(Entity, Option<String>), String> {
        self.require_editing()?;
        let full = self.asset_root().join(character);
        let asset = ackee_engine::scene::character::CharacterAsset::load(&full)
            .map_err(|e| e.to_string())?;
        asset.validate()?;
        let clip = match clip {
            Some(clip) => Some(clip.to_owned()),
            None => {
                let model = self.asset_root().join(&asset.model);
                ackee_engine::asset::load_gltf(&model)
                    .ok()
                    .and_then(|model| model.animations.first().map(|clip| clip.name.clone()))
            }
        };
        let desc = EntityDesc {
            name: Some(self.unique_name(name)),
            transform: TransformDesc::default(),
            character: Some(CharacterDesc {
                asset: character.replace('\\', "/"),
                variant: None,
                foot_placement: false,
            }),
            animator: Some(AnimatorDesc {
                clip: clip.clone(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let entity = self.create(desc, "Place character")?;
        Ok((entity, clip))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pack_search_looks_in_the_project_before_the_engine() {
        let candidates = pack_candidates(
            Path::new("/games/portrait/assets"),
            Some(Path::new("/games/portrait")),
        );
        let named = candidates
            .iter()
            .position(|c| c == Path::new("/games/portrait/assets/content/humans"));
        let project = candidates
            .iter()
            .position(|c| c == Path::new("/games/portrait/content/humans"));
        assert!(named < project, "{candidates:?}");
        // Walking up reaches the directories above, which is how a sample inside the
        // repository finds the engine's own pack.
        assert!(
            candidates
                .iter()
                .any(|c| c == Path::new("/games/content/humans")),
            "{candidates:?}"
        );
    }
}
