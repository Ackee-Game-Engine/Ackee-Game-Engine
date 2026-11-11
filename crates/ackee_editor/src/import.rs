//! The import dialog and file drops (Phase 24).
//!
//! Files dragged from Explorer land in the content browser (to be imported into the folder it
//! shows) or on the scene view (imported into that folder and placed where they land), and
//! **File > Import…** starts an empty batch. Either way the dialog opens on the batch: each
//! file with its format, what reading it found (counted on a worker thread, so a large FBX
//! does not stall the window) and its settings, the destination folder, and the licence
//! fields that write its `LICENSES.md` line. Import runs the batch through
//! [`ackee_editor_core::Editor::import_batch`], which makes it one undo step.
//!
//! There is no native file dialog in the workspace and this does not add one: files are added
//! by typing a path or through the small browser beside the field.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use ackee_editor_core::Editor;
use ackee_editor_core::import::{
    AutoLods, COMMON_LICENCES, ColliderImport, ImportBatch, ImportItem, ImportSettings, Licence,
    SourceKind, SourcePreview, TangentImport, UpAxis,
};
use ackee_engine::core::math::Vec3;
use ackee_engine::scene::format::MeshMapImport;
use egui::{Align2, CornerRadius, FontId, RichText, Sense};

use crate::app::UiState;
use crate::icons::{self, Icon};
use crate::theme;
use crate::widgets::{self, ButtonKind};

/// What reading a file found, or the worker still reading it.
enum Preview {
    Reading(Receiver<Result<SourcePreview, String>>),
    Read(Result<SourcePreview, String>),
}

/// One file of the batch in the dialog.
pub struct DialogItem {
    pub item: ImportItem,
    pub kind: Option<SourceKind>,
    preview: Preview,
    /// The settings the preview was read with, so a change reads it again.
    previewed: ImportSettings,
    /// Why the last import of this file failed.
    pub error: Option<String>,
    /// An image's preview as a texture, once its preview has been read (Phase 57b: reduced on
    /// the tool device).
    thumbnail: Option<egui::TextureHandle>,
}

