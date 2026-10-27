//! The Pipeline panel and the content browser's source control (Phase 84).
//!
//! - **Source control** (84b): the provider `[source_control]` opens (Git with LFS, or
//!   Perforce), whether files are checked out on edit, a badge on each content browser tile
//!   (`M` modified, `A` added, `?` untracked, `E` opened for edit, a lock), and Check Out,
//!   Lock and Unlock in its right-click menu.
//! - **Batch actions** (84c): rename by rule, resize textures and reimport models across the
//!   content browser's selection or a search, previewed first, each one undo step. They are
//!   `ackee_editor_core::pipeline`'s, which `batch.*` over MCP and the Python package call too.
//!
//! The form keeps its state in egui's memory, so the panel adds nothing to the editor's own.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ackee_editor_core::Editor;
use ackee_editor_core::assets::AssetEntry;
use ackee_editor_core::pipeline::{
    BatchOutcome, Case, Numbering, RenameRule, ResizeRule, Selection,
};
use ackee_editor_core::source_control::{FileState, FileStatus};
use ackee_engine::assetdb::Query;
use egui::{Align2, Color32, CornerRadius, FontId, Rect, RichText};

use crate::app::UiState;
use crate::theme;

/// What the content browser's Source Control submenu does to an asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VcsAction {
    CheckOut,
    Lock,
    Unlock,
    Refresh,
}

/// The submenu's items, in order.
pub const VCS_ACTIONS: &[(&str, VcsAction)] = &[
    ("Check Out", VcsAction::CheckOut),
    ("Lock", VcsAction::Lock),
    ("Unlock", VcsAction::Unlock),
    ("Refresh Status", VcsAction::Refresh),
];

/// A tile's source control mark.
#[derive(Debug, Clone)]
pub struct Badge {
    letter: String,
    color: Color32,
    tooltip: String,
}

fn badge_of(status: &FileStatus) -> Option<Badge> {
    let (letter, color) = match (&status.lock, status.state) {
        (Some(lock), _) if !lock.mine => ("L".to_owned(), theme::ERROR),
        (Some(_), _) => ("L".to_owned(), theme::OK),
        (None, FileState::Unchanged) => return None,
        (None, FileState::Conflicted) => (status.state.letter().to_owned(), theme::ERROR),
        (None, FileState::Untracked | FileState::OutOfDate) => {
            (status.state.letter().to_owned(), theme::WARNING)
        }
        (None, state) => (state.letter().to_owned(), theme::INFO),
    };
    let mut tooltip = format!("Source control: {}", status.state.name().replace('_', " "));
    if let Some(lock) = &status.lock {
        tooltip.push_str(&match lock.mine {
            true => ", locked by you".to_owned(),
            false => format!(", locked by {}", lock.owner),
        });
    } else if status.lockable {
        tooltip.push_str(", takes a lock before it is changed");
    }
    Some(Badge {
        letter,
        color,
        tooltip,
    })
}

/// The marks for a folder's tiles, from the status last read on the worker thread.
pub fn badges(editor: &mut Editor, dir: &Path, entries: &[&AssetEntry]) -> HashMap<PathBuf, Badge> {
    if editor.source_control().is_none() {
        return HashMap::new();
    }
    let cache = editor.source_status(&[dir.to_path_buf()], false);
    entries
        .iter()
        .filter_map(|entry| {
            let badge = badge_of(cache.of(&entry.path)?)?;
            Some((entry.path.clone(), badge))
        })
        .collect()
}

/// Draws a mark in a tile's top right corner.
pub fn paint_badge(ui: &egui::Ui, response: egui::Response, badge: &Badge) -> egui::Response {
    let corner = response.rect.right_top() + egui::vec2(-8.0, 8.0);
    let rect = Rect::from_center_size(corner + egui::vec2(-4.0, 4.0), egui::vec2(16.0, 16.0));
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(8), theme::INSET);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        &badge.letter,
        theme::semibold(10.5),
        badge.color,
    );
    response.on_hover_text(&badge.tooltip)
}

