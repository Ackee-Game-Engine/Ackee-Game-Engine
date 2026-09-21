//! `character.*` and `creator.*`: what a model is, a preview of it moving, and the character
//! creator without a window.
//!
//! The Character tab and the Model view in the editor both drive
//! [`ackee_editor_core::character_creator`] and [`ackee_editor_core::model_inspector`], and so
//! do these tools: an assistant that opens the creator, moves a slider and bakes goes through
//! the same code the panel's own sliders do, with the same undo history and the same refusals.
//!
//! The creator's recipe is a document of its own, like a graph, so its undo is its own:
//! `creator.undo` steps the recipe back and leaves the scene alone, and `scene.undo` steps
//! the scene back and leaves the recipe alone. The one place the two meet is `creator.place`,
//! which puts a baked character in the scene and is a scene edit like any other.

use std::path::PathBuf;

use ackee_character::bake::BakeOptions;
use ackee_editor_core::character_creator::CreatorSession;
use ackee_editor_core::model_inspector::ModelInspection;
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::{compact, failed, maybe};
use crate::toolset::{ToolError, ToolOutput, ToolSet};

const RGB: ParamType = ParamType::Array(&ParamType::Number);

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "character.import_report",
        title: "Import report",
        summary: "What `ackee import` says about a model: joints, influences, shapes, sizes \
                  and licences.",
        details: "A `*.character.ron` is followed to its model, so the report is about what \
                  the character actually draws.",
        permission: Permission::Read,
        params: &[Param::required(
            "path",
            ParamType::Path,
            "The model or `*.character.ron`, relative to the asset root",
        )],
        result: "the report: the joint count, the primitives with their influences and \
                 morph targets, the materials and variants, the clips, the textures, the \
                 cooked sizes, the licence and every warning.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "character.inspect",
        title: "Inspect a model",
        summary: "The skeleton, clips, morph targets, primitives, variants, levels of \
                  detail, sockets, grooms and cloth of a model or a character.",
        details: "Name a `path` for a file, or an `entity` for what a scene entity draws.",
        permission: Permission::Read,
        params: &[
            Param::optional(
                "path",
                ParamType::Path,
                "The model or `*.character.ron`, relative to the asset root",
            ),
            Param::optional(
                "entity",
                ParamType::INT,
                "A scene entity's id, in place of `path`",
            ),
        ],
        result: "the model's path, the character it was reached through, the skeleton as a \
                 tree, the clips with their durations, the morph target names, the \
                 primitives, the variants, the levels of detail, the sockets, the grooms, \
                 the cloth regions and the import report's warnings.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "character.preview",
        title: "Preview a model",
        summary: "Poses a model on a preview entity: a clip at a time, morph weights, a \
                  variant and a level of detail.",
        details: "The preview is an entity of the editor's live world, beside the scene and \
                  outside the document, so nothing it does can be saved and the scene never \
                  becomes dirty. Call it with `path` to open a preview, then again with the \
                  settings to change; `close` takes it down.",
        permission: Permission::Read,
        params: &[
            Param::optional(
                "path",
                ParamType::Path,
                "The model or `*.character.ron` to preview; the open preview otherwise",
            ),
            Param::optional(
                "entity",
                ParamType::INT,
                "Preview on this scene entity instead",
            ),
            Param::optional("clip", ParamType::Text, "The clip to pose"),
            Param::optional("time", ParamType::Number, "Where in the clip, in seconds"),
            Param::optional("playing", ParamType::Bool, "Whether the clip runs on"),
            Param::optional(
                "morph",
                ParamType::Text,
                "A morph target to hold at `weight` over whatever the clip does",
            ),
            Param::optional(
                "weight",
                ParamType::Number,
                "What to hold `morph` at; leave it out to release the target",
            ),
            Param::optional(
                "variant",
                ParamType::Text,
                "A `KHR_materials_variants` variant: the outfit",
            ),
            Param::optional(
                "lod",
                ParamType::COUNT,
                "Draw the character's level of detail `lod` instead of the full model",
            ),
            Param::optional("close", ParamType::Bool, "Take the preview down"),
        ],
        result: "what the preview is showing: the model, the clip, the time and duration, \
                 whether it plays, the morph overrides, the variant and the level.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "character.face",
        title: "A face performance",
        summary: "Plays a `*.facecap.ron` on the preview and reports the ARKit weights it \
                  produces.",
        details: "The performance goes through the character's face map, so the answer also \
                  says which of the fifty-two shapes this character cannot make.",
        permission: Permission::Read,
        params: &[
            Param::required(
                "path",
                ParamType::Path,
                "The `*.facecap.ron`, relative to the asset root",
            ),
            Param::optional(
                "time",
                ParamType::Number,
                "Where in the performance, seconds",
            ),
        ],
        result: "the performance's length, the weights at that time by ARKit name (the ones \
                 above zero), the head and eye rotations, and the shapes the character is \
                 missing.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "creator.open",
        title: "Open the creator",
        summary: "Opens the character creator on the project's content pack, with a saved \
                  recipe or a new one.",
        details: "The pack is the project's `content/humans` where it has one, else the \
                  engine's. `ACKEE_HUMAN_PACK` names one outright.",
        permission: Permission::Read,
        params: &[Param::optional(
            "path",
            ParamType::Path,
            "A `*.creator.ron` to open; a new character otherwise",
        )],
        result: "the recipe, the pack's sliders by group with their ranges, its skin \
                 presets, eye colours, grooms and outfits, and any complaint the recipe has.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "creator.state",
        title: "The creator's state",
        summary: "The recipe being edited, whether it is unsaved and what it is wrong about.",
        details: "",
        permission: Permission::Read,
        params: &[],
        result: "the recipe's file, the recipe, whether it is unsaved, the validation error \
                 if any, and the undo and redo labels.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "creator.set_slider",
        title: "Move a slider",
        summary: "Sets one of the base's body or face sliders.",
        details: "A value outside the slider's range is refused with the slider's name and \
                  its range, and the recipe does not move: the creator never quietly clamps.",
        permission: Permission::Edit,
        params: &[
            Param::required("name", ParamType::Text, "The slider, as the pack names it"),
            Param::required("value", ParamType::Number, "Its value, inside its range"),
        ],
        result: "the slider and its value, and the creator's state.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "creator.set_skin",
        title: "Set the skin",
        summary: "Picks a skin preset and moves the pigment and roughness off it.",
        details: "The three numbers each run from 0 to 1; anything left out keeps what the \
                  recipe had.",
        permission: Permission::Edit,
        params: &[
            Param::optional("preset", ParamType::Text, "One of the pack's skin presets"),
            Param::optional("melanin", ParamType::Number, "0 to 1: how dark the skin is"),
            Param::optional("redness", ParamType::Number, "0 to 1: how red it is"),
            Param::optional("roughness", ParamType::Number, "0 to 1: how matte it is"),
        ],
        result: "the creator's state.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "creator.set_eyes",
        title: "Set the eyes",
        summary: "Picks an eye colour by name, or gives one as linear RGB.",
        details: "",
        permission: Permission::Edit,
        params: &[
            Param::optional("colour", ParamType::Text, "One of the pack's eye colours"),
            Param::optional("tint", RGB, "Linear RGB in place of the named colour"),
        ],
        result: "the creator's state.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "creator.set_hair",
        title: "Set the hair",
        summary: "Picks a groom and the colours its strands fade between.",
        details: "Leaving `groom` out takes the hair off; brows and lashes come with the \
                  base whatever this says.",
        permission: Permission::Edit,
        params: &[
            Param::optional("groom", ParamType::Text, "One of the pack's grooms"),
            Param::optional("root", RGB, "Linear RGB at the roots"),
            Param::optional("tip", RGB, "Linear RGB at the tips"),
        ],
        result: "the creator's state.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "creator.set_outfits",
        title: "Set the outfits",
        summary: "Dresses the character in the pack's outfits, worn in the order given.",
        details: "An empty list undresses it.",
        permission: Permission::Edit,
        params: &[Param::required(
            "outfits",
            ParamType::Array(&ParamType::Text),
            "The outfits, as the pack names them",
        )],
        result: "the creator's state.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "creator.undo",
        title: "Undo in the creator",
        summary: "Steps the recipe back one change.",
        details: "The creator's history is its own: this does not touch the scene.",
        permission: Permission::Edit,
        params: &[],
        result: "what was undone, and the creator's state.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "creator.redo",
        title: "Redo in the creator",
        summary: "Steps the recipe forward again.",
        details: "",
        permission: Permission::Edit,
        params: &[],
        result: "what was redone, and the creator's state.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "creator.save",
        title: "Save the recipe",
        summary: "Writes the `*.creator.ron`.",
        details: "A recipe the pack refuses is not written; the message says what is wrong.",
        permission: Permission::Edit,
        params: &[Param::optional(
            "path",
            ParamType::Path,
            "Where to write it, relative to the asset root; where it came from otherwise",
        )],
        result: "the path written.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "creator.bake",
        title: "Bake the character",
        summary: "Turns the recipe into a self-contained character at the asset root.",
        details: "A bake writes a glTF, its levels of detail, a ragdoll, a rig, a retarget \
                  profile, the grooms, the shape and cloth side-cars, a material file per \
                  material the base carries, the maps they name, the recipe and a \
                  `LICENSES.md`, all naming each other by \
                  their bare names — which is why they go at the asset root and nowhere \
                  else. Two bakes of one recipe write the same bytes. The files themselves \
                  are not undoable; `place` is, like any other scene edit.",
        permission: Permission::Edit,
        params: &[
            Param::optional(
                "place",
                ParamType::Text,
                "Also put the character in the scene under this name, as one undo step",
            ),
            Param::optional(
                "small",
                ParamType::Bool,
                "Small maps and one level of detail: a bake a test can afford",
            ),
        ],
        result: "the name the files share, the files written, the `*.character.ron` a scene \
                 entity would name, the total size and the entity it was placed on.",
        read_only: false,
        long_running: true,
    },
    ToolDesc {
        name: "creator.place",
        title: "Place a character",
        summary: "Adds an entity wearing a `*.character.ron` to the open scene.",
        details: "One undo step. The entity gets an animator so the character moves: the \
                  clip named, else the model's first.",
        permission: Permission::Edit,
        params: &[
            Param::required(
                "character",
                ParamType::Path,
                "The `*.character.ron`, relative to the asset root",
            ),
            Param::optional("name", ParamType::Text, "What to call the entity"),
            Param::optional("clip", ParamType::Text, "The clip it starts playing"),
        ],
        result: "the new entity's id and name and the clip it plays.",
        read_only: false,
        long_running: false,
    },
];

