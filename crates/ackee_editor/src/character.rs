//! The Character tab: the character creator's panel.
//!
//! The panel holds nothing but the open [`CreatorSession`] and the widgets' own scratch
//! strings. Every change goes through the session, which is the same code the `creator.*`
//! tools drive, so a slider moved here and a slider moved by an assistant land in one undo
//! history and are refused for the same reasons.
//!
//! The preview is the viewport's, not a second renderer: baking places the character in the
//! scene, and while the creator is open the morphed body is drawn through the Model view's
//! preview entity.

use std::path::PathBuf;

use ackee_editor_core::Editor;
use ackee_editor_core::character_creator::{CreatorSession, SliderGroup};
use egui::{Color32, RichText};

use crate::app::UiState;

/// The Character tab's own state: the session and the fields around it.
#[derive(Default)]
pub struct CharacterPanel {
    pub session: Option<CreatorSession>,
    /// The name field while it is being typed, so a half-typed name is not a rename a frame.
    name: Option<String>,
    /// What opening or baking last said.
    pub message: Option<(String, bool)>,
    /// Where `Save recipe` writes, relative to the asset root.
    save_as: String,
    /// The last bake's files, for the panel to list.
    baked: Vec<PathBuf>,
}

impl std::fmt::Debug for CharacterPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CharacterPanel")
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

impl CharacterPanel {
    /// Opens the creator on a recipe, or on a new character when `path` is none.
    pub fn open(&mut self, editor: &Editor, path: Option<&std::path::Path>) {
        let asset_root = editor.asset_root().to_path_buf();
        let project = editor.project().map(|project| project.dir.clone());
        let opened = match path {
            Some(path) => CreatorSession::open(&asset_root, project.as_deref(), path),
            None => {
                CreatorSession::new(&asset_root, project.as_deref()).map(|session| (session, None))
            }
        };
        match opened {
            Ok((session, complaint)) => {
                self.save_as = session
                    .path()
                    .strip_prefix(&asset_root)
                    .unwrap_or(session.path())
                    .to_string_lossy()
                    .replace('\\', "/");
                self.name = None;
                self.baked.clear();
                self.message = complaint.map(|text| (text, true));
                self.session = Some(session);
            }
            Err(error) => {
                self.session = None;
                self.message = Some((error, true));
            }
        }
    }
}

