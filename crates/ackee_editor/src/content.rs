//! The content browser: the asset directory's folders, scenes, prefabs, models, textures
//! and sounds. Drag prefabs and models into the viewport, textures onto materials.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ackee_editor_core::Editor;
use ackee_editor_core::assets::{AssetEntry, AssetKind, list_directory};
use egui::{Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Vec2};

use crate::app::{PendingAction, UiState};
use crate::icons::{self, Icon};
use crate::theme;
use crate::viewport::AssetPayload;
use crate::widgets;

/// A tile: a thumbnail over a name and a kind.
const TILE: Vec2 = Vec2::new(92.0, 104.0);
const THUMBNAIL: f32 = 62.0;

/// The kinds the chips above the grid filter by. Folders always show, so a filter never
/// hides the way to the assets it is looking for.
const FILTERS: [(&str, &[AssetKind]); 7] = [
    ("Models", &[AssetKind::Model, AssetKind::VirtualMesh]),
    ("Textures", &[AssetKind::Texture]),
    (
        "Materials",
        &[AssetKind::Material, AssetKind::PhysicsMaterial],
    ),
    ("Prefabs", &[AssetKind::Prefab]),
    ("Scenes", &[AssetKind::Scene]),
    ("Graphs", &[AssetKind::Graph]),
    ("Sounds", &[AssetKind::Sound]),
];

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let root = editor.asset_root().to_path_buf();
    let dir = state
        .content_dir
        .clone()
        .filter(|d| d.starts_with(&root) && d.is_dir())
        .unwrap_or_else(|| root.clone());

    ui.horizontal(|ui| {
        breadcrumbs(ui, state, &root, &dir);
        ui.add_space(8.0);
        if widgets::chip(ui, state.content_kind.is_none(), "All").clicked() {
            state.content_kind = None;
        }
        for (label, kinds) in FILTERS {
            let selected = state.content_kind.is_some_and(|kind| kinds.contains(&kind));
            if widgets::chip(ui, selected, label).clicked() {
                state.content_kind = (!selected).then_some(kinds[0]);
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::icon_button(ui, Icon::Refresh, "List the folder again").clicked() {
                state.content_listing = None;
            }
        });
    });
    ui.add_space(2.0);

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
    let shown_kinds = state.content_kind.and_then(|kind| {
        FILTERS
            .iter()
            .find(|(_, kinds)| kinds.contains(&kind))
            .map(|(_, kinds)| *kinds)
    });
    let visible: Vec<&AssetEntry> = entries
        .iter()
        .filter(|entry| {
            entry.kind == AssetKind::Folder
                || shown_kinds.is_none_or(|kinds| kinds.contains(&entry.kind))
        })
        .collect();

    let mut action = None;
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            if visible.is_empty() {
                if entries.is_empty() {
                    widgets::empty_state(
                        ui,
                        Icon::Folder,
                        "This folder is empty",
                        "Files saved into it show here within a couple of seconds.",
                    );
                } else {
                    widgets::empty_state(
                        ui,
                        Icon::Search,
                        "Nothing of that kind here",
                        "Choose All to see everything in this folder.",
                    );
                }
                return;
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                for entry in visible {
                    let response = tile(ui, entry).on_hover_text(format!(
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
        open(editor, state, entry);
    }
}

/// The path from the asset root to `dir`, each part a link to it.
fn breadcrumbs(ui: &mut egui::Ui, state: &mut UiState, root: &Path, dir: &Path) {
    ui.spacing_mut().item_spacing.x = 4.0;
    let root_name = root
        .file_name()
        .map_or_else(|| "assets".into(), |n| n.to_string_lossy().into_owned());
    let mut parts: Vec<(String, PathBuf)> = vec![(root_name, root.to_path_buf())];
    if let Ok(relative) = dir.strip_prefix(root) {
        let mut crumb = root.to_path_buf();
        for part in relative.components() {
            crumb.push(part);
            parts.push((
                part.as_os_str().to_string_lossy().into_owned(),
                crumb.clone(),
            ));
        }
    }
    let last = parts.len() - 1;
    for (index, (name, path)) in parts.into_iter().enumerate() {
        if index > 0 {
            ui.label(RichText::new("/").monospace().color(theme::TEXT_TERTIARY));
        }
        let color = if index == last {
            theme::TEXT
        } else {
            theme::TEXT_TERTIARY
        };
        let link = ui.add(
            egui::Label::new(RichText::new(name).monospace().color(color)).sense(Sense::click()),
        );
        if link
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            state.content_dir = Some(path);
        }
    }
}

fn tile(ui: &mut egui::Ui, entry: &AssetEntry) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(TILE, Sense::click_and_drag());
    let (icon, color) = look(entry.kind);
    let painter = ui.painter();
    if response.hovered() || response.dragged() {
        painter.rect_filled(rect, CornerRadius::same(6), theme::HOVER);
    }
    let thumbnail = Rect::from_min_size(
        rect.min + egui::vec2(4.0, 4.0),
        egui::vec2(rect.width() - 8.0, THUMBNAIL),
    );
    painter.rect_filled(thumbnail, CornerRadius::same(4), theme::RAISED);
    icons::paint(
        painter,
        Rect::from_center_size(thumbnail.center(), Vec2::splat(28.0)),
        icon,
        color,
    );
    // The kind's color runs along the thumbnail's foot, so a folder of one kind still reads
    // at a glance beside a folder of another.
    painter.rect_filled(
        Rect::from_min_max(
            egui::pos2(thumbnail.left(), thumbnail.bottom() - 3.0),
            thumbnail.max,
        ),
        CornerRadius {
            nw: 0,
            ne: 0,
            sw: 4,
            se: 4,
        },
        color,
    );
    let text = painter.with_clip_rect(rect.shrink2(egui::vec2(4.0, 0.0)));
    text.text(
        egui::pos2(rect.left() + 6.0, thumbnail.bottom() + 12.0),
        Align2::LEFT_CENTER,
        &entry.name,
        FontId::proportional(11.5),
        theme::TEXT,
    );
    text.text(
        egui::pos2(rect.left() + 6.0, thumbnail.bottom() + 27.0),
        Align2::LEFT_CENTER,
        entry.kind.label().to_uppercase(),
        FontId::monospace(9.5),
        theme::TEXT_TERTIARY,
    );
    response
}