impl std::fmt::Debug for DialogItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DialogItem")
            .field("source", &self.item.source)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl DialogItem {
    fn new(path: PathBuf, ctx: Option<&egui::Context>) -> Self {
        let item = ImportItem::new(path);
        let kind = SourceKind::of(&item.source);
        let previewed = item.settings.clone();
        let preview = read_in_background(&item.source, &previewed, ctx);
        Self {
            item,
            kind,
            preview,
            previewed,
            error: None,
            thumbnail: None,
        }
    }

    /// What reading the file found, once it has been read.
    pub fn preview(&self) -> Option<&Result<SourcePreview, String>> {
        match &self.preview {
            Preview::Read(result) => Some(result),
            Preview::Reading(_) => None,
        }
    }

    /// Collects a finished preview, and reads the file again when its settings changed.
    fn update(&mut self, ctx: &egui::Context) {
        if let Preview::Reading(receiver) = &self.preview
            && let Ok(result) = receiver.try_recv()
        {
            self.preview = Preview::Read(result);
        }
        let model = self.kind.is_some_and(SourceKind::is_model);
        if model && matches!(self.preview, Preview::Read(_)) && self.item.settings != self.previewed
        {
            self.previewed = self.item.settings.clone();
            self.preview = read_in_background(&self.item.source, &self.previewed, Some(ctx));
        }
    }

    /// Waits for the worker: for tests and screenshots, which want the finished dialog.
    pub fn wait(&mut self) {
        if let Preview::Reading(receiver) = &self.preview {
            let result = receiver
                .recv_timeout(Duration::from_secs(30))
                .unwrap_or_else(|_| Err("reading the file took too long".into()));
            self.preview = Preview::Read(result);
        }
    }

    fn name(&self) -> String {
        self.item
            .source
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

fn read_in_background(
    path: &Path,
    settings: &ImportSettings,
    ctx: Option<&egui::Context>,
) -> Preview {
    let (sender, receiver) = channel();
    let (path, settings, ctx) = (path.to_path_buf(), settings.clone(), ctx.cloned());
    std::thread::spawn(move || {
        let result = ackee_editor_core::import::preview_source(&path, &settings);
        let _ = sender.send(result);
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
    });
    Preview::Reading(receiver)
}

/// The dialog's state: the batch, where it goes, and the small file browser.
#[derive(Debug)]
pub struct ImportDialog {
    pub items: Vec<DialogItem>,
    /// The folder the batch goes into, relative to the asset root with forward slashes ("" is
    /// the root itself).
    pub into: String,
    /// Where to place the models, for a drop on the scene view.
    pub place_at: Option<Vec3>,
    /// The file whose settings are shown.
    pub selected: usize,
    /// The path being typed into the Add field.
    pub add_path: String,
    /// The folder the file browser lists, while it is open.
    pub browsing: Option<PathBuf>,
    /// The destination's folder picker is open.
    pub picking_folder: bool,
    pub message: Option<String>,
}

impl ImportDialog {
    /// A dialog on `files`, importing into `into` (absolute, inside the asset root).
    pub fn new(
        editor: &Editor,
        files: Vec<PathBuf>,
        into: &Path,
        place_at: Option<Vec3>,
        ctx: Option<&egui::Context>,
    ) -> Self {
        let into = ackee_project::normalize(into).unwrap_or_else(|_| into.to_path_buf());
        let into = ackee_project::relative_to(&into, editor.asset_root()).unwrap_or_default();
        let mut dialog = Self {
            items: Vec::new(),
            into,
            place_at,
            selected: 0,
            add_path: String::new(),
            browsing: None,
            picking_folder: false,
            message: None,
        };
        dialog.add(files, ctx);
        dialog
    }

    /// Adds files to the batch: every importable file named, and every importable file
    /// directly inside a folder named, skipping any already in it.
    pub fn add(&mut self, files: Vec<PathBuf>, ctx: Option<&egui::Context>) {
        let mut skipped = Vec::new();
        for path in files {
            let paths = match path.is_dir() {
                true => std::fs::read_dir(&path)
                    .map(|entries| {
                        let mut found: Vec<PathBuf> = entries
                            .filter_map(Result::ok)
                            .map(|e| e.path())
                            .filter(|p| ackee_editor_core::import::is_importable(p))
                            .collect();
                        found.sort();
                        found
                    })
                    .unwrap_or_default(),
                false => vec![path],
            };
            for path in paths {
                let path = ackee_project::normalize(&path).unwrap_or(path);
                if self.items.iter().any(|i| i.item.source == path) {
                    continue;
                }
                if !ackee_editor_core::import::is_importable(&path) {
                    skipped.push(
                        path.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.display().to_string()),
                    );
                    continue;
                }
                self.items.push(DialogItem::new(path, ctx));
            }
        }
        self.message = (!skipped.is_empty()).then(|| {
            format!(
                "Not something this imports: {} (models are glTF, FBX, OBJ and BVH; images PNG, \
                 JPEG, HDR, EXR, TGA, TIFF, WebP and DDS)",
                skipped.join(", ")
            )
        });
    }

    /// Waits for every file to have been read.
    pub fn wait(&mut self) {
        for item in &mut self.items {
            item.wait();
        }
    }

    /// The batch as the editor imports it.
    pub fn batch(&self, editor: &Editor) -> ImportBatch {
        ImportBatch {
            items: self.items.iter().map(|i| i.item.clone()).collect(),
            into: editor.asset_root().join(&self.into),
            place_at: self.place_at,
        }
    }
}

/// Files dropped on the window this frame, waiting for the pointer to say where they landed.
///
/// A drop from Explorer arrives without a position: while the operating system runs the drag,
/// the window is not told where the cursor is. The first pointer movement after the drop says
/// where it is; if none comes soon, the last known position stands in.
#[derive(Debug)]
pub struct PendingDrop {
    pub files: Vec<PathBuf>,
    pub at: Instant,
}

/// How long a drop waits for the pointer before taking its last known position.
const DROP_WAIT: Duration = Duration::from_millis(250);

/// Takes the files dropped this frame, and resolves a drop whose pointer has arrived: onto
/// the scene view (import and place), anywhere else (import into the content browser's
/// folder). Either way the import dialog opens on the files.
pub fn handle_drops(ctx: &egui::Context, editor: &mut Editor, state: &mut UiState) {
    let (dropped, moved, pointer) = ctx.input(|i| {
        (
            i.raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .filter(|path| !path.as_os_str().is_empty())
                .collect::<Vec<_>>(),
            i.pointer.is_moving(),
            i.pointer.latest_pos(),
        )
    });
    if !dropped.is_empty() {
        match &mut state.pending_drop {
            Some(pending) => pending.files.extend(dropped),
            None => {
                state.pending_drop = Some(PendingDrop {
                    files: dropped,
                    at: Instant::now(),
                })
            }
        }
        ctx.request_repaint_after(DROP_WAIT);
        return;
    }
    let Some(pending) = &state.pending_drop else {
        return;
    };
    if !moved && pending.at.elapsed() < DROP_WAIT {
        ctx.request_repaint_after(DROP_WAIT);
        return;
    }
    let files = state.pending_drop.take().expect("checked above").files;
    open_for_drop(ctx, editor, state, files, pointer);
}

/// Opens the import dialog for dropped files, placing them where `pointer` points when it is
/// over the scene view.
pub fn open_for_drop(
    ctx: &egui::Context,
    editor: &mut Editor,
    state: &mut UiState,
    files: Vec<PathBuf>,
    pointer: Option<egui::Pos2>,
) {
    let pixels_per_point = ctx.pixels_per_point();
    let view = state.viewport_rect.map(|[left, top, width, height]| {
        egui::Rect::from_min_size(
            egui::pos2(left, top) / pixels_per_point,
            egui::vec2(width, height) / pixels_per_point,
        )
    });
    let place_at = match (pointer, view) {
        (Some(pos), Some(rect)) if rect.contains(pos) && editor.is_editing() => {
            let ray = crate::viewport::viewport_ray(&editor.camera, rect, pos);
            Some(editor.point_under(&ray))
        }
        _ => None,
    };
    let into = content_folder(editor, state);
    match &mut state.import {
        // A second drop joins the batch being set up.
        Some(dialog) => dialog.add(files, Some(ctx)),
        None => state.import = Some(ImportDialog::new(editor, files, &into, place_at, Some(ctx))),
    }
}

/// The folder the content browser shows, which is where imports go by default.
pub fn content_folder(editor: &Editor, state: &UiState) -> PathBuf {
    state
        .content_dir
        .clone()
        .filter(|dir| dir.starts_with(editor.asset_root()) && dir.is_dir())
        .unwrap_or_else(|| editor.default_import_folder())
}

/// Whether files are being dragged over the window, for the drop highlights.
pub fn files_hovering(ctx: &egui::Context) -> bool {
    ctx.input(|i| !i.raw.hovered_files.is_empty())
}

/// Draws the highlight a drop target wears while files are dragged over the window.
pub fn drop_highlight(ui: &egui::Ui, rect: egui::Rect, text: &str) {
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new(("ackee_drop", text)),
    ));
    let rect = rect.shrink(3.0);
    painter.rect_filled(
        rect,
        CornerRadius::same(6),
        theme::ACCENT_TINT.gamma_multiply(0.55),
    );
    painter.rect_stroke(
        rect,
        CornerRadius::same(6),
        egui::Stroke::new(2.0, theme::ACCENT),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        theme::semibold(13.5),
        theme::ACCENT,
    );
}

