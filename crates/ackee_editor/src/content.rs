//! The content browser: the asset directory's folders, scenes, prefabs, models, textures
//! and sounds. Drag prefabs and models into the viewport, textures onto materials.

use std::time::{Duration, Instant};

use ackee_editor_core::Editor;
use ackee_editor_core::assets::{AssetKind, list_directory};
use egui::{Color32, RichText};

use crate::app::{PendingAction, UiState};
use crate::viewport::AssetPayload;

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let root = editor.asset_root().to_path_buf();
    let dir = state
        .content_dir
        .clone()
        .filter(|d| d.starts_with(&root) && d.is_dir())
        .unwrap_or_else(|| root.clone());

    // Breadcrumbs.
    ui.horizontal(|ui| {
        let mut crumb = root.clone();
        let root_name = root
            .file_name()
            .map_or_else(|| "assets".into(), |n| n.to_string_lossy().into_owned());
        if ui.link(root_name).clicked() {
            state.content_dir = Some(root.clone());
        }
        if let Ok(relative) = dir.strip_prefix(&root) {
            for part in relative.components() {
                crumb.push(part);
                ui.label("/");
                if ui.link(part.as_os_str().to_string_lossy()).clicked() {
                    state.content_dir = Some(crumb.clone());
                }
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("Refresh").clicked() {
                state.content_listing = None;
            }
        });
    });
    ui.separator();

    let stale = match &state.content_listing {
        Some((listed, at, _)) => *listed != dir || at.elapsed() > Duration::from_secs(2),
        None => true,
    };
    if stale {
        let entries = list_directory(&dir).unwrap_or_default();
        state.content_listing = Some((dir.clone(), Instant::now(), entries));
    }
    let entries = state
        .content_listing
        .as_ref()
        .map(|(_, _, e)| e.clone())
        .unwrap_or_default();

    let mut action = None;
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                for entry in entries {
                    let (badge, color) = badge(entry.kind);
                    let tile = egui::Button::new(
                        RichText::new(format!("{badge}\n{}", truncate(&entry.name, 16))).size(13.0),
                    )
                    .min_size(egui::vec2(104.0, 58.0))
                    .fill(color.gamma_multiply(0.18))
                    .stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.6)));
                    let response = ui.add(tile).on_hover_text(format!(
                        "{}\n{}{}",
                        entry.name,
                        entry.kind.label(),
                        hint(entry.kind)
                    ));
                    if entry.kind.is_placeable()
                        || matches!(entry.kind, AssetKind::Texture | AssetKind::Material)
                    {
                        response.dnd_set_drag_payload(AssetPayload(entry.path.clone()));
                    }
                    if response.double_clicked() {
                        action = Some(entry.clone());
                    }
                }
            });
        });

    if let Some(entry) = action {
        match entry.kind {
            AssetKind::Folder => state.content_dir = Some(entry.path),
            AssetKind::Scene => {
                if editor.is_editing() {
                    state.pending = Some(PendingAction::OpenScene(entry.path));
                } else {
                    state.error("stop play mode before opening another scene");
                }
            }
            // Both graph kinds go to the graph editor: an animation graph is the same
            // document with pose pins.
            AssetKind::Graph | AssetKind::AnimationGraph => {
                state.pending = Some(PendingAction::OpenGraph(entry.path))
            }
            AssetKind::CharacterRecipe => {
                state.pending = Some(PendingAction::OpenCreator(Some(entry.path)))
            }
            AssetKind::Character => state.pending = Some(PendingAction::OpenModel(entry.path)),
            AssetKind::FaceCapture => {
                // A performance needs a face to play on, so it goes to whatever the Model
                // view is already previewing.
                let relative = entry
                    .path
                    .strip_prefix(editor.asset_root())
                    .unwrap_or(&entry.path)
                    .to_string_lossy()
                    .replace('\\', "/");
                match editor.play_face_performance(&relative, 0.0) {
                    Ok(preview) => {
                        state.model.face_file = relative;
                        state.model.face = Some(preview);
                        state.notify("Playing the performance on the model preview");
                    }
                    Err(error) => state.error(error),
                }
            }
            AssetKind::Prefab | AssetKind::Model | AssetKind::VirtualMesh => {
                let point = editor.placement_point();
                let result = editor.instantiate(&entry.path, point);
                state.report(result);
            }
            AssetKind::Texture => match editor.selection() {
                Some(entity) => {
                    let result = editor.assign_texture(entity, &entry.path);
                    state.report(result);
                }
                None => state.error("select an entity to assign the texture to"),
            },
            AssetKind::Material => match editor.selection() {
                Some(entity) => {
                    let result = editor.assign_material(entity, &entry.path);
                    state.report(result);
                }
                None => state.error("select an entity to assign the material to"),
            },
            _ => {}
        }
    }
}

