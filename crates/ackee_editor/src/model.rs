//! The inspector's Model section and the face preview under it.
//!
//! What it shows comes from [`ackee_editor_core::model_inspector`], cached for as long as the
//! path it was read from stays the same: an inspection opens the glTF and walks every vertex
//! of it, which is fine once and not fine once a frame.
//!
//! Everything the section does is a preview: a clip at a time, a morph held at a weight, an
//! outfit variant, a level of detail. None of it touches the document, so scrubbing a clip
//! does not make the scene unsaved.

use std::path::PathBuf;

use ackee_editor_core::Editor;
use ackee_editor_core::gizmos::CharacterGizmos;
use ackee_editor_core::model_inspector::{FacePreview, ModelInspection};
use ackee_editor_core::rig_debugger::RigView;
use egui::{Color32, RichText};

use crate::app::UiState;

/// The Model section's own state.
#[derive(Debug, Default)]
pub struct ModelPanel {
    /// The inspection and the path it was read from.
    pub inspection: Option<(String, Box<ModelInspection>)>,
    /// The joint picked in the skeleton tree, which the gizmo highlights.
    pub selected_joint: Option<usize>,
    /// Which of the character's gizmos are drawn over the scene view.
    pub gizmos: CharacterGizmos,
    /// The face performance being previewed, and where in it.
    pub face: Option<FacePreview>,
    pub face_file: String,
    /// The last refusal, shown under the section.
    pub message: Option<String>,
    /// The rig debugger (Phase 65c): the entity being recorded, the step picked in its list
    /// and which side of it the scene view draws.
    pub rig_debug: Option<RigDebugView>,
}

/// What the rig debugger is showing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RigDebugView {
    pub entity: ackee_engine::ecs::Entity,
    pub step: usize,
    pub view: RigView,
}

impl ModelPanel {
    /// The inspection of `path`, read again when the path changed.
    pub fn inspect(&mut self, editor: &mut Editor, path: &str) -> Option<&ModelInspection> {
        if self.inspection.as_ref().map(|(seen, _)| seen.as_str()) != Some(path) {
            match editor.inspect_model(path) {
                Ok(inspection) => {
                    self.inspection = Some((path.to_owned(), Box::new(inspection)));
                    self.selected_joint = None;
                    self.message = None;
                }
                Err(error) => {
                    self.inspection = None;
                    self.message = Some(error);
                }
            }
        }
        self.inspection
            .as_ref()
            .map(|(_, inspection)| inspection.as_ref())
    }

    pub fn forget(&mut self) {
        self.inspection = None;
        self.selected_joint = None;
        self.face = None;
    }
}

/// The Model section of the inspector, for an entity that draws a character or a glTF mesh.
pub fn model_ui(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, path: &str) {
    let Some(inspection) = state.model.inspect(editor, path) else {
        if let Some(message) = &state.model.message {
            ui.label(RichText::new(message).color(Color32::from_rgb(230, 130, 120)));
        }
        return;
    };
    let inspection = inspection.clone();

    ui.horizontal(|ui| {
        ui.label(RichText::new(&inspection.model).weak());
        if let Some(character) = &inspection.character {
            ui.label(RichText::new(format!("via {character}")).weak());
        }
    });
    ui.label(
        RichText::new(format!(
            "{} joints, {} primitives, {} morph targets, {} clips",
            inspection.report.joints,
            inspection.primitives.len(),
            inspection.morphs.len(),
            inspection.clips.len()
        ))
        .weak(),
    );

    if !inspection.report.warnings.is_empty() {
        egui::CollapsingHeader::new(format!("Warnings ({})", inspection.report.warnings.len()))
            .id_salt("model_warnings")
            .show(ui, |ui| {
                for warning in &inspection.report.warnings {
                    ui.label(RichText::new(warning).color(Color32::from_rgb(230, 190, 120)));
                }
            });
    }

    preview_controls(ui, editor, state, &inspection, path);
    skeleton(ui, editor, state, &inspection);
    primitives(ui, &inspection);
    sockets(ui, &inspection);
    hair_and_cloth(ui, &inspection);
    face_preview(ui, editor, state, &inspection);
    rig_debugger(ui, editor, state, &inspection);

    if let Some(message) = &state.model.message {
        ui.add_space(4.0);
        ui.label(RichText::new(message).color(Color32::from_rgb(230, 130, 120)));
    }
}