/// Draws the import dialog while it is open.
pub fn show(ctx: &egui::Context, editor: &mut Editor, state: &mut UiState) {
    let Some(mut dialog) = state.import.take() else {
        return;
    };
    for item in &mut dialog.items {
        item.update(ctx);
    }
    let mut open = true;
    let mut close = false;
    let mut run = false;
    egui::Window::new("Import")
        .id(egui::Id::new("ackee_import_dialog"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .pivot(Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .show(ctx, |ui| {
            header(ui, editor, &dialog);
            ui.add_space(6.0);
            let height = 420.0;
            ui.horizontal_top(|ui| {
                // Held to the lists' height: the separator between them would otherwise grow
                // the window to the height of the screen.
                ui.set_max_height(height);
                ui.vertical(|ui| {
                    ui.set_width(260.0);
                    ui.set_min_height(height);
                    file_list(ui, &mut dialog);
                });
                ui.separator();
                ui.vertical(|ui| {
                    ui.set_width(520.0);
                    egui::ScrollArea::vertical()
                        .id_salt("import_details")
                        .max_height(height)
                        .auto_shrink([false, false])
                        .show(ui, |ui| details(ui, &mut dialog));
                });
            });
            ui.separator();
            destination(ui, editor, state, &mut dialog);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if let Some(message) = &dialog.message {
                    ui.label(RichText::new(message).size(11.5).color(theme::WARNING));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ready = !dialog.items.is_empty() && editor.is_editing();
                    if ui
                        .add_enabled_ui(ready, |ui| {
                            widgets::button(ui, Some(Icon::Check), "Import", ButtonKind::Accent)
                        })
                        .inner
                        .on_hover_text("Bring the files in as one undo step")
                        .clicked()
                    {
                        run = true;
                    }
                    if widgets::button(ui, None, "Cancel", ButtonKind::Normal).clicked() {
                        close = true;
                    }
                    if !editor.is_editing() {
                        ui.label(
                            RichText::new("Stop play mode to import")
                                .size(11.5)
                                .color(theme::TEXT_TERTIARY),
                        );
                    }
                });
            });
        });
    if run {
        match run_batch(editor, state, &mut dialog) {
            true => close = true,
            false => close = false,
        }
    }
    if open && !close {
        state.import = Some(dialog);
    }
}

