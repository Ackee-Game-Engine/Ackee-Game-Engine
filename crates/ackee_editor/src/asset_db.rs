//! The content browser's asset-database windows (Phase 73c): the reference viewer, the size
//! map, editing one property across many selected assets, the unused assets, and adding the
//! selection to a collection. What they show comes from the editor core's registry
//! (`ackee_editor_core::asset_db`); every change they make is one undo step.

use std::path::{Path, PathBuf};

use ackee_editor_core::Editor;
use ackee_editor_core::asset_db::{BulkEdit, Collection, RefNode};
use ackee_engine::assetdb::SizeNode;
use egui::{Color32, RichText, Sense};

use crate::app::{Dialog, UiState};
use crate::theme;

/// What the bulk edit window sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulkField {
    AddTag,
    RemoveTag,
    Licence,
    TextureSetting,
    ModelSetting,
}

impl BulkField {
    const ALL: [Self; 5] = [
        Self::AddTag,
        Self::RemoveTag,
        Self::Licence,
        Self::TextureSetting,
        Self::ModelSetting,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::AddTag => "Add tag",
            Self::RemoveTag => "Remove tag",
            Self::Licence => "Licence",
            Self::TextureSetting => "Texture setting",
            Self::ModelSetting => "Model setting",
        }
    }
}

/// The bulk edit window's state.
#[derive(Debug, Clone, PartialEq)]
pub struct BulkEditState {
    pub paths: Vec<PathBuf>,
    pub field: BulkField,
    /// The tag, the licence, or the setting's name.
    pub text: String,
    /// A setting's value, as JSON.
    pub value: String,
}

fn shown(editor: &Editor, path: &Path) -> String {
    path.strip_prefix(editor.asset_root())
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.display().to_string())
}