fn preview_controls(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    inspection: &ModelInspection,
    path: &str,
) {
    egui::CollapsingHeader::new("Preview")
        .id_salt("model_preview")
        .default_open(true)
        .show(ui, |ui| {
            let open = editor.preview_state();
            ui.horizontal(|ui| {
                if ui
                    .button(if open.is_some() {
                        "Reopen"
                    } else {
                        "Open preview"
                    })
                    .on_hover_text(
                        "Play the model on an entity of its own, beside the scene: nothing \
                         it does is saved",
                    )
                    .clicked()
                {
                    let result = editor.open_preview(path).map(|_| ());
                    state.model.message = result.err();
                }
                if ui
                    .add_enabled(open.is_some(), egui::Button::new("Close"))
                    .clicked()
                {
                    editor.close_preview();
                    state.model.face = None;
                }
            });
            let Some(preview) = editor.preview_state() else {
                return;
            };

            // The clips, with a scrub bar and a play button.
            ui.horizontal(|ui| {
                let current = preview.clip.clone().unwrap_or_else(|| "none".into());
                let mut pick: Option<String> = None;
                egui::ComboBox::from_id_salt("model_clip")
                    .selected_text(&current)
                    .show_ui(ui, |ui| {
                        for clip in &inspection.clips {
                            if ui
                                .selectable_label(clip.name == current, &clip.name)
                                .on_hover_text(format!(
                                    "{:.2} s, {} channels, {} morph channels",
                                    clip.duration, clip.channels, clip.morph_channels
                                ))
                                .clicked()
                            {
                                pick = Some(clip.name.clone());
                            }
                        }
                    });
                if ui
                    .button(if preview.playing { "Pause" } else { "Play" })
                    .clicked()
                {
                    let result = editor
                        .scrub_preview(None, None, Some(!preview.playing))
                        .map(|_| ());
                    state.model.message = result.err();
                }
                if let Some(clip) = pick {
                    let result = editor
                        .scrub_preview(Some(&clip), Some(0.0), None)
                        .map(|_| ());
                    state.model.message = result.err();
                }
            });
            let mut time = preview.time;
            if preview.duration > 0.0
                && ui
                    .add(
                        egui::Slider::new(&mut time, 0.0..=preview.duration)
                            .text("Time")
                            .suffix(" s"),
                    )
                    .changed()
            {
                let result = editor
                    .scrub_preview(None, Some(time), Some(false))
                    .map(|_| ());
                state.model.message = result.err();
            }

            // The outfit and the level of detail.
            if !inspection.variants.is_empty() {
                let current = preview.variant.clone().unwrap_or_else(|| "none".into());
                let mut pick: Option<String> = None;
                egui::ComboBox::from_id_salt("model_variant")
                    .selected_text(&current)
                    .show_ui(ui, |ui| {
                        for variant in &inspection.variants {
                            if ui.selectable_label(*variant == current, variant).clicked() {
                                pick = Some(variant.clone());
                            }
                        }
                    });
                if let Some(variant) = pick {
                    state.model.message = editor.set_preview_variant(Some(&variant)).err();
                }
            }
            if !inspection.lods.is_empty() {
                let mut pick: Option<Option<u32>> = None;
                egui::ComboBox::from_id_salt("model_lod")
                    .selected_text(
                        preview
                            .lod
                            .map_or_else(|| "full".to_owned(), |level| format!("LOD {level}")),
                    )
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(preview.lod.is_none(), "full").clicked() {
                            pick = Some(None);
                        }
                        for lod in &inspection.lods {
                            if lod.level == 0 {
                                continue;
                            }
                            if ui
                                .selectable_label(
                                    preview.lod == Some(lod.level),
                                    format!("LOD {} ({})", lod.level, lod.model),
                                )
                                .clicked()
                            {
                                pick = Some(Some(lod.level));
                            }
                        }
                    });
                if let Some(level) = pick {
                    state.model.message = editor.set_preview_lod(level).err();
                }
            }

            // The morph sliders, over whatever the clip does.
            if !inspection.morphs.is_empty() {
                egui::CollapsingHeader::new(format!("Shapes ({})", inspection.morphs.len()))
                    .id_salt("model_morphs")
                    .show(ui, |ui| {
                        let mut changed: Option<(String, f32)> = None;
                        for name in &inspection.morphs {
                            let mut weight = preview.morphs.get(name).copied().unwrap_or_default();
                            if ui
                                .add(egui::Slider::new(&mut weight, 0.0..=1.0).text(name))
                                .changed()
                            {
                                changed = Some((name.clone(), weight));
                            }
                        }
                        if let Some((name, weight)) = changed {
                            state.model.message =
                                editor.set_preview_morph(&name, Some(weight)).err();
                        }
                    });
            }
            if !inspection.missing_arkit.is_empty() {
                ui.label(
                    RichText::new(format!(
                        "{} of the 52 ARKit shapes are missing",
                        inspection.missing_arkit.len()
                    ))
                    .weak(),
                );
            }
        });
}