/// Imports the batch. Returns whether the dialog is done: everything imported. What failed
/// stays in the dialog with its reason, to fix and try again.
fn run_batch(editor: &mut Editor, state: &mut UiState, dialog: &mut ImportDialog) -> bool {
    let batch = dialog.batch(editor);
    let outcome = match editor.import_batch(&batch) {
        Ok(outcome) => outcome,
        Err(error) => {
            dialog.message = Some(error.clone());
            for item in &mut dialog.items {
                item.error = Some(error.clone());
            }
            return false;
        }
    };
    state.notify(outcome.summary());
    // Every warning goes to the Problems panel, with the asset to jump to.
    for file in outcome.imported() {
        for warning in &file.warnings {
            state
                .import_warnings
                .push((file.asset.clone(), warning.clone()));
        }
    }
    state.content_listing = None;
    state.content_tree = None;
    if let Some(first) = outcome.imported().next() {
        state.content_dir = first.asset.parent().map(Path::to_path_buf);
    }
    let failed: Vec<(PathBuf, String)> = outcome
        .failed()
        .map(|(path, error)| (path.to_path_buf(), error.to_owned()))
        .collect();
    if failed.is_empty() {
        return true;
    }
    dialog
        .items
        .retain(|item| failed.iter().any(|(p, _)| *p == item.item.source));
    for item in &mut dialog.items {
        item.error = failed
            .iter()
            .find(|(p, _)| *p == item.item.source)
            .map(|(_, e)| e.clone());
    }
    dialog.selected = 0;
    dialog.message = Some(format!(
        "{} file{} could not be imported; the rest are in",
        failed.len(),
        if failed.len() == 1 { "" } else { "s" }
    ));
    false
}

fn header(ui: &mut egui::Ui, editor: &Editor, dialog: &ImportDialog) {
    ui.horizontal(|ui| {
        widgets::icon(ui, Icon::Plus, theme::ACCENT);
        let count = dialog.items.len();
        ui.label(
            RichText::new(format!(
                "{count} file{} into {}/{}",
                if count == 1 { "" } else { "s" },
                editor
                    .asset_root()
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                dialog.into
            ))
            .font(theme::semibold(13.0))
            .color(theme::TEXT),
        );
        if let Some(point) = dialog.place_at {
            widgets::badge(
                ui,
                &format!("placed at {:.1}, {:.1}, {:.1}", point.x, point.y, point.z),
                theme::ACCENT,
            );
        }
    });
}

/// The batch down the left: each file with its kind, its format and how reading it went.
fn file_list(ui: &mut egui::Ui, dialog: &mut ImportDialog) {
    let mut remove = None;
    egui::ScrollArea::vertical()
        .id_salt("import_files")
        .max_height(300.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            if dialog.items.is_empty() {
                widgets::empty_state(
                    ui,
                    Icon::File,
                    "Nothing to import yet",
                    "Drop files on the editor, or add them below.",
                );
            }
            for (index, item) in dialog.items.iter().enumerate() {
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 38.0), Sense::click());
                let selected = index == dialog.selected;
                let painter = ui.painter();
                if selected {
                    painter.rect_filled(
                        rect,
                        CornerRadius::same(theme::RADIUS),
                        theme::ACCENT_TINT,
                    );
                } else if response.hovered() {
                    painter.rect_filled(rect, CornerRadius::same(theme::RADIUS), theme::HOVER);
                }
                let (icon, color) = match item.kind {
                    Some(SourceKind::Image) => {
                        (Icon::Image, egui::Color32::from_rgb(240, 150, 110))
                    }
                    _ => (Icon::Cube, egui::Color32::from_rgb(200, 150, 255)),
                };
                icons::paint(
                    painter,
                    egui::Rect::from_center_size(
                        egui::pos2(rect.left() + 14.0, rect.center().y),
                        egui::Vec2::splat(15.0),
                    ),
                    icon,
                    color,
                );
                let text = painter.with_clip_rect(rect.shrink2(egui::vec2(0.0, 1.0)));
                text.text(
                    egui::pos2(rect.left() + 30.0, rect.top() + 12.0),
                    Align2::LEFT_CENTER,
                    item.name(),
                    FontId::proportional(12.5),
                    theme::TEXT,
                );
                let (status, status_color) = status(item);
                text.text(
                    egui::pos2(rect.left() + 30.0, rect.top() + 27.0),
                    Align2::LEFT_CENTER,
                    format!(
                        "{}  ·  {status}",
                        item.kind.map_or("?", SourceKind::label).to_uppercase()
                    ),
                    FontId::monospace(9.5),
                    status_color,
                );
                if response.clicked() {
                    dialog.selected = index;
                }
                response.context_menu(|ui| {
                    if ui.button("Remove from the Batch").clicked() {
                        remove = Some(index);
                        ui.close();
                    }
                });
            }
        });
    if let Some(index) = remove {
        dialog.items.remove(index);
        dialog.selected = dialog.selected.min(dialog.items.len().saturating_sub(1));
    }
    ui.add_space(4.0);
    add_files(ui, dialog);
}