/// Runs a Source Control submenu item on one asset.
pub fn source_control_command(
    editor: &mut Editor,
    state: &mut UiState,
    dir: &Path,
    path: &Path,
    action: VcsAction,
) {
    let Some(provider) = editor.source_control().cloned() else {
        state.report::<()>(Err("the project is under neither Git nor Perforce".into()));
        return;
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let paths = [path.to_path_buf()];
    match action {
        VcsAction::CheckOut => {
            if let Some(done) = state.report(provider.check_out(&paths)) {
                state.notify(match done.first() {
                    Some(line) => format!("Source control: {line}"),
                    None => format!("{name} needs no check-out"),
                });
            }
        }
        VcsAction::Lock => {
            if state.report(provider.lock(&paths)).is_some() {
                state.notify(format!("Locked {name}"));
            }
        }
        VcsAction::Unlock => {
            if state.report(provider.unlock(&paths, false)).is_some() {
                state.notify(format!("Unlocked {name}"));
            }
        }
        VcsAction::Refresh => {}
    }
    editor.source_status(&[dir.to_path_buf()], true);
}

// ----- The panel ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Action {
    #[default]
    Rename,
    Resize,
    Reimport,
}

/// The form, kept in egui's memory between frames.
#[derive(Debug, Clone)]
struct Form {
    action: Action,
    /// Work on the content browser's ctrl-click selection rather than a search.
    use_selection: bool,
    text: String,
    kind: String,
    folder: String,
    find: String,
    replace: String,
    case: Option<Case>,
    prefix: String,
    suffix: String,
    number: bool,
    number_from: u32,
    digits: u32,
    by_scale: bool,
    max_size: u32,
    scale: f32,
    downlevel: u32,
    result: Option<(bool, BatchOutcome)>,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            action: Action::Rename,
            use_selection: true,
            text: String::new(),
            kind: String::new(),
            folder: String::new(),
            find: String::new(),
            replace: String::new(),
            case: None,
            prefix: String::new(),
            suffix: String::new(),
            number: false,
            number_from: 1,
            digits: 2,
            by_scale: false,
            max_size: 1024,
            scale: 0.5,
            downlevel: 0,
            result: None,
        }
    }
}

impl Form {
    fn selection(&self, editor: &Editor, state: &UiState) -> Selection {
        if self.use_selection {
            let root = editor.asset_root();
            return Selection::paths(state.content_selected.iter().filter_map(|path| {
                path.strip_prefix(root)
                    .ok()
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
            }));
        }
        Selection::query(Query {
            text: self.text.trim().to_owned(),
            kinds: match self.kind.trim() {
                "" => Vec::new(),
                kind => vec![kind.to_owned()],
            },
            folder: Some(self.folder.trim().to_owned()).filter(|f| !f.is_empty()),
            ..Query::default()
        })
    }

    fn run(
        &self,
        editor: &mut Editor,
        state: &UiState,
        dry_run: bool,
    ) -> Result<BatchOutcome, String> {
        let selection = self.selection(editor, state);
        if selection.paths.is_empty()
            && selection
                .query
                .as_ref()
                .is_none_or(|q| q.text.is_empty() && q.kinds.is_empty() && q.folder.is_none())
        {
            return Err(match self.use_selection {
                true => "select assets in the content browser first (ctrl-click)".into(),
                false => "give a search: words, a type or a folder".into(),
            });
        }
        match self.action {
            Action::Rename => {
                let rule = RenameRule {
                    find: self.find.clone(),
                    replace: self.replace.clone(),
                    case: self.case,
                    prefix: self.prefix.clone(),
                    suffix: self.suffix.clone(),
                    number: self.number.then(|| Numbering {
                        start: self.number_from,
                        digits: self.digits.max(1),
                        separator: "_".into(),
                    }),
                };
                editor.rename_by_rule(&selection, &rule, dry_run)
            }
            Action::Resize => {
                let rule = ResizeRule {
                    max_size: (!self.by_scale).then_some(self.max_size.max(1)),
                    scale: self.by_scale.then_some(self.scale),
                    downlevel: (self.downlevel > 0).then_some(self.downlevel),
                };
                editor.resize_textures(&selection, &rule, dry_run)
            }
            Action::Reimport => editor.reimport_selection(&selection, dry_run),
        }
    }
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(6.0);
    ui.label(
        RichText::new(title)
            .font(theme::semibold(12.5))
            .color(theme::TEXT),
    );
    ui.add_space(2.0);
}

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let id = egui::Id::new("ackee pipeline panel");
    let mut form: Form = ui.data_mut(|data| data.get_temp(id)).unwrap_or_default();
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            source_control(ui, editor);
            ui.separator();
            batch(ui, editor, state, &mut form);
            ui.separator();
            section(ui, "Scripts");
            ui.label(
                RichText::new(
                    "Python scripts drive the editor through MCP with the `ackee` package \
                 (tools/python): `ackee edit --mcp` here, then `ackee.connect(project)` in \
                 the script; or `ackee.headless(project)` with no window. A script's edits \
                 undo in one step inside `with editor.undo_group(...)`.",
                )
                .color(theme::TEXT_SECONDARY),
            );
            let panels = editor.extension_panels();
            if !panels.is_empty() {
                ui.label(
                    RichText::new(format!(
                        "Utility panels from the project's editor extensions: {}.",
                        panels.join(", ")
                    ))
                    .color(theme::TEXT_SECONDARY),
                );
            }
        });
    ui.data_mut(|data| data.insert_temp(id, form));
}