pub fn panel(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    if state.character.session.is_none() {
        ui.label(
            RichText::new(
                "The character creator builds a human from a content pack: body and face \
                 sliders, a skin, eyes, hair and outfits, baked into a character a scene can \
                 wear.",
            )
            .weak(),
        );
        ui.add_space(6.0);
        if ui.button("New character").clicked() {
            state.character.open(editor, None);
        }
        if let Some((message, bad)) = &state.character.message {
            ui.add_space(6.0);
            ui.label(if *bad {
                RichText::new(message).color(Color32::from_rgb(230, 130, 120))
            } else {
                RichText::new(message).weak()
            });
        }
        return;
    }

    // The header: the name, the pack and undo/redo.
    let mut close = false;
    let mut rename: Option<String> = None;
    let mut undo = false;
    let mut redo = false;
    let mut save = false;
    let mut bake = false;
    let mut place = false;
    {
        let session = state.character.session.as_ref().expect("open");
        let recipe = session.recipe();
        ui.horizontal(|ui| {
            ui.label("Name");
            let buffer = state
                .character
                .name
                .get_or_insert_with(|| recipe.name.clone());
            if ui.text_edit_singleline(buffer).lost_focus() {
                rename = Some(buffer.clone());
            }
            if ui.small_button("Close").clicked() {
                close = true;
            }
        });
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "Pack: {} ({})",
                    session.pack().index.name,
                    session.pack_root().display()
                ))
                .weak(),
            );
        });
        ui.horizontal(|ui| {
            let history = session.history();
            let undo_label = history.undo_label().unwrap_or("nothing");
            let redo_label = history.redo_label().unwrap_or("nothing");
            if ui
                .add_enabled(history.undo_label().is_some(), egui::Button::new("Undo"))
                .on_hover_text(format!("Undo {undo_label}"))
                .clicked()
            {
                undo = true;
            }
            if ui
                .add_enabled(history.redo_label().is_some(), egui::Button::new("Redo"))
                .on_hover_text(format!("Redo {redo_label}"))
                .clicked()
            {
                redo = true;
            }
            if session.is_dirty() {
                ui.label(RichText::new("unsaved").weak());
            }
        });
    }
    if close {
        state.character.session = None;
        return;
    }
    if let Some(name) = rename {
        let result = state
            .character
            .session
            .as_mut()
            .expect("open")
            .set_name(&name);
        report(state, result);
    }
    if undo {
        let session = state.character.session.as_mut().expect("open");
        session.end_interaction();
        session.undo();
        state.character.name = None;
    }
    if redo {
        let session = state.character.session.as_mut().expect("open");
        session.end_interaction();
        session.redo();
        state.character.name = None;
    }

    ui.separator();
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            sliders(ui, state);
            ui.separator();
            skin(ui, state);
            ui.separator();
            eyes(ui, state);
            ui.separator();
            hair(ui, state);
            ui.separator();
            outfits(ui, state);
            ui.separator();

            ui.horizontal(|ui| {
                ui.label("Recipe");
                ui.text_edit_singleline(&mut state.character.save_as);
                if ui.button("Save recipe").clicked() {
                    save = true;
                }
            });
            ui.horizontal(|ui| {
                if ui
                    .button("Bake character")
                    .on_hover_text(
                        "Write a self-contained character at the asset root: the glTF, its \
                         levels of detail, a ragdoll, a rig, a retarget profile, the grooms, \
                         the side-cars and the materials",
                    )
                    .clicked()
                {
                    bake = true;
                }
                if ui
                    .button("Bake and place")
                    .on_hover_text("The same, and put the character in the open scene")
                    .clicked()
                {
                    place = true;
                }
            });

            // The validation line: the recipe's own complaint, verbatim.
            if let Some(session) = &state.character.session
                && let Err(error) = session.validate()
            {
                ui.add_space(4.0);
                ui.label(RichText::new(error).color(Color32::from_rgb(230, 130, 120)));
            }
            if let Some((message, bad)) = &state.character.message {
                ui.add_space(4.0);
                ui.label(if *bad {
                    RichText::new(message).color(Color32::from_rgb(230, 130, 120))
                } else {
                    RichText::new(message).weak()
                });
            }
            if !state.character.baked.is_empty() {
                egui::CollapsingHeader::new(format!(
                    "Baked files ({})",
                    state.character.baked.len()
                ))
                .id_salt("creator_baked")
                .show(ui, |ui| {
                    for file in &state.character.baked {
                        ui.label(RichText::new(file.to_string_lossy()).weak());
                    }
                });
            }
        });

    if save {
        let target = editor.asset_root().join(&state.character.save_as);
        let result = state
            .character
            .session
            .as_mut()
            .expect("open")
            .save(Some(&target));
        match result {
            Ok(path) => {
                state.character.message = Some((format!("Saved {}", path.display()), false))
            }
            Err(error) => state.character.message = Some((error, true)),
        }
    }
    if bake || place {
        run_bake(editor, state, place);
    }
}

fn run_bake(editor: &mut Editor, state: &mut UiState, place: bool) {
    use ackee_character::bake::BakeOptions;

    let session = state.character.session.as_ref().expect("open");
    let name = session.recipe().name.clone();
    let baked = match session.bake(&BakeOptions::default()) {
        Ok(baked) => baked,
        Err(error) => {
            state.character.message = Some((error, true));
            return;
        }
    };
    let placed = place.then_some(name.as_str());
    match editor.write_bake(&baked, None, placed) {
        Ok(outcome) => {
            state.character.baked = outcome.files.clone();
            state.character.message = Some((
                format!(
                    "Baked {} into {} files ({:.2} MiB){}",
                    outcome.stem,
                    outcome.files.len(),
                    outcome.bytes as f32 / (1024.0 * 1024.0),
                    if outcome.entity.is_some() {
                        ", placed in the scene"
                    } else {
                        ""
                    }
                ),
                false,
            ));
        }
        Err(error) => state.character.message = Some((error, true)),
    }
}