/// How reading a file went, in a few words, and the colour to say it in.
fn status(item: &DialogItem) -> (String, egui::Color32) {
    if let Some(error) = &item.error {
        let _ = error;
        return ("failed".into(), theme::ERROR);
    }
    match item.preview() {
        None => ("reading...".into(), theme::TEXT_TERTIARY),
        Some(Err(_)) => ("cannot read".into(), theme::ERROR),
        Some(Ok(preview)) => {
            let what = match preview.size {
                Some([w, h]) => format!("{w} x {h}"),
                None => format!("{} tris", preview.triangles),
            };
            match preview.warnings.len() {
                0 => (what, theme::TEXT_TERTIARY),
                n => (
                    format!("{what}, {n} warning{}", if n == 1 { "" } else { "s" }),
                    theme::WARNING,
                ),
            }
        }
    }
}

/// The Add field and the small browser under the list.
fn add_files(ui: &mut egui::Ui, dialog: &mut ImportDialog) {
    let ctx = ui.ctx().clone();
    ui.horizontal(|ui| {
        let response = ui.add(
            egui::TextEdit::singleline(&mut dialog.add_path)
                .hint_text("Path to a file or a folder")
                .desired_width(ui.available_width() - 62.0),
        );
        let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if (widgets::icon_button(
            ui,
            Icon::Plus,
            "Add this file, or every file in this folder",
        )
        .clicked()
            || enter)
            && !dialog.add_path.trim().is_empty()
        {
            let path = PathBuf::from(dialog.add_path.trim().trim_matches('"'));
            if path.exists() {
                dialog.add(vec![path], Some(&ctx));
                dialog.add_path.clear();
            } else {
                dialog.message = Some(format!("`{}` is not there", path.display()));
            }
        }
        if widgets::icon_button(ui, Icon::Folder, "Browse for files").clicked() {
            dialog.browsing = match dialog.browsing {
                Some(_) => None,
                None => Some(start_folder(&dialog.add_path)),
            };
        }
    });
    let Some(folder) = dialog.browsing.clone() else {
        return;
    };
    egui::Frame::new()
        .fill(theme::INSET)
        .corner_radius(theme::RADIUS)
        .inner_margin(egui::Margin::same(4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if widgets::icon_button(ui, Icon::Undo, "Up a folder").clicked()
                    && let Some(parent) = folder.parent()
                {
                    dialog.browsing = Some(parent.to_path_buf());
                }
                ui.label(
                    RichText::new(folder.display().to_string())
                        .monospace()
                        .size(10.5)
                        .color(theme::TEXT_SECONDARY),
                );
            });
            egui::ScrollArea::vertical()
                .id_salt("import_browser")
                .max_height(150.0)
                .show(ui, |ui| {
                    let mut entries: Vec<PathBuf> = std::fs::read_dir(&folder)
                        .map(|read| read.filter_map(Result::ok).map(|e| e.path()).collect())
                        .unwrap_or_default();
                    entries.sort_by_key(|p| {
                        (!p.is_dir(), p.file_name().map(|n| n.to_ascii_lowercase()))
                    });
                    for path in entries {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        if name.starts_with('.') {
                            continue;
                        }
                        if path.is_dir() {
                            if ui
                                .selectable_label(false, format!("{name}/"))
                                .on_hover_text("Open; right-click to add every file in it")
                                .clicked()
                            {
                                dialog.browsing = Some(path.clone());
                            }
                        } else if ackee_editor_core::import::is_importable(&path) {
                            let added = dialog.items.iter().any(|i| i.item.source == path);
                            if ui.selectable_label(added, &name).clicked() && !added {
                                dialog.add(vec![path.clone()], Some(&ctx));
                            }
                        }
                    }
                });
        });
}

/// Where the browser starts: the folder of the path typed, else the home folder.
fn start_folder(typed: &str) -> PathBuf {
    let typed = PathBuf::from(typed.trim());
    if typed.is_dir() {
        return typed;
    }
    if let Some(parent) = typed.parent().filter(|p| p.is_dir()) {
        return parent.to_path_buf();
    }
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .filter(|home| home.is_dir())
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
}