fn source_control(ui: &mut egui::Ui, editor: &mut Editor) {
    section(ui, "Source Control");
    let root = editor.asset_root().to_path_buf();
    let Some(provider) = editor.source_control().cloned() else {
        let why = editor
            .source_control_error()
            .map(str::to_owned)
            .unwrap_or_else(|| {
                "The project is under neither Git nor Perforce. `[source_control]` in \
                 ackee.toml names one."
                    .into()
            });
        ui.label(RichText::new(why).color(theme::TEXT_TERTIARY));
        return;
    };
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(match provider.kind() {
                ackee_editor_core::source_control::Kind::Git => "Git",
                ackee_editor_core::source_control::Kind::Perforce => "Perforce",
            })
            .strong(),
        );
        ui.label(RichText::new(provider.root().display().to_string()).color(theme::TEXT_TERTIARY));
    });
    let mut checkout = editor.checkout_on_edit();
    if ui
        .checkbox(&mut checkout, "Check out on edit")
        .on_hover_text(
            "Lock a Git LFS lockable file, or open a Perforce file for edit, before the editor \
             writes it. `checkout_on_edit` in ackee.toml sets it for the project.",
        )
        .changed()
    {
        editor.set_checkout_on_edit(checkout);
    }
    let refresh = ui.button("Refresh").clicked();
    let cache = editor.source_status(std::slice::from_ref(&root), refresh);
    if let Some(error) = &cache.error {
        ui.label(RichText::new(error).color(theme::ERROR));
    }
    let mut changed: Vec<&FileStatus> = cache
        .files
        .values()
        .filter(|status| status.state != FileState::Unchanged || status.lock.is_some())
        .collect();
    changed.sort_by(|a, b| a.path.cmp(&b.path));
    if changed.is_empty() {
        ui.label(RichText::new("Nothing changed or locked under the asset folder.").weak());
    }
    for status in changed.iter().take(200) {
        ui.horizontal(|ui| {
            let badge = badge_of(status);
            let (letter, color) = badge.as_ref().map_or((" ".to_owned(), theme::TEXT), |b| {
                (b.letter.clone(), b.color)
            });
            ui.label(
                RichText::new(letter)
                    .font(FontId::monospace(11.0))
                    .color(color),
            );
            let row = ui.label(&status.path);
            if let Some(badge) = badge {
                row.on_hover_text(badge.tooltip);
            }
        });
    }
    if changed.len() > 200 {
        ui.label(RichText::new(format!("and {} more", changed.len() - 200)).weak());
    }
}