fn sliders(ui: &mut egui::Ui, state: &mut UiState) {
    let groups: Vec<SliderGroup> = state
        .character
        .session
        .as_ref()
        .expect("open")
        .slider_groups();
    let mut changed: Option<(String, f32)> = None;
    let mut released = false;
    for group in &groups {
        egui::CollapsingHeader::new(group.label)
            .id_salt(format!("creator_group_{}", group.label))
            .default_open(true)
            .show(ui, |ui| {
                for entry in &group.sliders {
                    let session = state.character.session.as_ref().expect("open");
                    let mut value = session
                        .recipe()
                        .sliders
                        .get(&entry.name)
                        .copied()
                        .unwrap_or_default();
                    let response = ui.add(
                        egui::Slider::new(&mut value, entry.minimum..=entry.maximum)
                            .text(&entry.label),
                    );
                    if response.changed() {
                        changed = Some((entry.name.clone(), value));
                    }
                    if response.drag_stopped() || response.lost_focus() {
                        released = true;
                    }
                }
            });
    }
    if let Some((name, value)) = changed {
        let result = state
            .character
            .session
            .as_mut()
            .expect("open")
            .set_slider(&name, value);
        report(state, result);
    }
    if released {
        state
            .character
            .session
            .as_mut()
            .expect("open")
            .end_interaction();
    }
}

fn skin(ui: &mut egui::Ui, state: &mut UiState) {
    let session = state.character.session.as_ref().expect("open");
    let presets: Vec<(String, String)> = session
        .pack()
        .index
        .skins
        .iter()
        .map(|skin| (skin.name.clone(), skin.label.clone()))
        .collect();
    let choice = session.recipe().skin.clone();
    let settings = choice.settings();
    let mut preset = choice.preset.clone();
    let mut melanin = choice
        .melanin
        .or_else(|| settings.as_ref().map(|s| s.melanin))
        .unwrap_or(0.5);
    let mut redness = choice
        .redness
        .or_else(|| settings.as_ref().map(|s| s.redness))
        .unwrap_or(0.5);
    let mut roughness = choice
        .roughness
        .or_else(|| settings.as_ref().map(|s| s.roughness))
        .unwrap_or(0.5);
    let mut changed = false;

    ui.label(RichText::new("Skin").strong());
    egui::ComboBox::from_id_salt("creator_skin")
        .selected_text(
            presets
                .iter()
                .find(|(name, _)| *name == preset)
                .map(|(_, label)| label.clone())
                .unwrap_or_else(|| preset.clone()),
        )
        .show_ui(ui, |ui| {
            for (name, label) in &presets {
                if ui.selectable_label(*name == preset, label).clicked() {
                    preset = name.clone();
                    changed = true;
                }
            }
        });
    changed |= ui
        .add(egui::Slider::new(&mut melanin, 0.0..=1.0).text("Melanin"))
        .changed();
    changed |= ui
        .add(egui::Slider::new(&mut redness, 0.0..=1.0).text("Redness"))
        .changed();
    changed |= ui
        .add(egui::Slider::new(&mut roughness, 0.0..=1.0).text("Roughness"))
        .changed();
    if changed {
        let result = state.character.session.as_mut().expect("open").set_skin(
            Some(&preset),
            Some(melanin),
            Some(redness),
            Some(roughness),
        );
        report(state, result);
    }
}