fn badge(kind: AssetKind) -> (&'static str, Color32) {
    match kind {
        AssetKind::Folder => ("[folder]", Color32::from_rgb(220, 190, 110)),
        AssetKind::Scene => ("[scene]", Color32::from_rgb(120, 200, 140)),
        AssetKind::Prefab => ("[prefab]", Color32::from_rgb(120, 170, 255)),
        AssetKind::Model => ("[model]", Color32::from_rgb(200, 150, 255)),
        AssetKind::VirtualMesh => ("[virtual]", Color32::from_rgb(170, 130, 255)),
        AssetKind::ModelSettings => ("[model cfg]", Color32::from_rgb(180, 170, 210)),
        AssetKind::Material => ("[material]", Color32::from_rgb(230, 200, 120)),
        AssetKind::PhysicsMaterial => ("[physmat]", Color32::from_rgb(160, 210, 120)),
        AssetKind::Character => ("[character]", Color32::from_rgb(235, 175, 150)),
        AssetKind::Ragdoll => ("[ragdoll]", Color32::from_rgb(210, 160, 120)),
        AssetKind::Terrain => ("[terrain]", Color32::from_rgb(140, 190, 110)),
        AssetKind::Foliage => ("[foliage]", Color32::from_rgb(110, 170, 90)),
        AssetKind::Texture => ("[texture]", Color32::from_rgb(240, 150, 110)),
        AssetKind::Sound => ("[sound]", Color32::from_rgb(110, 210, 220)),
        AssetKind::InputMap | AssetKind::InputRecording => {
            ("[input]", Color32::from_rgb(190, 190, 190))
        }
        AssetKind::Graph => ("[graph]", Color32::from_rgb(230, 130, 200)),
        AssetKind::AnimationGraph => ("[animgraph]", Color32::from_rgb(230, 150, 210)),
        AssetKind::Rig => ("[rig]", Color32::from_rgb(200, 180, 140)),
        AssetKind::Retarget => ("[retarget]", Color32::from_rgb(190, 170, 200)),
        AssetKind::FaceCapture => ("[facecap]", Color32::from_rgb(240, 170, 190)),
        AssetKind::FaceMap => ("[facemap]", Color32::from_rgb(220, 160, 180)),
        AssetKind::CharacterRecipe => ("[recipe]", Color32::from_rgb(235, 195, 160)),
        AssetKind::Groom => ("[groom]", Color32::from_rgb(190, 150, 120)),
        AssetKind::Other => ("[file]", Color32::from_rgb(150, 150, 150)),
    }
}

fn hint(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Folder => "\nDouble-click to open",
        AssetKind::Scene => "\nDouble-click to edit",
        AssetKind::Prefab | AssetKind::Model => {
            "\nDrag into the viewport, or double-click to place"
        }
        AssetKind::Texture => "\nDrag onto a material, or double-click to assign to the selection",
        AssetKind::Material => {
            "\nDrag onto a material's file field, or double-click to assign to the selection"
        }
        AssetKind::PhysicsMaterial => "\nDrag onto a collider's material field",
        AssetKind::Ragdoll => "\nName it in an entity's ragdoll field",
        AssetKind::Terrain => "\nName it in an entity's terrain field",
        AssetKind::Foliage => "\nName it in a terrain manifest's grass or trees",
        AssetKind::Graph | AssetKind::AnimationGraph => {
            "\nDouble-click to open in the graph editor"
        }
        AssetKind::Character => "\nDouble-click to inspect and preview it",
        AssetKind::CharacterRecipe => "\nDouble-click to open it in the character creator",
        AssetKind::FaceCapture => "\nDouble-click to play it on the model preview",
        _ => "",
    }
}

fn truncate(name: &str, max: usize) -> String {
    if name.chars().count() <= max {
        name.to_owned()
    } else {
        format!("{}...", name.chars().take(max - 3).collect::<String>())
    }
}