/// The selected file: what reading it found, its settings, its licence.
fn details(ui: &mut egui::Ui, dialog: &mut ImportDialog) {
    let count = dialog.items.len();
    let Some(item) = dialog.items.get_mut(dialog.selected) else {
        return;
    };
    ui.label(
        RichText::new(item.item.source.display().to_string())
            .monospace()
            .size(10.5)
            .color(theme::TEXT_TERTIARY),
    );
    if let Some(error) = &item.error {
        ui.label(RichText::new(error).color(theme::ERROR));
    }
    // An image's preview, uploaded once it has been read.
    if item.thumbnail.is_none()
        && let Some(Ok(preview)) = item.preview()
        && let Some(image) = &preview.thumbnail
    {
        let picture = egui::ColorImage::from_rgba_unmultiplied(
            [image.width as usize, image.height as usize],
            &image.rgba8,
        );
        let name = format!("import preview {}", item.item.source.display());
        item.thumbnail = Some(
            ui.ctx()
                .load_texture(name, picture, egui::TextureOptions::LINEAR),
        );
    }
    let thumbnail = item.thumbnail.clone();
    ui.add_space(4.0);
    widgets::card(
        ui,
        "import_report",
        Icon::Info,
        theme::INFO,
        "What it holds",
        item.kind.map(|k| (k.label(), theme::TEXT_TERTIARY)),
        |_| {},
        |ui| match item.preview() {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Reading the file...").color(theme::TEXT_TERTIARY));
                });
            }
            Some(Err(error)) => {
                ui.label(RichText::new(error).color(theme::ERROR));
            }
            Some(Ok(preview)) => {
                report(ui, preview);
                if let Some(texture) = &thumbnail {
                    let size = texture.size_vec2();
                    let scale = (ackee_editor_core::import::PREVIEW_SIZE as f32
                        / size.x.max(size.y).max(1.0))
                    .min(1.0);
                    ui.add_space(4.0);
                    ui.image((texture.id(), size * scale));
                }
            }
        },
    );

    let mut apply_settings = false;
    let mut apply_licence = false;
    let model = item.kind.is_some_and(SourceKind::is_model);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Name").color(theme::TEXT_SECONDARY));
        let mut name = item.item.name.clone().unwrap_or_default();
        let stem = item
            .item
            .source
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if ui
            .add(
                egui::TextEdit::singleline(&mut name)
                    .hint_text(stem)
                    .desired_width(220.0),
            )
            .changed()
        {
            item.item.name = (!name.trim().is_empty()).then_some(name);
        }
        ui.checkbox(&mut item.item.overwrite, "Overwrite")
            .on_hover_text("Write over a file of the same name that another source made");
    });

    if model {
        widgets::card(
            ui,
            "import_settings",
            Icon::Wrench,
            theme::ACCENT,
            "Settings",
            None,
            |ui| {
                if count > 1
                    && ui
                        .small_button("Apply to all")
                        .on_hover_text("Give every model in the batch these settings")
                        .clicked()
                {
                    apply_settings = true;
                }
            },
            |ui| settings_form(ui, &mut item.item.settings),
        );
    }
    widgets::card(
        ui,
        "import_licence",
        Icon::File,
        theme::OK,
        "Licence",
        None,
        |ui| {
            if count > 1
                && ui
                    .small_button("Apply to all")
                    .on_hover_text("Give every file in the batch this licence")
                    .clicked()
            {
                apply_licence = true;
            }
        },
        |ui| licence_form(ui, &mut item.item.licence),
    );

    let settings = item.item.settings.clone();
    let licence = item.item.licence.clone();
    if apply_settings {
        for other in &mut dialog.items {
            if other.kind.is_some_and(SourceKind::is_model) {
                other.item.settings = settings.clone();
            }
        }
    }
    if apply_licence {
        for other in &mut dialog.items {
            other.item.licence = licence.clone();
        }
    }
}

/// The numbers reading a source found, and its warnings.
fn report(ui: &mut egui::Ui, preview: &SourcePreview) {
    let line = match preview.size {
        Some([w, h]) => format!("{w} x {h} pixels"),
        None => {
            let mut parts = vec![
                format!("{} primitives", preview.primitives),
                format!("{} triangles", preview.triangles),
                format!("{} vertices", preview.vertices),
                format!("{} materials", preview.materials),
            ];
            if preview.images > 0 {
                parts.push(format!("{} images", preview.images));
            }
            if preview.joints > 0 {
                parts.push(format!("{} joints", preview.joints));
            }
            if preview.animations > 0 {
                parts.push(format!("{} clips", preview.animations));
            }
            parts.join("  ·  ")
        }
    };
    ui.label(RichText::new(line).color(theme::TEXT));
    if preview.copy_as_is {
        ui.label(
            RichText::new("Copied as it is, with the files it names: nothing in it needs changing")
                .size(11.5)
                .color(theme::TEXT_TERTIARY),
        );
    }
    for warning in &preview.warnings {
        ui.horizontal_wrapped(|ui| {
            widgets::icon(ui, Icon::Warning, theme::WARNING);
            ui.label(RichText::new(warning).size(11.5).color(theme::WARNING));
        });
    }
}