fn eyes(ui: &mut egui::Ui, state: &mut UiState) {
    let session = state.character.session.as_ref().expect("open");
    let colours: Vec<(String, [f32; 3])> = session
        .pack()
        .index
        .eyes
        .iter()
        .map(|eye| (eye.name.clone(), eye.colour))
        .collect();
    let current = session.recipe().eyes.colour.clone();
    let mut picked: Option<String> = None;

    ui.label(RichText::new("Eyes").strong());
    ui.horizontal_wrapped(|ui| {
        for (name, colour) in &colours {
            let rgb = Color32::from_rgb(
                (colour[0].clamp(0.0, 1.0).sqrt() * 255.0) as u8,
                (colour[1].clamp(0.0, 1.0).sqrt() * 255.0) as u8,
                (colour[2].clamp(0.0, 1.0).sqrt() * 255.0) as u8,
            );
            let swatch = egui::Button::new(RichText::new(name).size(12.0))
                .fill(rgb.gamma_multiply(0.7))
                .stroke(egui::Stroke::new(
                    if *name == current { 2.0 } else { 1.0 },
                    Color32::WHITE,
                ));
            if ui.add(swatch).clicked() {
                picked = Some(name.clone());
            }
        }
    });
    if let Some(name) = picked {
        let result = state
            .character
            .session
            .as_mut()
            .expect("open")
            .set_eyes(Some(&name), None);
        report(state, result);
    }
}

fn hair(ui: &mut egui::Ui, state: &mut UiState) {
    let session = state.character.session.as_ref().expect("open");
    let grooms = session.pack().groom_names();
    let choice = session.recipe().hair.clone();
    let current = choice.as_ref().map(|hair| hair.groom.clone());
    let mut picked: Option<Option<String>> = None;
    let mut root = choice
        .as_ref()
        .and_then(|hair| hair.root)
        .unwrap_or([0.06, 0.03, 0.02]);
    let mut tip = choice
        .as_ref()
        .and_then(|hair| hair.tip)
        .unwrap_or([0.12, 0.07, 0.04]);
    let mut recoloured = false;

    ui.label(RichText::new("Hair").strong());
    egui::ComboBox::from_id_salt("creator_hair")
        .selected_text(current.clone().unwrap_or_else(|| "none".into()))
        .show_ui(ui, |ui| {
            if ui.selectable_label(current.is_none(), "none").clicked() {
                picked = Some(None);
            }
            for groom in &grooms {
                if ui
                    .selectable_label(current.as_deref() == Some(groom.as_str()), groom)
                    .clicked()
                {
                    picked = Some(Some(groom.clone()));
                }
            }
        });
    if current.is_some() {
        ui.horizontal(|ui| {
            ui.label("Roots");
            recoloured |= ui.color_edit_button_rgb(&mut root).changed();
            ui.label("Tips");
            recoloured |= ui.color_edit_button_rgb(&mut tip).changed();
        });
    }
    if let Some(groom) = picked {
        let result =
            state
                .character
                .session
                .as_mut()
                .expect("open")
                .set_hair(groom.as_deref(), None, None);
        report(state, result);
    } else if recoloured && let Some(groom) = current {
        let result = state.character.session.as_mut().expect("open").set_hair(
            Some(&groom),
            Some(root),
            Some(tip),
        );
        report(state, result);
    }
}

fn outfits(ui: &mut egui::Ui, state: &mut UiState) {
    let session = state.character.session.as_ref().expect("open");
    let available = session.pack().outfit_names();
    let mut worn = session.recipe().outfits.clone();
    let mut changed = false;

    ui.label(RichText::new("Outfits").strong());
    for name in &available {
        let mut on = worn.contains(name);
        if ui.checkbox(&mut on, name).changed() {
            changed = true;
            if on {
                worn.push(name.clone());
            } else {
                worn.retain(|outfit| outfit != name);
            }
        }
    }
    if changed {
        let result = state
            .character
            .session
            .as_mut()
            .expect("open")
            .set_outfits(&worn);
        report(state, result);
    }
}

/// Puts a refusal on the panel's own line rather than in the notice bar: the creator refuses
/// things often enough (a slider out of range) that a toast would be noise.
fn report(state: &mut UiState, result: Result<(), String>) {
    state.character.message = match result {
        Ok(()) => None,
        Err(error) => Some((error, true)),
    };
}