pub fn bytes(bytes: u64) -> String {
    match bytes {
        b if b >= 1024 * 1024 * 1024 => format!("{:.2} GiB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1024 * 1024 => format!("{:.1} MiB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1024 => format!("{:.1} KiB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

/// Draws the asset-database dialogs. Returns whether to close the one shown.
pub fn dialog(
    ctx: &egui::Context,
    editor: &mut Editor,
    state: &mut UiState,
    dialog: Dialog,
) -> bool {
    let mut close = false;
    let mut keep = None;
    match dialog {
        Dialog::ReferenceViewer { path, depth } => {
            let mut open = true;
            let mut next = None;
            let mut depth_now = depth;
            let graph = editor.reference_graph(&path, depth);
            egui::Window::new("Reference Viewer")
                .open(&mut open)
                .default_width(620.0)
                .show(ctx, |ui| match &graph {
                    Err(error) => {
                        ui.colored_label(theme::ERROR, error);
                    }
                    Ok(graph) => {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&graph.asset).strong().color(theme::ACCENT));
                            ui.add_space(12.0);
                            ui.label("Depth");
                            ui.add(egui::DragValue::new(&mut depth_now).range(1..=8));
                        });
                        ui.label(
                            RichText::new(
                                "Left, what refers to it; right, what it refers to. Soft \
                                 references (loaded on demand) are dimmed. Click an asset to \
                                 centre on it.",
                            )
                            .size(11.0)
                            .color(theme::TEXT_TERTIARY),
                        );
                        ui.separator();
                        ui.columns(2, |columns| {
                            columns[0].label(RichText::new("REFERENCED BY").size(10.0).monospace());
                            egui::ScrollArea::vertical()
                                .id_salt("referencers")
                                .max_height(360.0)
                                .show(&mut columns[0], |ui| {
                                    if graph.referencers.is_empty() {
                                        ui.label("Nothing.");
                                    }
                                    for node in &graph.referencers {
                                        ref_tree(ui, node, 0, &mut next);
                                    }
                                });
                            columns[1].label(RichText::new("REFERS TO").size(10.0).monospace());
                            egui::ScrollArea::vertical()
                                .id_salt("dependencies")
                                .max_height(360.0)
                                .show(&mut columns[1], |ui| {
                                    if graph.dependencies.is_empty() {
                                        ui.label("Nothing.");
                                    }
                                    for node in &graph.dependencies {
                                        ref_tree(ui, node, 0, &mut next);
                                    }
                                });
                        });
                    }
                });
            close = !open;
            if !close {
                let path = match next {
                    Some(name) => editor.asset_root().join(name),
                    None => path,
                };
                keep = Some(Dialog::ReferenceViewer {
                    path,
                    depth: depth_now,
                });
            }
        }
        Dialog::SizeMap { path } => {
            let mut open = true;
            let mut next = None;
            let map = editor.asset_size_map(&path);
            egui::Window::new("Size Map")
                .open(&mut open)
                .default_width(560.0)
                .show(ctx, |ui| match &map {
                    Err(error) => {
                        ui.colored_label(theme::ERROR, error);
                    }
                    Ok(map) => {
                        ui.label(RichText::new(&map.path).strong().color(theme::ACCENT));
                        ui.label(format!(
                            "{} video memory, {} cooked, over itself and {} asset{} it brings in{}",
                            bytes(map.total_video_memory),
                            bytes(map.total_cooked_bytes),
                            count(map) - 1,
                            if count(map) == 2 { "" } else { "s" },
                            if all_measured(map) {
                                ""
                            } else {
                                " (estimated where nothing was cooked yet: run Build > Cook)"
                            }
                        ));
                        ui.separator();
                        egui::ScrollArea::vertical()
                            .max_height(420.0)
                            .show(ui, |ui| {
                                let total = map.total_video_memory.max(1);
                                for child in &map.children {
                                    size_row(ui, child, total, 0, &mut next);
                                }
                                if map.video_memory > 0 || map.cooked_bytes > 0 {
                                    ui.label(
                                        RichText::new(format!(
                                            "{} itself: {} video memory, {} cooked",
                                            map.path,
                                            bytes(map.video_memory),
                                            bytes(map.cooked_bytes)
                                        ))
                                        .size(11.0)
                                        .color(theme::TEXT_TERTIARY),
                                    );
                                }
                            });
                    }
                });
            close = !open;
            if !close {
                keep = Some(Dialog::SizeMap {
                    path: next.map_or(path, |name| editor.asset_root().join(name)),
                });
            }
        }
        Dialog::BulkEdit(mut edit) => {
            let mut open = true;
            let mut apply = false;
            egui::Window::new("Edit Selected Assets")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "{} asset{}: one undo step",
                        edit.paths.len(),
                        if edit.paths.len() == 1 { "" } else { "s" }
                    ));
                    for path in edit.paths.iter().take(6) {
                        ui.label(RichText::new(shown(editor, path)).monospace().size(11.0));
                    }
                    if edit.paths.len() > 6 {
                        ui.label(format!("... and {} more", edit.paths.len() - 6));
                    }
                    ui.separator();
                    egui::ComboBox::from_label("Property")
                        .selected_text(edit.field.label())
                        .show_ui(ui, |ui| {
                            for field in BulkField::ALL {
                                ui.selectable_value(&mut edit.field, field, field.label());
                            }
                        });
                    let hint = match edit.field {
                        BulkField::AddTag | BulkField::RemoveTag => "tag",
                        BulkField::Licence => "SPDX licence (CC0-1.0); empty removes it",
                        BulkField::TextureSetting => "field: max_size, compression, flip_green...",
                        BulkField::ModelSetting => "field: virtual, lod_fade, error...",
                    };
                    ui.add(egui::TextEdit::singleline(&mut edit.text).hint_text(hint));
                    if matches!(
                        edit.field,
                        BulkField::TextureSetting | BulkField::ModelSetting
                    ) {
                        ui.add(
                            egui::TextEdit::singleline(&mut edit.value)
                                .hint_text("value as JSON: {\"full\": 2048}, \"Bc7\", true"),
                        );
                    }
                    apply = ui.button("Apply").clicked();
                });
            if apply {
                let value = serde_json::from_str::<serde_json::Value>(edit.value.trim());
                let bulk = match edit.field {
                    BulkField::AddTag => Ok(BulkEdit::AddTag(edit.text.clone())),
                    BulkField::RemoveTag => Ok(BulkEdit::RemoveTag(edit.text.clone())),
                    BulkField::Licence => Ok(BulkEdit::SetLicence(
                        Some(edit.text.trim().to_owned()).filter(|l| !l.is_empty()),
                    )),
                    BulkField::TextureSetting => value
                        .map(|value| BulkEdit::TextureSetting {
                            field: edit.text.trim().to_owned(),
                            value,
                        })
                        .map_err(|e| format!("the value is not JSON: {e}")),
                    BulkField::ModelSetting => value
                        .map(|value| BulkEdit::ModelSetting {
                            field: edit.text.trim().to_owned(),
                            value,
                        })
                        .map_err(|e| format!("the value is not JSON: {e}")),
                };
                if let Some(changed) =
                    state.report(bulk.and_then(|bulk| editor.edit_assets(&edit.paths, &bulk)))
                {
                    state.notify(crate::keymap::platform_text(&format!(
                        "Changed {changed} file{}; Ctrl+Z takes it back",
                        if changed == 1 { "" } else { "s" }
                    )));
                    close = true;
                }
            }
            if !open {
                close = true;
            }
            if !close {
                keep = Some(Dialog::BulkEdit(edit));
            }
        }
        Dialog::UnusedAssets { paths } => {
            let mut open = true;
            let mut select = None;
            egui::Window::new("Unused Assets")
                .open(&mut open)
                .default_width(420.0)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(
                            "Nothing reaches these from a scene, the project's [game] files, a \
                             graph, the project's code or a redirect.",
                        )
                        .size(11.0)
                        .color(theme::TEXT_TERTIARY),
                    );
                    if paths.is_empty() {
                        ui.label("Every asset is used.");
                    }
                    egui::ScrollArea::vertical()
                        .max_height(400.0)
                        .show(ui, |ui| {
                            for path in &paths {
                                if ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new(path).monospace().size(11.5),
                                        )
                                        .sense(Sense::click()),
                                    )
                                    .clicked()
                                {
                                    select = Some(path.clone());
                                }
                            }
                        });
                    if !paths.is_empty() && ui.button("Select All in the Browser").clicked() {
                        state.content_selected =
                            paths.iter().map(|p| editor.asset_root().join(p)).collect();
                    }
                });
            if let Some(path) = select {
                let full = editor.asset_root().join(&path);
                state.content_dir = full.parent().map(Path::to_path_buf);
                state.content_listing = None;
                crate::asset::select(editor, state, full);
            }
            close = !open;
            if !close {
                keep = Some(Dialog::UnusedAssets { paths });
            }
        }
        Dialog::AddToCollection { paths, mut name } => {
            let mut open = true;
            let mut add = false;
            egui::Window::new("Add to Collection")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "{} asset{}",
                        paths.len(),
                        if paths.len() == 1 { "" } else { "s" }
                    ));
                    let existing: Vec<String> =
                        editor.collections().collections.keys().cloned().collect();
                    ui.horizontal_wrapped(|ui| {
                        for collection in &existing {
                            if ui.small_button(collection).clicked() {
                                name.clone_from(collection);
                            }
                        }
                    });
                    ui.add(egui::TextEdit::singleline(&mut name).hint_text("collection name"));
                    add = ui.button("Add").clicked();
                });
            if add {
                let names: Vec<String> = paths.iter().map(|p| shown(editor, p)).collect();
                let mut list = match editor.collections().collections.remove(name.trim()) {
                    Some(Collection::Fixed(list)) => list,
                    _ => Vec::new(),
                };
                for asset in names {
                    if !list.contains(&asset) {
                        list.push(asset);
                    }
                }
                if state
                    .report(editor.set_collection(&name, Collection::Fixed(list)))
                    .is_some()
                {
                    state.notify(format!("Added to the collection {}", name.trim()));
                    close = true;
                }
            }
            if !open {
                close = true;
            }
            if !close {
                keep = Some(Dialog::AddToCollection { paths, name });
            }
        }
        _ => close = true,
    }
    if let Some(dialog) = keep {
        state.dialog = Some(dialog);
        close = false;
    }
    close
}