/// A model's import settings as a form.
pub fn settings_form(ui: &mut egui::Ui, settings: &mut ImportSettings) {
    egui::Grid::new(ui.id().with("import settings"))
        .num_columns(2)
        .spacing([14.0, 6.0])
        .show(ui, |ui| {
            ui.label("Scale");
            ui.add(
                egui::DragValue::new(&mut settings.scale)
                    .speed(0.01)
                    .range(0.0001..=10_000.0),
            )
            .on_hover_text("On top of the source's own units, which become metres");
            ui.end_row();

            ui.label("Up axis");
            widgets::segmented(
                ui,
                &mut settings.up_axis,
                &[
                    (UpAxis::Auto, "Auto"),
                    (UpAxis::Y, "Y up"),
                    (UpAxis::Z, "Z up"),
                ],
            );
            ui.end_row();

            ui.label("Merge meshes");
            ui.checkbox(&mut settings.merge_meshes, "")
                .on_hover_text("One primitive per material for everything static");
            ui.end_row();

            ui.label("Tangents");
            widgets::segmented(
                ui,
                &mut settings.tangents,
                &[
                    (TangentImport::Keep, "Keep"),
                    (TangentImport::Regenerate, "Regenerate"),
                ],
            );
            ui.end_row();

            ui.label("Collider");
            egui::ComboBox::from_id_salt(ui.id().with("collider"))
                .selected_text(collider_label(settings.collider))
                .show_ui(ui, |ui| {
                    for collider in [
                        ColliderImport::None,
                        ColliderImport::Convention,
                        ColliderImport::Box,
                        ColliderImport::Convex,
                        ColliderImport::Mesh,
                        ColliderImport::Decompose,
                    ] {
                        ui.selectable_value(
                            &mut settings.collider,
                            collider,
                            collider_label(collider),
                        );
                    }
                });
            ui.end_row();

            ui.label("Levels of detail");
            ui.horizontal(|ui| {
                let mut generate = settings.lods.is_some();
                if ui
                    .checkbox(&mut generate, "")
                    .on_hover_text("Make coarser levels with the simplifier")
                    .changed()
                {
                    settings.lods = generate.then(AutoLods::default);
                }
                if let Some(lods) = &mut settings.lods {
                    ui.add(
                        egui::DragValue::new(&mut lods.count)
                            .range(1..=8)
                            .suffix(" levels"),
                    );
                    ui.add(
                        egui::DragValue::new(&mut lods.ratio)
                            .speed(0.01)
                            .range(0.05..=0.95)
                            .prefix("keep "),
                    )
                    .on_hover_text(
                        "Each level keeps this share of the triangles of the one before",
                    );
                }
            });
            ui.end_row();

            ui.label("Bake maps");
            let mut bake = settings.mesh_maps.is_some();
            if ui
                .checkbox(&mut bake, "from a high-poly mesh")
                .on_hover_text(
                    "Bake normal, occlusion and other maps from a high-poly model onto this \
                     one's UVs, written beside it with a material that wears them",
                )
                .changed()
            {
                settings.mesh_maps = bake.then(MeshMapImport::default);
            }
            ui.end_row();
            if let Some(maps) = &mut settings.mesh_maps {
                mesh_map_rows(ui, maps);
            }
        });
}

/// The rows of a model's mesh-map bake (Phase 57h): the high-poly model, the cage, the size,
/// how far out the rays start and which maps are written.
fn mesh_map_rows(ui: &mut egui::Ui, maps: &mut MeshMapImport) {
    ui.label("High-poly model");
    ui.add(
        egui::TextEdit::singleline(&mut maps.high_poly)
            .hint_text("a model file: absolute, or from the folder it goes into")
            .desired_width(260.0),
    );
    ui.end_row();

    ui.label("Cage");
    let mut cage = maps.cage.clone().unwrap_or_default();
    if ui
        .add(
            egui::TextEdit::singleline(&mut cage)
                .hint_text("optional: this model moved out round the high-poly one")
                .desired_width(260.0),
        )
        .changed()
    {
        maps.cage = (!cage.trim().is_empty()).then_some(cage);
    }
    ui.end_row();

    ui.label("Size");
    egui::ComboBox::from_id_salt(ui.id().with("mesh map size"))
        .selected_text(format!("{0} × {0}", maps.size))
        .show_ui(ui, |ui| {
            for size in [256, 512, 1024, 2048, 4096] {
                ui.selectable_value(&mut maps.size, size, format!("{size} × {size}"));
            }
        });
    ui.end_row();

    ui.label("Ray distance");
    ui.add_enabled(
        maps.cage.is_none(),
        egui::DragValue::new(&mut maps.ray_distance)
            .speed(0.001)
            .range(0.0001..=10.0)
            .suffix(" m"),
    )
    .on_hover_text(
        "How far out along the normals the rays start, and half how far they look: the cage \
         a cage mesh replaces",
    );
    ui.end_row();

    ui.label("Occlusion rays");
    ui.add(
        egui::DragValue::new(&mut maps.ao_rays)
            .range(1..=256)
            .suffix(" a texel"),
    );
    ui.end_row();

    ui.label("Maps");
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut maps.normal, "Normal");
        ui.checkbox(&mut maps.ambient_occlusion, "Occlusion");
        ui.checkbox(&mut maps.thickness, "Thickness");
        ui.checkbox(&mut maps.curvature, "Curvature");
        ui.checkbox(&mut maps.position, "Position");
    });
    ui.end_row();
}