fn skeleton(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    inspection: &ModelInspection,
) {
    if inspection.joints.is_empty() {
        return;
    }
    egui::CollapsingHeader::new(format!("Skeleton ({})", inspection.joints.len()))
        .id_salt("model_skeleton")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut state.model.gizmos.skeleton, "Bones");
                ui.checkbox(&mut state.model.gizmos.sockets, "Sockets");
                ui.checkbox(&mut state.model.gizmos.rig, "IK");
                ui.checkbox(&mut state.model.gizmos.hair, "Hair");
            });
            let _ = editor;
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .show(ui, |ui| {
                    for joint in &inspection.joints {
                        let picked = state.model.selected_joint == Some(joint.index);
                        let label = format!("{}{}", "  ".repeat(joint.depth), joint.name);
                        if ui.selectable_label(picked, label).clicked() {
                            state.model.selected_joint =
                                if picked { None } else { Some(joint.index) };
                        }
                    }
                });
        });
}

fn primitives(ui: &mut egui::Ui, inspection: &ModelInspection) {
    egui::CollapsingHeader::new(format!("Primitives ({})", inspection.primitives.len()))
        .id_salt("model_primitives")
        .show(ui, |ui| {
            for primitive in &inspection.primitives {
                let name = primitive.name.clone().unwrap_or_else(|| "unnamed".into());
                ui.label(format!(
                    "{name}: {} vertices, {} triangles, {} — {} influences, {} shapes",
                    primitive.vertices,
                    primitive.triangles,
                    primitive
                        .material
                        .clone()
                        .unwrap_or_else(|| "default material".into()),
                    primitive.max_influences,
                    primitive.morph_targets,
                ));
                for (variant, material) in &primitive.variant_materials {
                    ui.label(RichText::new(format!("    {variant} -> {material}")).weak());
                }
            }
        });
}

fn sockets(ui: &mut egui::Ui, inspection: &ModelInspection) {
    if inspection.sockets.is_empty() {
        return;
    }
    egui::CollapsingHeader::new(format!("Sockets ({})", inspection.sockets.len()))
        .id_salt("model_sockets")
        .show(ui, |ui| {
            for socket in &inspection.sockets {
                let what = if socket.named {
                    "named by the character"
                } else {
                    "a joint nothing is skinned to"
                };
                ui.label(format!("{} on {} ({what})", socket.name, socket.joint));
            }
        });
}

fn hair_and_cloth(ui: &mut egui::Ui, inspection: &ModelInspection) {
    if !inspection.grooms.is_empty() {
        egui::CollapsingHeader::new(format!("Hair ({})", inspection.grooms.len()))
            .id_salt("model_hair")
            .show(ui, |ui| {
                for groom in &inspection.grooms {
                    match &groom.error {
                        Some(error) => ui.label(
                            RichText::new(format!("{}: {error}", groom.file))
                                .color(Color32::from_rgb(230, 130, 120)),
                        ),
                        None => ui.label(format!(
                            "{} on {}: {} strands, {} points",
                            groom.file, groom.joint, groom.strands, groom.points
                        )),
                    };
                }
            });
    }
    if !inspection.cloth.is_empty() {
        egui::CollapsingHeader::new(format!("Cloth ({})", inspection.cloth.len()))
            .id_salt("model_cloth")
            .show(ui, |ui| {
                for cloth in &inspection.cloth {
                    let text = if !cloth.found {
                        format!("{}: the model has no mesh `{}`", cloth.file, cloth.mesh)
                    } else if cloth.painted {
                        format!(
                            "{}: {} of its vertices are painted free",
                            cloth.mesh, cloth.painted_vertices
                        )
                    } else {
                        format!("{}: unpainted, so the whole mesh simulates", cloth.mesh)
                    };
                    ui.label(text);
                }
            });
    }
}