fn ref_tree(ui: &mut egui::Ui, node: &RefNode, depth: usize, next: &mut Option<String>) {
    let color = if node.hard {
        theme::TEXT_SECONDARY
    } else {
        theme::TEXT_TERTIARY
    };
    ui.horizontal(|ui| {
        ui.add_space(depth as f32 * 14.0);
        let link = ui.add(
            egui::Label::new(
                RichText::new(&node.path)
                    .monospace()
                    .size(11.5)
                    .color(color),
            )
            .sense(Sense::click()),
        );
        if link
            .on_hover_text(format!(
                "{}{}",
                node.kind,
                if node.hard { "" } else { ", soft reference" }
            ))
            .clicked()
        {
            *next = Some(node.path.clone());
        }
    });
    for child in &node.children {
        ref_tree(ui, child, depth + 1, next);
    }
}

fn size_row(
    ui: &mut egui::Ui,
    node: &SizeNode,
    total: u64,
    depth: usize,
    next: &mut Option<String>,
) {
    let share = node.total_video_memory as f32 / total as f32;
    ui.horizontal(|ui| {
        ui.add_space(depth as f32 * 14.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(120.0, 12.0), Sense::hover());
        ui.painter().rect_filled(rect, 2.0, Color32::from_gray(40));
        let mut filled = rect;
        filled.set_width(rect.width() * share.clamp(0.0, 1.0));
        ui.painter().rect_filled(filled, 2.0, theme::ACCENT);
        let link = ui.add(
            egui::Label::new(RichText::new(&node.path).monospace().size(11.5))
                .sense(Sense::click()),
        );
        ui.label(
            RichText::new(format!(
                "{}  /  {} cooked{}",
                bytes(node.total_video_memory),
                bytes(node.total_cooked_bytes),
                if node.measured { "" } else { " (est.)" }
            ))
            .size(11.0)
            .color(theme::TEXT_TERTIARY),
        );
        if link.on_hover_text("Show its own size map").clicked() {
            *next = Some(node.path.clone());
        }
    });
    if depth < 1 {
        for child in node.children.iter().take(12) {
            size_row(ui, child, total, depth + 1, next);
        }
    }
}

fn count(node: &SizeNode) -> usize {
    1 + node.children.iter().map(count).sum::<usize>()
}

fn all_measured(node: &SizeNode) -> bool {
    node.measured && node.children.iter().all(all_measured)
}