/// What double-clicking an asset does, which the command palette does too.
pub(crate) fn open(editor: &mut Editor, state: &mut UiState, entry: AssetEntry) {
    match entry.kind {
        AssetKind::Folder => state.content_dir = Some(entry.path),
        AssetKind::Scene => {
            if editor.is_editing() {
                state.pending = Some(PendingAction::OpenScene(entry.path));
            } else {
                state.error("stop play mode before opening another scene");
            }
        }
        AssetKind::Graph => state.pending = Some(PendingAction::OpenGraph(entry.path)),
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

/// The icon and the color a kind of asset wears.
pub(crate) fn look(kind: AssetKind) -> (Icon, Color32) {
    match kind {
        AssetKind::Folder => (Icon::Folder, Color32::from_rgb(220, 190, 110)),
        AssetKind::Scene => (Icon::Mountain, Color32::from_rgb(120, 200, 140)),
        AssetKind::Prefab => (Icon::Box, Color32::from_rgb(120, 170, 255)),
        AssetKind::Model => (Icon::Cube, Color32::from_rgb(200, 150, 255)),
        AssetKind::VirtualMesh => (Icon::Cube, Color32::from_rgb(170, 130, 255)),
        AssetKind::ModelSettings => (Icon::File, Color32::from_rgb(180, 170, 210)),
        AssetKind::Material => (Icon::Sphere, Color32::from_rgb(230, 200, 120)),
        AssetKind::PhysicsMaterial => (Icon::Physics, Color32::from_rgb(160, 210, 120)),
        AssetKind::Ragdoll => (Icon::Person, Color32::from_rgb(210, 160, 120)),
        AssetKind::Terrain => (Icon::Mountain, Color32::from_rgb(140, 190, 110)),
        AssetKind::Foliage => (Icon::Particles, Color32::from_rgb(110, 170, 90)),
        AssetKind::Texture => (Icon::Image, Color32::from_rgb(240, 150, 110)),
        AssetKind::Sound => (Icon::Sound, Color32::from_rgb(110, 210, 220)),
        AssetKind::InputMap | AssetKind::InputRecording => {
            (Icon::File, Color32::from_rgb(190, 190, 190))
        }
        AssetKind::Graph => (Icon::Graph, theme::GRAPH),
        AssetKind::Other => (Icon::File, Color32::from_rgb(150, 150, 150)),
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
        AssetKind::Graph => "\nDouble-click to open in the graph editor",
        _ => "",
    }
}