/// The `character.*` and `creator.*` tools. The open creator lives here, not in the session:
/// nothing else works on it.
pub struct CharacterTools {
    session: Shared,
    creator: Option<CreatorSession>,
}

impl std::fmt::Debug for CharacterTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CharacterTools")
            .field("creator", &self.creator)
            .finish_non_exhaustive()
    }
}

impl CharacterTools {
    pub fn new(session: Shared) -> Self {
        Self {
            session,
            creator: None,
        }
    }

    fn creator(&mut self) -> Result<&mut CreatorSession, ToolError> {
        self.creator
            .as_mut()
            .ok_or_else(|| ToolError::new("the creator is not open: call `creator.open` first"))
    }

    /// The creator's state as JSON. The state is read out first so that nothing borrows the
    /// creator while the session is asked what the recipe's path is called.
    fn state(&mut self) -> Result<Value, ToolError> {
        let state = self.creator()?.state();
        let path = self.session.borrow().asset_name(&state.path);
        Ok(state_json(&state, path))
    }

    fn open(&mut self, args: &Args) -> Result<ToolOutput, ToolError> {
        let (asset_root, project) = {
            let session = self.session.borrow();
            (
                session.asset_root().to_path_buf(),
                session.project().ok().map(|project| project.dir.clone()),
            )
        };
        let (creator, complaint) = match args.opt_text("path")? {
            Some(relative) => {
                let path = self.session.borrow().asset_path(relative)?;
                failed(CreatorSession::open(&asset_root, project.as_deref(), &path))?
            }
            None => (
                failed(CreatorSession::new(&asset_root, project.as_deref()))?,
                None,
            ),
        };
        self.creator = Some(creator);
        let creator = self.creator.as_ref().expect("just opened");
        let path = self.session.borrow().asset_name(creator.path());
        let pack = creator.pack();
        let groups: Vec<Value> = creator
            .slider_groups()
            .iter()
            .map(|group| {
                json!({
                    "group": group.label,
                    "sliders": group.sliders.iter().map(|slider| json!({
                        "name": slider.name,
                        "label": slider.label,
                        "minimum": slider.minimum,
                        "maximum": slider.maximum,
                        "twoSided": slider.two_sided,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        Ok(ToolOutput::json(compact([
            ("pack", json!(pack.index.name)),
            ("packRoot", json!(creator.pack_root().display().to_string())),
            ("sliderGroups", json!(groups)),
            (
                "skins",
                json!(
                    pack.index
                        .skins
                        .iter()
                        .map(|skin| json!({ "name": skin.name, "label": skin.label }))
                        .collect::<Vec<_>>()
                ),
            ),
            (
                "eyes",
                json!(
                    pack.index
                        .eyes
                        .iter()
                        .map(|eye| eye.name.clone())
                        .collect::<Vec<_>>()
                ),
            ),
            ("grooms", json!(pack.groom_names())),
            ("outfits", json!(pack.outfit_names())),
            ("state", state_json(&creator.state(), path)),
            ("warning", maybe(complaint)),
        ])))
    }

    fn bake(&mut self, args: &Args, ctx: &CallCtx<'_>) -> Result<ToolOutput, ToolError> {
        let place = args.opt_text("place")?.map(str::to_owned);
        let options = if args.bool("small", false)? {
            BakeOptions::small()
        } else {
            BakeOptions::default()
        };
        ctx.progress(0.0, Some(2.0), "morphing and dressing the character");
        let baked = failed(self.creator()?.bake(&options))?;
        ctx.progress(1.0, Some(2.0), "writing the character and its side-cars");
        let outcome = {
            let mut session = self.session.borrow_mut();
            failed(
                session
                    .editor_mut()
                    .write_bake(&baked, None, place.as_deref()),
            )?
        };
        ctx.progress(2.0, Some(2.0), "baked");
        let session = self.session.borrow();
        Ok(ToolOutput::json(compact([
            ("stem", json!(outcome.stem)),
            (
                "files",
                json!(
                    outcome
                        .files
                        .iter()
                        .map(|file| file.to_string_lossy().replace('\\', "/"))
                        .collect::<Vec<_>>()
                ),
            ),
            ("character", json!(outcome.character)),
            ("bytes", json!(outcome.bytes)),
            (
                "entity",
                maybe(
                    outcome
                        .entity
                        .and_then(|entity| session.editor().scene_id(entity)),
                ),
            ),
        ])))
    }
}

impl ToolSet for CharacterTools {
    fn area(&self) -> &'static str {
        "characters"
    }

    fn tools(&self) -> &'static [ToolDesc] {
        TOOLS
    }

    fn call(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
        ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        match desc.name {
            "creator.open" => return self.open(args),
            "creator.bake" => return self.bake(args, ctx),
            _ => {}
        }
        match desc.name {
            "character.import_report" => {
                let mut session = self.session.borrow_mut();
                import_report(&mut session, args)
            }
            "character.inspect" => {
                let mut session = self.session.borrow_mut();
                let inspection = inspect(&mut session, args)?;
                Ok(ToolOutput::json(inspection_json(&inspection)))
            }
            "character.preview" => {
                let mut session = self.session.borrow_mut();
                preview(&mut session, args)
            }
            "character.face" => {
                let mut session = self.session.borrow_mut();
                face(&mut session, args)
            }
            "creator.place" => {
                let mut session = self.session.borrow_mut();
                place(&mut session, args)
            }
            "creator.state" => {
                let state = self.state()?;
                Ok(ToolOutput::json(state))
            }
            "creator.set_slider" => {
                let name = args.text("name")?.to_string();
                let value = args.number("value")? as f32;
                let creator = self.creator()?;
                failed(creator.set_slider(&name, value))?;
                creator.end_interaction();
                let state = self.state()?;
                Ok(ToolOutput::json(json!({
                    "slider": name,
                    "value": value,
                    "state": state,
                })))
            }
            "creator.set_skin" => {
                let preset = args.opt_text("preset")?.map(str::to_owned);
                let melanin = args.opt_number("melanin")?.map(|v| v as f32);
                let redness = args.opt_number("redness")?.map(|v| v as f32);
                let roughness = args.opt_number("roughness")?.map(|v| v as f32);
                let creator = self.creator()?;
                failed(creator.set_skin(preset.as_deref(), melanin, redness, roughness))?;
                creator.end_interaction();
                Ok(ToolOutput::json(self.state()?))
            }
            "creator.set_eyes" => {
                let colour = args.opt_text("colour")?.map(str::to_owned);
                let tint = rgb(args, "tint")?;
                let creator = self.creator()?;
                failed(creator.set_eyes(colour.as_deref(), tint))?;
                creator.end_interaction();
                Ok(ToolOutput::json(self.state()?))
            }
            "creator.set_hair" => {
                let groom = args.opt_text("groom")?.map(str::to_owned);
                let root = rgb(args, "root")?;
                let tip = rgb(args, "tip")?;
                let creator = self.creator()?;
                failed(creator.set_hair(groom.as_deref(), root, tip))?;
                creator.end_interaction();
                Ok(ToolOutput::json(self.state()?))
            }
            "creator.set_outfits" => {
                let outfits: Vec<String> = args
                    .array("outfits")?
                    .iter()
                    .enumerate()
                    .map(|(index, value)| {
                        value.as_str().map(str::to_owned).ok_or_else(|| {
                            ToolError::new(format!("`outfits[{index}]` is not a name"))
                        })
                    })
                    .collect::<Result<_, _>>()?;
                let creator = self.creator()?;
                failed(creator.set_outfits(&outfits))?;
                Ok(ToolOutput::json(self.state()?))
            }
            "creator.undo" | "creator.redo" => {
                let redo = desc.name == "creator.redo";
                let creator = self.creator()?;
                creator.end_interaction();
                let label = if redo {
                    creator.history().redo_label().map(str::to_owned)
                } else {
                    creator.history().undo_label().map(str::to_owned)
                };
                let stepped = if redo { creator.redo() } else { creator.undo() };
                let state = self.state()?;
                Ok(ToolOutput::json(compact([
                    ("applied", maybe(stepped.then_some(label).flatten())),
                    ("state", state),
                ])))
            }
            "creator.save" => {
                let target = match args.opt_text("path")? {
                    Some(relative) => Some(self.session.borrow().asset_path(relative)?),
                    None => None,
                };
                let written = failed(self.creator()?.save(target.as_deref()))?;
                let session = self.session.borrow();
                Ok(ToolOutput::json(json!({
                    "path": session.asset_name(&written),
                })))
            }
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }
}

/// A linear RGB triple from an optional array parameter.
fn rgb(args: &Args, name: &str) -> Result<Option<[f32; 3]>, ToolError> {
    let Some(values) = args.opt_array(name)? else {
        return Ok(None);
    };
    if values.len() != 3 {
        return Err(ToolError::new(format!(
            "`{name}` is [r, g, b], three numbers"
        )));
    }
    let mut rgb = [0.0f32; 3];
    for (index, slot) in rgb.iter_mut().enumerate() {
        *slot = values[index]
            .as_f64()
            .ok_or_else(|| ToolError::new(format!("`{name}[{index}]` is not a number")))?
            as f32;
    }
    Ok(Some(rgb))
}

fn state_json(state: &ackee_editor_core::CreatorState, path: String) -> Value {
    let recipe = serde_json::to_value(&state.recipe).unwrap_or(Value::Null);
    compact([
        ("path", json!(path)),
        ("recipe", recipe),
        ("dirty", json!(state.dirty)),
        ("error", maybe(state.error.clone())),
        ("undo", maybe(state.undo.clone())),
        ("redo", maybe(state.redo.clone())),
    ])
}

fn import_report(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let relative = args.text("path")?.to_string();
    // Reading it is what checks it is under the asset root.
    session.asset_path(&relative)?;
    let inspection = failed(session.editor_mut().inspect_model(&relative))?;
    let report = serde_json::to_value(&inspection.report)
        .map_err(|error| ToolError::new(format!("cannot describe the report: {error}")))?;
    Ok(ToolOutput::json(report))
}

fn inspect(session: &mut Session, args: &Args) -> Result<ModelInspection, ToolError> {
    match (args.opt_text("path")?, args.opt_int("entity")?) {
        (Some(relative), _) => {
            let relative = relative.to_owned();
            session.asset_path(&relative)?;
            failed(session.editor_mut().inspect_model(&relative))
        }
        (None, Some(id)) => {
            let entity = entity_of(session, id)?;
            failed(session.editor_mut().inspect_entity(entity))
        }
        (None, None) => Err(ToolError::new("name a `path` or an `entity`")),
    }
}

fn entity_of(session: &Session, id: i64) -> Result<ackee_engine::ecs::Entity, ToolError> {
    u64::try_from(id)
        .ok()
        .and_then(|id| session.editor().entity_with_scene_id(id))
        .ok_or_else(|| ToolError::new(format!("no entity in this scene has the id {id}")))
}

fn inspection_json(inspection: &ModelInspection) -> Value {
    compact([
        ("model", json!(inspection.model)),
        ("character", maybe(inspection.character.clone())),
        (
            "joints",
            json!(
                inspection
                    .joints
                    .iter()
                    .map(|joint| json!({
                        "index": joint.index,
                        "name": joint.name,
                        "depth": joint.depth,
                    }))
                    .collect::<Vec<_>>()
            ),
        ),
        (
            "clips",
            json!(
                inspection
                    .clips
                    .iter()
                    .map(|clip| json!({
                        "name": clip.name,
                        "duration": clip.duration,
                        "channels": clip.channels,
                        "morphChannels": clip.morph_channels,
                    }))
                    .collect::<Vec<_>>()
            ),
        ),
        ("morphs", json!(inspection.morphs)),
        ("missingArkit", json!(inspection.missing_arkit)),
        (
            "primitives",
            json!(
                inspection
                    .primitives
                    .iter()
                    .map(|primitive| compact([
                        ("name", maybe(primitive.name.clone())),
                        ("vertices", json!(primitive.vertices)),
                        ("triangles", json!(primitive.triangles)),
                        ("material", maybe(primitive.material.clone())),
                        ("variantMaterials", json!(primitive.variant_materials)),
                        ("maxInfluences", json!(primitive.max_influences)),
                        ("morphTargets", json!(primitive.morph_targets)),
                        ("clothVertices", json!(primitive.cloth_vertices)),
                    ]))
                    .collect::<Vec<_>>()
            ),
        ),
        ("variants", json!(inspection.variants)),
        (
            "lods",
            json!(
                inspection
                    .lods
                    .iter()
                    .map(|lod| json!({
                        "level": lod.level,
                        "model": lod.model,
                        "screenHeight": lod.screen_height,
                    }))
                    .collect::<Vec<_>>()
            ),
        ),
        (
            "sockets",
            json!(
                inspection
                    .sockets
                    .iter()
                    .map(|socket| json!({
                        "name": socket.name,
                        "joint": socket.joint,
                        "named": socket.named,
                        "translation": socket.translation,
                        "rotation": socket.rotation,
                    }))
                    .collect::<Vec<_>>()
            ),
        ),
        (
            "grooms",
            json!(
                inspection
                    .grooms
                    .iter()
                    .map(|groom| compact([
                        ("file", json!(groom.file)),
                        ("joint", json!(groom.joint)),
                        ("strands", json!(groom.strands)),
                        ("points", json!(groom.points)),
                        ("error", maybe(groom.error.clone())),
                    ]))
                    .collect::<Vec<_>>()
            ),
        ),
        (
            "cloth",
            json!(
                inspection
                    .cloth
                    .iter()
                    .map(|cloth| json!({
                        "file": cloth.file,
                        "mesh": cloth.mesh,
                        "found": cloth.found,
                        "paintedVertices": cloth.painted_vertices,
                        "painted": cloth.painted,
                    }))
                    .collect::<Vec<_>>()
            ),
        ),
        ("warnings", json!(inspection.report.warnings)),
    ])
}

fn preview(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    if args.bool("close", false)? {
        session.editor_mut().close_preview();
        return Ok(ToolOutput::json(json!({ "open": false })));
    }
    if let Some(relative) = args.opt_text("path")? {
        let relative = relative.to_owned();
        session.asset_path(&relative)?;
        failed(session.editor_mut().open_preview(&relative))?;
    } else if let Some(id) = args.opt_int("entity")? {
        let entity = entity_of(session, id)?;
        failed(session.editor_mut().preview_on(entity))?;
    }
    let clip = args.opt_text("clip")?.map(str::to_owned);
    let time = args.opt_number("time")?.map(|value| value as f32);
    let playing = match args.value("playing")? {
        Some(value) => value.as_bool(),
        None => None,
    };
    if clip.is_some() || time.is_some() || playing.is_some() {
        failed(
            session
                .editor_mut()
                .scrub_preview(clip.as_deref(), time, playing),
        )?;
    }
    if let Some(morph) = args.opt_text("morph")? {
        let morph = morph.to_owned();
        let weight = args.opt_number("weight")?.map(|value| value as f32);
        failed(session.editor_mut().set_preview_morph(&morph, weight))?;
    }
    if let Some(variant) = args.opt_text("variant")? {
        let variant = variant.to_owned();
        failed(session.editor_mut().set_preview_variant(Some(&variant)))?;
    }
    if let Some(lod) = args.opt_int("lod")? {
        failed(
            session
                .editor_mut()
                .set_preview_lod(Some(lod.max(0) as u32)),
        )?;
    }
    let state = session
        .editor()
        .preview_state()
        .ok_or_else(|| ToolError::new("no preview is open: name a `path` or an `entity`"))?;
    let weights = session.editor().preview_morph_weights();
    Ok(ToolOutput::json(compact([
        ("open", json!(true)),
        ("model", json!(state.model)),
        ("character", maybe(state.character)),
        ("clip", maybe(state.clip)),
        ("time", json!(state.time)),
        ("duration", json!(state.duration)),
        ("playing", json!(state.playing)),
        ("variant", maybe(state.variant)),
        ("lod", maybe(state.lod)),
        ("morphOverrides", json!(state.morphs)),
        (
            "morphWeights",
            json!(
                weights
                    .into_iter()
                    .filter(|(_, weight)| *weight != 0.0)
                    .collect::<std::collections::BTreeMap<_, _>>()
            ),
        ),
        ("dirty", json!(session.editor().is_dirty())),
    ])))
}

fn face(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let relative = args.text("path")?.to_string();
    session.asset_path(&relative)?;
    let time = args.opt_number("time")?.unwrap_or(0.0) as f32;
    let preview = failed(session.editor_mut().play_face_performance(&relative, time))?;
    Ok(ToolOutput::json(compact([
        ("path", json!(relative)),
        ("duration", json!(preview.duration)),
        ("time", json!(preview.time)),
        (
            "weights",
            json!(
                preview
                    .weights
                    .iter()
                    .filter(|(_, weight)| **weight != 0.0)
                    .map(|(name, weight)| (name.clone(), *weight))
                    .collect::<std::collections::BTreeMap<_, _>>()
            ),
        ),
        ("missing", json!(preview.missing)),
    ])))
}

fn place(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let character = args.text("character")?.to_string();
    session.asset_path(&character)?;
    let name = args
        .opt_text("name")?
        .map(str::to_owned)
        .unwrap_or_else(|| default_name(&character));
    let clip = args.opt_text("clip")?.map(str::to_owned);
    let (entity, playing) = failed(session.editor_mut().place_character(
        &character,
        &name,
        clip.as_deref(),
    ))?;
    let editor = session.editor();
    Ok(ToolOutput::json(compact([
        ("id", maybe(editor.scene_id(entity))),
        (
            "name",
            maybe(editor.description(entity).and_then(|desc| desc.name)),
        ),
        ("character", json!(character)),
        ("clip", maybe(playing)),
    ])))
}

/// `characters/ada.character.ron` becomes `ada`.
fn default_name(character: &str) -> String {
    let file = PathBuf::from(character);
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned());
    match name {
        Some(name) => name
            .strip_suffix(ackee_engine::scene::character::CHARACTER_SUFFIX)
            .unwrap_or(&name)
            .to_owned(),
        None => "Character".into(),
    }
}
