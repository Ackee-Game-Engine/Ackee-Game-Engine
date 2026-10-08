//! Find in Graphs: every graph of the project searched at once (node titles and keys, notes,
//! comment boxes, variables, functions, macros and declared types), whether or not it is
//! open, each hit a link to where it is; and the graph bookmarks kept in the project's user
//! file, each a link back to the view it saved.

use std::path::PathBuf;

use ackee_editor_core::Editor;
use ackee_editor_core::graph_editor::section_name;
use ackee_editor_core::graph_search::{GraphHit, HitKind};
use egui::RichText;

use crate::app::{PendingAction, UiState};
use crate::theme;
use crate::widgets;

/// The panel's search.
#[derive(Debug, Default)]
pub struct FindState {
    pub query: String,
    /// The query the hits are for, and the hits.
    pub results: Option<(String, Vec<GraphHit>)>,
}

/// How many hits are listed.
const SHOWN: usize = 200;

fn kind_label(kind: HitKind) -> &'static str {
    match kind {
        HitKind::Node => "node",
        HitKind::Note => "note",
        HitKind::Comment => "comment",
        HitKind::Variable => "variable",
        HitKind::Function => "function",
        HitKind::Macro => "macro",
        HitKind::EventGraph => "event graph",
        HitKind::Type => "type",
    }
}

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let root = editor.graph_search_root();
    let find = &mut state.graph_find;
    let field = widgets::filter_field(ui, &mut find.query, "Find in every graph", f32::INFINITY);
    let search = (field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
        || ui.button("Search").clicked();
    if search {
        let hits = editor.search_graphs(&find.query);
        find.results = Some((find.query.clone(), hits));
    }

    let mut go: Option<PendingAction> = None;
    let mut remove_bookmark = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        if let Some((query, hits)) = &find.results {
            ui.weak(match hits.len() {
                0 => format!("Nothing in the project's graphs matches `{query}`"),
                1 => "1 match".to_owned(),
                n if n > SHOWN => format!("{n} matches; the first {SHOWN} are listed"),
                n => format!("{n} matches"),
            });
            for hit in hits.iter().take(SHOWN) {
                let file = hit
                    .path
                    .strip_prefix(&root)
                    .unwrap_or(&hit.path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let place = match hit.kind {
                    HitKind::Type => file.clone(),
                    _ => format!("{file} · {}", section_name(&hit.section)),
                };
                let text = format!("{} ({})", hit.text, kind_label(hit.kind));
                let row = ui
                    .add(egui::Button::new(RichText::new(text).color(theme::TEXT)).frame(false))
                    .on_hover_text(&place);
                ui.label(RichText::new(place).size(10.5).color(theme::TEXT_TERTIARY));
                if row.clicked() {
                    go = Some(PendingAction::ShowGraphAt {
                        path: hit.path.clone(),
                        section: hit.section.clone(),
                        node: hit.node,
                        view: None,
                    });
                }
            }
        }

        ui.add_space(8.0);
        ui.label(RichText::new("Bookmarks").strong());
        let bookmarks = editor.user_file().graph_bookmarks;
        if bookmarks.is_empty() {
            ui.weak("Right-click a graph's canvas and choose Add Bookmark to keep a view here.");
        }
        for (index, bookmark) in bookmarks.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new(&bookmark.name).frame(false))
                    .on_hover_text(&bookmark.graph)
                    .clicked()
                {
                    let path: PathBuf = root.join(&bookmark.graph);
                    go = Some(PendingAction::ShowGraphAt {
                        path,
                        section: bookmark.section.to_section(),
                        node: None,
                        view: Some((bookmark.offset, bookmark.zoom)),
                    });
                }
                ui.weak(&bookmark.graph);
                if ui.small_button("Remove").clicked() {
                    remove_bookmark = Some(index);
                }
            });
        }
    });
    if let Some(index) = remove_bookmark {
        let result = editor.update_user_file(|file| {
            if index < file.graph_bookmarks.len() {
                file.graph_bookmarks.remove(index);
            }
        });
        state.report(result);
    }
    if go.is_some() {
        state.pending = go;
    }
}