fn batch(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, form: &mut Form) {
    section(ui, "Batch Actions");
    ui.horizontal(|ui| {
        for (label, action) in [
            ("Rename by Rule", Action::Rename),
            ("Resize Textures", Action::Resize),
            ("Reimport Models", Action::Reimport),
        ] {
            if ui.selectable_label(form.action == action, label).clicked() {
                form.action = action;
                form.result = None;
            }
        }
    });
    ui.horizontal(|ui| {
        ui.radio_value(
            &mut form.use_selection,
            true,
            format!("The {} selected assets", state.content_selected.len()),
        );
        ui.radio_value(&mut form.use_selection, false, "A search");
    });
    if !form.use_selection {
        egui::Grid::new("pipeline search")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("Words");
                ui.text_edit_singleline(&mut form.text);
                ui.end_row();
                ui.label("Type");
                ui.text_edit_singleline(&mut form.kind).on_hover_text(
                    "Texture, Model, Material, Sound, ... as the content browser labels them",
                );
                ui.end_row();
                ui.label("Folder");
                ui.text_edit_singleline(&mut form.folder);
                ui.end_row();
            });
    }
    egui::Grid::new("pipeline rule")
        .num_columns(2)
        .show(ui, |ui| match form.action {
            Action::Rename => {
                ui.label("Find");
                ui.text_edit_singleline(&mut form.find);
                ui.end_row();
                ui.label("Replace with");
                ui.text_edit_singleline(&mut form.replace);
                ui.end_row();
                ui.label("Case");
                egui::ComboBox::from_id_salt("pipeline case")
                    .selected_text(match form.case {
                        None => "Keep",
                        Some(Case::Lower) => "lower",
                        Some(Case::Upper) => "UPPER",
                        Some(Case::Snake) => "snake_case",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut form.case, None, "Keep");
                        ui.selectable_value(&mut form.case, Some(Case::Lower), "lower");
                        ui.selectable_value(&mut form.case, Some(Case::Upper), "UPPER");
                        ui.selectable_value(&mut form.case, Some(Case::Snake), "snake_case");
                    });
                ui.end_row();
                ui.label("Prefix");
                ui.text_edit_singleline(&mut form.prefix);
                ui.end_row();
                ui.label("Suffix");
                ui.text_edit_singleline(&mut form.suffix);
                ui.end_row();
                ui.checkbox(&mut form.number, "Number from");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut form.number_from));
                    ui.label("digits");
                    ui.add(egui::DragValue::new(&mut form.digits).range(1..=9));
                });
                ui.end_row();
            }
            Action::Resize => {
                ui.radio_value(&mut form.by_scale, false, "Largest side");
                ui.add(
                    egui::DragValue::new(&mut form.max_size)
                        .range(1..=16384)
                        .suffix(" px"),
                );
                ui.end_row();
                ui.radio_value(&mut form.by_scale, true, "Fraction of the source");
                ui.add(egui::Slider::new(&mut form.scale, 0.03125..=1.0).logarithmic(true));
                ui.end_row();
                ui.label("Downlevel");
                ui.add(
                    egui::DragValue::new(&mut form.downlevel)
                        .range(0..=16384)
                        .suffix(" px"),
                )
                .on_hover_text("0 leaves the Downlevel size as it is");
                ui.end_row();
            }
            Action::Reimport => {
                ui.label(RichText::new("Imported models only; the rest are skipped.").weak());
                ui.end_row();
            }
        });
    ui.horizontal(|ui| {
        if ui.button("Preview").clicked()
            && let Some(outcome) = state.report(form.run(editor, state, true))
        {
            form.result = Some((true, outcome));
        }
        if ui.button("Apply").on_hover_text("One undo step").clicked()
            && let Some(outcome) = state.report(form.run(editor, state, false))
        {
            if let Some(undo) = &outcome.undo {
                state.notify(undo.clone());
            }
            form.result = Some((false, outcome));
            state.content_listing = None;
        }
    });
    if let Some((dry_run, outcome)) = &form.result {
        let heading = match dry_run {
            true => format!("Would change {}", outcome.changes.len()),
            false => format!("Changed {}", outcome.changes.len()),
        };
        ui.label(RichText::new(heading).strong());
        for change in outcome.changes.iter().take(300) {
            ui.label(format!("{}  →  {}", change.path, change.to));
        }
        for failure in &outcome.failed {
            ui.label(
                RichText::new(format!("{}: {}", failure.path, failure.to)).color(theme::ERROR),
            );
        }
        if !outcome.skipped.is_empty() {
            ui.label(
                RichText::new(format!("Skipped {}", outcome.skipped.len()))
                    .color(theme::TEXT_TERTIARY),
            );
        }
    }
}