fn face_preview(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    inspection: &ModelInspection,
) {
    if inspection.morphs.is_empty() {
        return;
    }
    egui::CollapsingHeader::new("Face performance")
        .id_salt("model_face")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("File");
                ui.text_edit_singleline(&mut state.model.face_file);
                if ui.button("Play").clicked() {
                    let file = state.model.face_file.clone();
                    match editor.play_face_performance(&file, 0.0) {
                        Ok(preview) => {
                            state.model.face = Some(preview);
                            state.model.message = None;
                        }
                        Err(error) => state.model.message = Some(error),
                    }
                }
            });
            let Some(face) = state.model.face.clone() else {
                return;
            };
            let mut time = face.time;
            if face.duration > 0.0
                && ui
                    .add(
                        egui::Slider::new(&mut time, 0.0..=face.duration)
                            .text("Time")
                            .suffix(" s"),
                    )
                    .changed()
            {
                let file = face.path.clone();
                match editor.play_face_performance(&file, time) {
                    Ok(preview) => state.model.face = Some(preview),
                    Err(error) => state.model.message = Some(error),
                }
            }
            let driven: Vec<&String> = face
                .weights
                .iter()
                .filter(|(_, weight)| **weight > 0.01)
                .map(|(name, _)| name)
                .collect();
            ui.label(RichText::new(format!("{} shapes above zero", driven.len())).weak());
            if !face.missing.is_empty() {
                ui.label(
                    RichText::new(format!(
                        "this character cannot make {}: {}",
                        face.missing.len(),
                        face.missing.join(", ")
                    ))
                    .color(Color32::from_rgb(230, 190, 120)),
                );
            }
        });
}

/// The rig debugger: while it records, what each rig node of the selected character's graph
/// and its full-body effectors did on the last tick, one row per step, with the step picked
/// drawn over the scene before or after it.
fn rig_debugger(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    inspection: &ModelInspection,
) {
    if inspection.joints.is_empty() {
        return;
    }
    let Some(entity) = editor.selection() else {
        return;
    };
    egui::CollapsingHeader::new("Rig debugger")
        .id_salt("model_rig_debugger")
        .show(ui, |ui| {
            let recording = state
                .model
                .rig_debug
                .is_some_and(|debug| debug.entity == entity);
            let mut record = recording;
            ui.checkbox(&mut record, "Record what the rig does");
            if record != recording {
                if let Some(previous) = state.model.rig_debug.take() {
                    editor.record_rig(previous.entity, false);
                }
                if record {
                    if editor.record_rig(entity, true) {
                        state.model.rig_debug = Some(RigDebugView {
                            entity,
                            step: 0,
                            view: RigView::After,
                        });
                    } else {
                        state.model.message =
                            Some("this entity has no animation graph, rig or humanoid skeleton to record".into());
                    }
                }
            }
            let Some(mut debug) = state.model.rig_debug.filter(|d| d.entity == entity) else {
                ui.label(
                    RichText::new("Plays the scene to see the rig nodes and effectors at work.")
                        .weak(),
                );
                return;
            };
            let steps = editor.rig_debug_summary(entity);
            if steps.is_empty() {
                ui.label(RichText::new("No rig node ran on the last tick.").weak());
            }
            for (index, step) in steps.iter().enumerate() {
                let node = match step.node {
                    0 => "gameplay".to_owned(),
                    node => format!("node {node}"),
                };
                let text = format!(
                    "{}  ·  {node}  ·  moved {:.3} m{}",
                    step.kind,
                    step.moved,
                    if step.effectors > 0 {
                        format!("  ·  missed by {:.3} m", step.worst_miss)
                    } else {
                        String::new()
                    }
                );
                if ui.selectable_label(debug.step == index, text).clicked() {
                    debug.step = index;
                }
            }
            ui.horizontal(|ui| {
                ui.radio_value(&mut debug.view, RigView::Before, "Before");
                ui.radio_value(&mut debug.view, RigView::After, "After");
            });
            state.model.rig_debug = Some(debug);
        });
}

/// What the inspector's Model section is about for an entity, if anything: its character
/// file, else its glTF mesh.
pub fn model_path_of(editor: &Editor, entity: ackee_engine::ecs::Entity) -> Option<String> {
    let desc = editor.description(entity)?;
    match (desc.character, desc.mesh) {
        (Some(character), _) => Some(character.asset),
        (None, Some(ackee_engine::scene::format::MeshDesc::Gltf(path))) => Some(path),
        _ => None,
    }
}

/// The recipe a character was baked from, for "Edit in the creator".
pub fn recipe_of(editor: &Editor, character: &str) -> Option<PathBuf> {
    ackee_editor_core::model_inspector::recipe_of(editor.asset_root(), character)
}