pub fn collider_label(collider: ColliderImport) -> &'static str {
    match collider {
        ColliderImport::None => "None",
        ColliderImport::Convention => "By name (UCX_, UBX_, USP_)",
        ColliderImport::Box => "Box",
        ColliderImport::Convex => "Convex hull",
        ColliderImport::Mesh => "Triangle mesh",
        ColliderImport::Decompose => "Convex pieces",
    }
}

/// The licence fields, which write the file's `LICENSES.md` line.
fn licence_form(ui: &mut egui::Ui, licence: &mut Licence) {
    egui::Grid::new(ui.id().with("licence"))
        .num_columns(2)
        .spacing([14.0, 6.0])
        .show(ui, |ui| {
            ui.label("Author");
            ui.add(egui::TextEdit::singleline(&mut licence.author).desired_width(260.0));
            ui.end_row();
            ui.label("Licence");
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut licence.licence)
                        .hint_text("SPDX, such as CC0-1.0")
                        .desired_width(170.0),
                );
                egui::ComboBox::from_id_salt(ui.id().with("common"))
                    .selected_text("")
                    .width(24.0)
                    .show_ui(ui, |ui| {
                        for id in COMMON_LICENCES {
                            if ui.selectable_label(licence.licence == *id, *id).clicked() {
                                licence.licence = (*id).to_owned();
                            }
                        }
                    });
            });
            ui.end_row();
            ui.label("Source URL");
            ui.add(
                egui::TextEdit::singleline(&mut licence.source_url)
                    .hint_text("https://")
                    .desired_width(260.0),
            );
            ui.end_row();
        });
    let note = match licence.validate() {
        Err(error) => RichText::new(error).color(theme::WARNING),
        Ok(()) if licence.is_empty() => RichText::new(
            "Without a licence the file is imported with no LICENSES.md line, and the \
             Problems panel will say so",
        )
        .color(theme::TEXT_TERTIARY),
        Ok(()) => {
            RichText::new("Writes a line in the nearest LICENSES.md").color(theme::TEXT_TERTIARY)
        }
    };
    ui.label(note.size(11.0));
}

/// The destination folder: a field, and the asset directory's folders to pick from.
fn destination(ui: &mut egui::Ui, editor: &Editor, state: &UiState, dialog: &mut ImportDialog) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Into").color(theme::TEXT_SECONDARY));
        let root = editor
            .asset_root()
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        ui.label(
            RichText::new(format!("{root}/"))
                .monospace()
                .color(theme::TEXT_TERTIARY),
        );
        ui.add(
            egui::TextEdit::singleline(&mut dialog.into)
                .font(egui::TextStyle::Monospace)
                .hint_text("the asset directory itself")
                .desired_width(280.0),
        )
        .on_hover_text("A folder that does not exist yet is made");
        if widgets::icon_button(ui, Icon::Folder, "Pick a folder of the asset directory").clicked()
        {
            dialog.picking_folder = !dialog.picking_folder;
        }
    });
    if !dialog.picking_folder {
        return;
    }
    let folders: Vec<(usize, PathBuf, String)> = state
        .content_tree
        .as_ref()
        .map(|(_, folders)| folders.clone())
        .unwrap_or_else(|| {
            let mut folders = vec![(0, editor.asset_root().to_path_buf(), "assets".into())];
            for entry in ackee_editor_core::assets::list_directory(editor.asset_root())
                .unwrap_or_default()
                .into_iter()
                .filter(|e| e.kind == ackee_editor_core::assets::AssetKind::Folder)
            {
                folders.push((1, entry.path, entry.name));
            }
            folders
        });
    egui::ScrollArea::vertical()
        .id_salt("import_folders")
        .max_height(110.0)
        .show(ui, |ui| {
            for (depth, path, name) in folders {
                let relative =
                    ackee_project::relative_to(&path, editor.asset_root()).unwrap_or_default();
                let chosen = relative == dialog.into;
                ui.horizontal(|ui| {
                    ui.add_space(depth as f32 * 12.0);
                    if ui.selectable_label(chosen, name).clicked() {
                        dialog.into = relative.clone();
                        dialog.picking_folder = false;
                    }
                });
            }
        });
}
