//! The asset inspector, the Preview tab and the import problems (Phase 24).
//!
//! Clicking a tile in the content browser shows the asset in the inspector until an entity is
//! picked again. A model shows its `<model>.model.ron` as a form (Apply saves it as an undo
//! step, and imports again when the import settings changed), its cost — triangles and
//! vertices per level, the cooked size, the block format and memory of its textures on each
//! tier — and its import report, under **Reimport**, **Open Source File** and **References**.
//! A texture shows its size, its format and what it costs, and its `<texture>.texture.ron` as
//! a form: the size limit per tier, colour space, compression, mip filter, a DirectX normal
//! map's green and the channel packing, saved as an undo step, with the cost and the preview
//! following what the file says.
//!
//! The Preview tab shows the same asset on its own, drawn by the material editor's offscreen
//! renderer: a model orbited over an HDRI, lit, unlit, as a wireframe, as normals or as its
//! UV layout, level by level; a texture a channel at a time; a material on a sphere.
//!
//! What is slow — loading and encoding a large model, decoding a large image, walking the
//! asset directory for problems — happens on worker threads, as the texture thumbnails do.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime};

use ackee_editor_core::Editor;
use ackee_editor_core::asset_inspector::{
    AssetProblem, Channel, LevelInfo, ModelAsset, TextureInfo, TierCost, encoding_label,
    human_bytes,
};
use ackee_editor_core::assets::{AssetKind, classify};
use ackee_editor_core::material_editor::{MaterialPreview, PreviewShape, PreviewView};
use ackee_engine::asset::TextureEncoding;
use ackee_engine::scene::format::{ModelSettings, ShapeDesc};
use ackee_engine::scene::texture_settings::{
    Channel as SourceChannel, ChannelMap, MipFilter, TextureColorSpace, TextureCompression,
    TextureSettings,
};
use egui::{RichText, Sense};

use crate::app::{Dialog, PendingAction, Tab, UiState};
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

/// The side of the Preview tab's picture, in pixels.
const PREVIEW_SIZE: u32 = 512;
/// How often the Problems panel walks the asset directory while it is open.
const PROBLEM_SCAN: Duration = Duration::from_secs(5);
/// The longer side of an image in the channel viewer.
const CHANNEL_VIEW: u32 = 1024;

/// A model's inspection: being made on a worker, or made.
enum ModelState {
    Loading(Receiver<Result<ModelAsset, String>>),
    Loaded(Box<Result<ModelAsset, String>>),
}

struct ModelJob {
    path: PathBuf,
    /// The model's and its settings file's modification times when it was read, so a
    /// reimport or a saved form reads it again.
    stamp: (Option<SystemTime>, Option<SystemTime>),
    state: ModelState,
}

/// A channel of a texture for the viewer: being decoded, or uploaded.
enum ImageState {
    Decoding(Receiver<Option<egui::ColorImage>>),
    Ready(Option<egui::TextureHandle>),
}

/// A cooked texture's encoding and levels, for the texture viewer (Phase 75f).
type CookedLevels = (TextureEncoding, Vec<LevelInfo>);

/// What the texture viewer shows: the channel, the mip level and whether as cooked.
type ViewWanted = (Channel, usize, bool);

/// The asset inspector's and the Preview tab's state.
#[derive(Default)]
pub struct AssetPanel {
    model: Option<ModelJob>,
    texture: Option<(PathBuf, TextureStamp, Result<TextureInfo, String>)>,
    /// The settings form: the model it is for and the settings as edited.
    pub form: Option<(PathBuf, ModelSettings)>,
    /// The texture settings form: the texture it is for and the settings as edited.
    pub texture_form: Option<(PathBuf, TextureSettings)>,
    /// The Preview tab's world, made when the tab first draws.
    pub preview: Option<MaterialPreview>,
    /// The preview's picture, registered with egui.
    pub preview_texture: Option<egui::TextureId>,
    /// The asset the Preview tab shows.
    pub shown: Option<PathBuf>,
    /// The level of detail the preview draws.
    pub lod: usize,
    pub channel: Channel,
    /// The texture viewer's mip level and whether it shows the texture as cooked (Phase 75f):
    /// block-compressed and decoded as a GPU samples it, rather than the source.
    pub mip: usize,
    pub cooked: bool,
    /// The cooked texture's levels, for the viewer's list: encoding and each level's size.
    levels: Option<(PathBuf, TextureStamp, CookedLevels)>,
    pending_levels: Option<(PathBuf, TextureStamp, Receiver<CookedLevels>)>,
    /// The HDRI lighting the preview (relative to the asset root); the scene's sky without.
    pub hdri: Option<String>,
    image: Option<(PathBuf, ViewWanted, TextureStamp, ImageState)>,
    /// The problems the last walk of the asset directory found.
    pub problems: Vec<AssetProblem>,
    scan: Option<Receiver<Vec<AssetProblem>>>,
    scanned: Option<Instant>,
    pub message: Option<String>,
    /// The data table open in the inspector (Phase 54c), edited as a grid.
    pub table: Option<crate::gameplay::TableEditor>,
}

impl std::fmt::Debug for AssetPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AssetPanel")
            .field("shown", &self.shown)
            .field("problems", &self.problems.len())
            .finish_non_exhaustive()
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn model_stamp(model: &Path) -> (Option<SystemTime>, Option<SystemTime>) {
    (modified(model), modified(&ModelSettings::path_for(model)))
}

/// A texture's and its settings file's modification times: either changing reads it again.
type TextureStamp = (Option<SystemTime>, Option<SystemTime>);

fn texture_stamp(texture: &Path) -> TextureStamp {
    (
        modified(texture),
        modified(&TextureSettings::path_for(texture)),
    )
}

impl AssetPanel {
    /// The inspection of a model: started on a worker when the path or the files changed,
    /// `None` while it is being made.
    fn model(
        &mut self,
        ctx: &egui::Context,
        root: &Path,
        path: &Path,
    ) -> Option<&Result<ModelAsset, String>> {
        let stamp = model_stamp(path);
        let stale = self
            .model
            .as_ref()
            .is_none_or(|job| job.path != path || job.stamp != stamp);
        if stale {
            let (sender, receiver) = channel();
            let (root, model, ctx) = (root.to_path_buf(), path.to_path_buf(), ctx.clone());
            std::thread::spawn(move || {
                let _ = sender.send(ackee_editor_core::asset_inspector::inspect_model_file(
                    &root, &model,
                ));
                ctx.request_repaint();
            });
            self.model = Some(ModelJob {
                path: path.to_path_buf(),
                stamp,
                state: ModelState::Loading(receiver),
            });
        }
        let job = self.model.as_mut().expect("made above");
        if let ModelState::Loading(receiver) = &job.state
            && let Ok(result) = receiver.try_recv()
        {
            job.state = ModelState::Loaded(Box::new(result));
        }
        match &job.state {
            ModelState::Loaded(result) => Some(result),
            ModelState::Loading(_) => None,
        }
    }

    /// Reads an asset now rather than on a worker: for screenshots, which want the finished
    /// panel on their first frame.
    pub fn load_now(&mut self, editor: &Editor, path: &Path) {
        match classify(path) {
            AssetKind::Model | AssetKind::VirtualMesh => {
                let result = ackee_editor_core::asset_inspector::inspect_model_file(
                    editor.asset_root(),
                    path,
                );
                self.model = Some(ModelJob {
                    path: path.to_path_buf(),
                    stamp: model_stamp(path),
                    state: ModelState::Loaded(Box::new(result)),
                });
            }
            AssetKind::Texture => {
                self.texture = Some((
                    path.to_path_buf(),
                    texture_stamp(path),
                    ackee_editor_core::asset_inspector::inspect_texture(path),
                ));
            }
            _ => {}
        }
    }

    /// A texture's header and settings, read again when either file changes (it is only the
    /// header).
    fn texture(&mut self, path: &Path) -> &Result<TextureInfo, String> {
        let stamp = texture_stamp(path);
        let stale = self
            .texture
            .as_ref()
            .is_none_or(|(seen, at, _)| seen != path || *at != stamp);
        if stale {
            self.texture = Some((
                path.to_path_buf(),
                stamp,
                ackee_editor_core::asset_inspector::inspect_texture(path),
            ));
        }
        &self.texture.as_ref().expect("made above").2
    }

    /// Walks the asset directory for problems every few seconds, on a worker.
    pub fn scan_problems(&mut self, ctx: &egui::Context, root: &Path) {
        if let Some(receiver) = &self.scan
            && let Ok(problems) = receiver.try_recv()
        {
            self.problems = problems;
            self.scan = None;
        }
        if self.scan.is_some() || self.scanned.is_some_and(|at| at.elapsed() < PROBLEM_SCAN) {
            return;
        }
        self.scanned = Some(Instant::now());
        let (sender, receiver) = channel();
        let (root, ctx) = (root.to_path_buf(), ctx.clone());
        std::thread::spawn(move || {
            let _ = sender.send(ackee_editor_core::asset_inspector::scan_asset_problems(
                &root,
            ));
            ctx.request_repaint();
        });
        self.scan = Some(receiver);
    }

    /// Makes the next walk happen at once: after an import.
    pub fn rescan_soon(&mut self) {
        self.scanned = None;
    }

    /// Draws the Preview tab's picture (the editor does this after the scene).
    pub fn render_preview(&mut self) -> Result<(), String> {
        let Some(preview) = &mut self.preview else {
            return Ok(());
        };
        preview.render(PREVIEW_SIZE)
    }
}

/// Shows an asset in the inspector and, when the Preview tab is open, there too. Remembers
/// the entity selection of the moment, so picking another entity goes back to it.
pub fn select(editor: &Editor, state: &mut UiState, path: PathBuf) {
    // The same spelling the asset root has, so paths relative to it come out.
    let path = ackee_project::normalize(&path).unwrap_or(path);
    state.asset.message = None;
    state.asset_selection = Some((path.clone(), editor.selection()));
    state.asset.shown = Some(path);
    state.asset.lod = 0;
}

/// The asset the inspector shows, if it still shows one: an asset clicked since the entity
/// selection last changed.
pub fn selected(editor: &Editor, state: &mut UiState) -> Option<PathBuf> {
    match &state.asset_selection {
        Some((path, entity)) if *entity == editor.selection() && path.exists() => {
            Some(path.clone())
        }
        Some(_) => {
            state.asset_selection = None;
            None
        }
        None => None,
    }
}

fn relative(editor: &Editor, path: &Path) -> String {
    ackee_project::relative_to(path, editor.asset_root())
        .unwrap_or_else(|| path.display().to_string())
}

/// The inspector's view of an asset.
pub fn inspector(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, path: &Path) {
    let kind = classify(path);
    let (icon, tint) = crate::content::look(kind);
    ui.horizontal(|ui| {
        let (tile, _) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), Sense::hover());
        ui.painter().rect_filled(tile, 6.0, theme::RAISED);
        crate::icons::paint(
            ui.painter(),
            egui::Rect::from_center_size(tile.center(), egui::Vec2::splat(15.0)),
            icon,
            tint,
        );
        ui.vertical(|ui| {
            ui.label(
                RichText::new(
                    path.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                )
                .font(theme::semibold(13.5))
                .color(theme::TEXT),
            );
            ui.label(
                RichText::new(format!("{}  ·  {}", kind.label(), relative(editor, path)))
                    .monospace()
                    .size(10.0)
                    .color(theme::TEXT_TERTIARY),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::icon_button(ui, Icon::Close, "Back to the selected entity").clicked() {
                state.asset_selection = None;
            }
        });
    });
    ui.add_space(4.0);

    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            match kind {
                AssetKind::Model | AssetKind::VirtualMesh => model(ui, editor, state, path),
                AssetKind::Texture => texture(ui, editor, state, path),
                AssetKind::Material => {
                    actions(ui, editor, state, path, None);
                    ui.label(
                        RichText::new("Double-click it, or Edit, to open it in the Material tab")
                            .color(theme::TEXT_TERTIARY),
                    );
                    if widgets::button(ui, Some(Icon::Sphere), "Edit", ButtonKind::Accent).clicked()
                    {
                        state.pending = Some(PendingAction::OpenMaterial(path.to_path_buf()));
                    }
                }
                _ if path
                    .to_string_lossy()
                    .ends_with(ackee_engine::gameplay::rules::tables::TABLE_SUFFIX) =>
                {
                    actions(ui, editor, state, path, None);
                    let open = state.asset.table.as_ref().and_then(|t| t.path.as_deref());
                    if open != Some(path) {
                        match crate::gameplay::TableEditor::open(path) {
                            Ok(table) => state.asset.table = Some(table),
                            Err(error) => {
                                state.asset.table = None;
                                ui.label(RichText::new(error).color(theme::ERROR));
                            }
                        }
                    }
                    if let Some(table) = state.asset.table.as_mut() {
                        crate::gameplay::table_ui(ui, table);
                    }
                }
                _ => {
                    actions(ui, editor, state, path, None);
                    let bytes = std::fs::metadata(path).map_or(0, |m| m.len());
                    ui.label(RichText::new(human_bytes(bytes)).color(theme::TEXT_SECONDARY));
                }
            }
            if let Some(message) = &state.asset.message {
                ui.add_space(4.0);
                ui.label(RichText::new(message).color(theme::ERROR));
            }
        });
}

/// Reimport, Open Source File, References and Preview, above an asset.
fn actions(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    path: &Path,
    source: Option<(PathBuf, bool)>,
) {
    ui.horizontal_wrapped(|ui| {
        if let Some((source, exists)) = &source {
            let editing = editor.is_editing();
            if ui
                .add_enabled_ui(*exists && editing, |ui| {
                    widgets::button(ui, Some(Icon::Refresh), "Reimport", ButtonKind::Accent)
                })
                .inner
                .on_hover_text(format!(
                    "Import it again from {} with the settings below",
                    source.display()
                ))
                .clicked()
            {
                match editor.reimport_model(path) {
                    Ok(file) => {
                        state.notify(format!(
                            "Reimported {}",
                            file.asset.file_name().unwrap_or_default().to_string_lossy()
                        ));
                        state.asset.form = None;
                        if let Some(preview) = &mut state.asset.preview {
                            preview.reload();
                        }
                    }
                    Err(error) => state.asset.message = Some(error),
                }
            }
            if ui
                .add_enabled_ui(*exists, |ui| {
                    widgets::button(ui, Some(Icon::File), "Open Source File", ButtonKind::Normal)
                })
                .inner
                .on_hover_text("Open it in the program the system gives its kind")
                .clicked()
                && let Err(error) = ackee_editor_core::asset_inspector::open_in_default_app(source)
            {
                state.error(error);
            }
        } else if widgets::button(ui, Some(Icon::File), "Open", ButtonKind::Normal)
            .on_hover_text("Open it in the program the system gives its kind")
            .clicked()
            && let Err(error) = ackee_editor_core::asset_inspector::open_in_default_app(path)
        {
            state.error(error);
        }
        if widgets::button(ui, Some(Icon::Link), "References", ButtonKind::Normal)
            .on_hover_text("What refers to it")
            .clicked()
        {
            let (files, in_scene) = crate::content::referrers(editor, path);
            state.dialog = Some(Dialog::AssetReferences {
                path: path.to_path_buf(),
                files,
                in_scene,
            });
        }
        if widgets::button(ui, Some(Icon::Eye), "Preview", ButtonKind::Normal)
            .on_hover_text("Show it on its own in the Preview tab")
            .clicked()
        {
            state.asset.shown = Some(path.to_path_buf());
            state.pending = Some(PendingAction::ShowTab(Tab::Preview));
        }
    });
    ui.add_space(4.0);
}

fn model(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, path: &Path) {
    let root = editor.asset_root().to_path_buf();
    let ctx = ui.ctx().clone();
    let Some(result) = state.asset.model(&ctx, &root, path) else {
        actions(ui, editor, state, path, None);
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Reading the model...").color(theme::TEXT_TERTIARY));
        });
        return;
    };
    let asset = match result {
        Ok(asset) => asset.clone(),
        Err(error) => {
            let error = error.clone();
            actions(ui, editor, state, path, None);
            ui.label(RichText::new(error).color(theme::ERROR));
            return;
        }
    };
    let source = asset
        .source
        .clone()
        .map(|source| (source.clone(), source.is_file()));
    actions(ui, editor, state, path, source);

    if asset.settings.import.is_some() {
        let (text, color) = match asset.source_changed {
            Some(true) => (
                "The source has changed since it was imported",
                theme::WARNING,
            ),
            Some(false) => ("Up to date with its source", theme::OK),
            None => ("Its source cannot be read", theme::ERROR),
        };
        ui.horizontal(|ui| {
            widgets::dot(ui, color);
            ui.label(RichText::new(text).size(11.5).color(theme::TEXT_SECONDARY));
        });
    }

    settings_card(ui, editor, state, path, &asset);
    cost_card(ui, &asset);
    report_card(ui, &asset);
}

/// The `<model>.model.ron` as a form: Apply saves it (one undo step, with a reimport when the
/// import settings changed), Revert goes back to the file.
fn settings_card(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    path: &Path,
    asset: &ModelAsset,
) {
    if state
        .asset
        .form
        .as_ref()
        .is_none_or(|(seen, _)| seen != path)
    {
        state.asset.form = Some((path.to_path_buf(), asset.settings.clone()));
    }
    let form = &mut state.asset.form.as_mut().expect("set above").1;
    let dirty = *form != asset.settings;
    let mut apply = false;
    let mut revert = false;
    widgets::card(
        ui,
        "asset_model_settings",
        Icon::Wrench,
        theme::ACCENT,
        "Model Settings",
        dirty.then_some(("unsaved", theme::ACCENT)),
        |_| {},
        |ui| {
            ui.label(
                RichText::new(format!(
                    "{}",
                    ModelSettings::path_for(path)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                ))
                .monospace()
                .size(10.5)
                .color(theme::TEXT_TERTIARY),
            );
            egui::Grid::new("asset_model_settings_grid")
                .num_columns(2)
                .spacing([14.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Virtual geometry");
                    ui.checkbox(&mut form.virtual_geometry, "")
                        .on_hover_text("Cook it as a cluster DAG, whatever a scene calls it");
                    ui.end_row();
                    ui.label("Level fade");
                    ui.add(
                        egui::DragValue::new(&mut form.lod_fade)
                            .speed(0.005)
                            .range(0.0..=0.5),
                    )
                    .on_hover_text(
                        "How wide the crossover between two levels is, as a share of the \
                         threshold; 0 is the default, 0.1",
                    );
                    ui.end_row();
                    for (index, lod) in form.lods.iter_mut().enumerate() {
                        ui.label(format!("Level {index}"));
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::DragValue::new(&mut lod.screen_size)
                                    .speed(0.005)
                                    .range(0.0..=1.0)
                                    .prefix("from "),
                            );
                            ui.label(
                                RichText::new(
                                    lod.model.clone().unwrap_or_else(|| "the model".into()),
                                )
                                .monospace()
                                .size(10.5)
                                .color(theme::TEXT_TERTIARY),
                            );
                        });
                        ui.end_row();
                    }
                });
            brought_with_it(ui, form);
            if let Some(import) = &mut form.import {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("Imported from {}", import.source))
                        .monospace()
                        .size(10.5)
                        .color(theme::TEXT_TERTIARY),
                );
                crate::import::settings_form(ui, import);
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let editing = editor.is_editing();
                if ui
                    .add_enabled_ui(dirty && editing, |ui| {
                        widgets::button(ui, Some(Icon::Check), "Apply", ButtonKind::Accent)
                    })
                    .inner
                    .on_hover_text(
                        "Save the settings file (an undo step); a changed import is imported again",
                    )
                    .clicked()
                {
                    apply = true;
                }
                if ui
                    .add_enabled_ui(dirty, |ui| {
                        widgets::button(ui, Some(Icon::Undo), "Revert", ButtonKind::Normal)
                    })
                    .inner
                    .clicked()
                {
                    revert = true;
                }
            });
        },
    );
    let settings = form.clone();
    if revert {
        state.asset.form = None;
    }
    if apply {
        match editor.apply_model_settings(path, &settings) {
            Ok(reimported) => {
                state.notify(match reimported {
                    true => "Saved the settings and reimported the model",
                    false => "Saved the model settings",
                });
                state.asset.form = None;
                if let Some(preview) = &mut state.asset.preview {
                    preview.reload();
                }
            }
            Err(error) => state.asset.message = Some(error),
        }
    }
}

/// The colliders a placed model gets and the sockets it names, which its import wrote.
///
/// Sockets are listed and no more: a scene's socket component rides on a joint of the parent's
/// skeleton, or a socket its character names, and a static model has neither, so there is
/// nothing yet to attach one of these to. Gameplay can read them from the settings file.
fn brought_with_it(ui: &mut egui::Ui, settings: &ModelSettings) {
    if settings.colliders.is_empty() && settings.sockets.is_empty() {
        return;
    }
    ui.add_space(4.0);
    if !settings.colliders.is_empty() {
        ui.label(
            RichText::new(format!(
                "Placed with {} collider{}, as child entities",
                settings.colliders.len(),
                if settings.colliders.len() == 1 {
                    ""
                } else {
                    "s"
                }
            ))
            .size(11.5)
            .color(theme::TEXT_SECONDARY),
        );
        for collider in &settings.colliders {
            let shape = match &collider.shape {
                ShapeDesc::ConvexHull { mesh } => format!("convex hull of {mesh}"),
                ShapeDesc::TriMesh { mesh } => format!("triangles of {mesh}"),
                ShapeDesc::Cuboid {
                    half_extents: [x, y, z],
                } => {
                    format!("box {:.2} x {:.2} x {:.2}", x * 2.0, y * 2.0, z * 2.0)
                }
                ShapeDesc::Ball { radius } => format!("sphere of radius {radius:.2}"),
                other => format!("{other:?}"),
            };
            let [x, y, z] = collider.translation;
            ui.label(
                RichText::new(format!("  {shape} at ({x:.2}, {y:.2}, {z:.2})"))
                    .monospace()
                    .size(10.5)
                    .color(theme::TEXT_TERTIARY),
            );
        }
    }
    if !settings.sockets.is_empty() {
        ui.label(
            RichText::new(format!("Sockets ({})", settings.sockets.len()))
                .size(11.5)
                .color(theme::TEXT_SECONDARY),
        )
        .on_hover_text(
            "Named by SOCKET_ nodes in the source. A static model has no skeleton for a \
             scene's socket component to ride on, so they are listed for gameplay to read",
        );
        for socket in &settings.sockets {
            let [x, y, z] = socket.translation;
            ui.label(
                RichText::new(format!("  {} at ({x:.2}, {y:.2}, {z:.2})", socket.name))
                    .monospace()
                    .size(10.5)
                    .color(theme::TEXT_TERTIARY),
            );
        }
    }
}

/// Triangles and vertices per level, the cooked size, and texture memory per tier.
fn cost_card(ui: &mut egui::Ui, asset: &ModelAsset) {
    let [full, downlevel] = asset.texture_bytes();
    widgets::card(
        ui,
        "asset_model_cost",
        Icon::Chart,
        theme::BLUE,
        "Cost",
        None,
        |_| {},
        |ui| {
            egui::Grid::new("asset_lods")
                .num_columns(4)
                .striped(true)
                .spacing([14.0, 4.0])
                .show(ui, |ui| {
                    for heading in ["Level", "Triangles", "Vertices", "From"] {
                        ui.label(
                            RichText::new(heading)
                                .size(11.0)
                                .color(theme::TEXT_TERTIARY),
                        );
                    }
                    ui.end_row();
                    for lod in &asset.lods {
                        ui.label(format!("LOD {}", lod.level));
                        match &lod.error {
                            Some(error) => {
                                ui.label(RichText::new("unreadable").color(theme::ERROR))
                                    .on_hover_text(error);
                                ui.label("");
                            }
                            None => {
                                ui.label(RichText::new(lod.triangles.to_string()).monospace());
                                ui.label(RichText::new(lod.vertices.to_string()).monospace());
                            }
                        }
                        ui.label(format!("{:.0}%", lod.screen_size * 100.0));
                        ui.end_row();
                    }
                });
            ui.add_space(4.0);
            ui.label(format!("Cooked: {}", human_bytes(asset.cooked_bytes)));
            if asset.textures.is_empty() {
                ui.label(RichText::new("No textures of its own").color(theme::TEXT_TERTIARY));
                return;
            }
            ui.label(format!(
                "{} texture{}: {} on Full, {} on Downlevel",
                asset.textures.len(),
                if asset.textures.len() == 1 { "" } else { "s" },
                human_bytes(full),
                human_bytes(downlevel)
            ));
            for texture in &asset.textures {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} ({} x {})",
                            texture.label, texture.width, texture.height
                        ))
                        .size(11.5),
                    );
                    tier(ui, &texture.tiers[0]);
                    tier(ui, &texture.tiers[1]);
                });
            }
        },
    );
}

fn tier(ui: &mut egui::Ui, cost: &TierCost) {
    ui.label(
        RichText::new(format!(
            "{} {} {}",
            cost.tier,
            encoding_label(cost.encoding),
            human_bytes(cost.bytes)
        ))
        .monospace()
        .size(10.5)
        .color(theme::TEXT_SECONDARY),
    )
    .on_hover_text(format!("drawn at {} x {}", cost.width, cost.height));
}

/// The import report, as the Model section of an entity's inspector shows it.
fn report_card(ui: &mut egui::Ui, asset: &ModelAsset) {
    let report = &asset.report;
    widgets::card(
        ui,
        "asset_model_report",
        Icon::Info,
        theme::INFO,
        "Import Report",
        (!report.warnings.is_empty())
            .then(|| (format!("{}", report.warnings.len()), theme::WARNING))
            .as_ref()
            .map(|(text, color)| (text.as_str(), *color)),
        |_| {},
        |ui| {
            ui.label(
                RichText::new(format!(
                    "{} joints, {} primitives, {} materials, {} clips",
                    report.joints,
                    report.primitives.len(),
                    report.materials.len(),
                    report.animations.len()
                ))
                .color(theme::TEXT_SECONDARY),
            );
            let licence = match (&report.licence.licence_file, report.licence.credited) {
                (Some(file), true) => format!("Credited in {file}"),
                (Some(file), false) => format!("Not named in {file}"),
                (None, _) => "No LICENSES.md above it".to_owned(),
            };
            ui.label(
                RichText::new(licence)
                    .size(11.5)
                    .color(theme::TEXT_TERTIARY),
            );
            for warning in &report.warnings {
                ui.horizontal_wrapped(|ui| {
                    widgets::icon(ui, Icon::Warning, theme::WARNING);
                    ui.label(RichText::new(warning).size(11.5).color(theme::WARNING));
                });
            }
        },
    );
}

fn texture(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, path: &Path) {
    actions(ui, editor, state, path, None);
    let info = state.asset.texture(path).clone();
    let info = match info {
        Ok(info) => info,
        Err(error) => {
            ui.label(RichText::new(error).color(theme::ERROR));
            return;
        }
    };
    widgets::card(
        ui,
        "asset_texture",
        Icon::Image,
        crate::content::look(AssetKind::Texture).1,
        "Texture",
        Some((&info.format, theme::TEXT_TERTIARY)),
        |_| {},
        |ui| {
            let used = if info.usage.normal {
                "a normal map"
            } else if info.usage.data {
                "a data map (roughness or metalness)"
            } else if info.usage.mask {
                "a one-channel map (occlusion or height)"
            } else {
                "a colour map"
            };
            ui.label(format!(
                "{} x {} pixels, {} on disk",
                info.width,
                info.height,
                human_bytes(info.file_bytes)
            ));
            ui.label(
                RichText::new(format!("Taken for {used} by its name"))
                    .size(11.5)
                    .color(theme::TEXT_TERTIARY),
            );
            ui.add_space(4.0);
            egui::Grid::new("asset_texture_tiers")
                .num_columns(4)
                .striped(true)
                .spacing([14.0, 4.0])
                .show(ui, |ui| {
                    for heading in ["Tier", "Format", "Size", "Memory"] {
                        ui.label(
                            RichText::new(heading)
                                .size(11.0)
                                .color(theme::TEXT_TERTIARY),
                        );
                    }
                    ui.end_row();
                    for cost in &info.tiers {
                        ui.label(cost.tier);
                        ui.label(RichText::new(encoding_label(cost.encoding)).monospace());
                        ui.label(format!("{} x {}", cost.width, cost.height));
                        ui.label(RichText::new(human_bytes(cost.bytes)).monospace());
                        ui.end_row();
                    }
                });
            for warning in &info.warnings {
                ui.horizontal_wrapped(|ui| {
                    widgets::icon(ui, Icon::Warning, theme::WARNING);
                    ui.label(RichText::new(warning).size(11.5).color(theme::WARNING));
                });
            }
        },
    );
    texture_settings_card(ui, editor, state, path, &info);
}

/// The largest sizes the form offers for a tier.
const SIZE_LIMITS: [u32; 7] = [256, 512, 1024, 2048, 4096, 8192, 16384];

fn size_limit(ui: &mut egui::Ui, id: &str, value: &mut Option<u32>) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(value.map_or_else(|| "No limit".to_owned(), |v| v.to_string()))
        .show_ui(ui, |ui| {
            ui.selectable_value(value, None, "No limit");
            for size in SIZE_LIMITS {
                ui.selectable_value(value, Some(size), size.to_string());
            }
        });
}

fn channel_label(channel: SourceChannel) -> &'static str {
    match channel {
        SourceChannel::Red => "Red",
        SourceChannel::Green => "Green",
        SourceChannel::Blue => "Blue",
        SourceChannel::Alpha => "Alpha",
        SourceChannel::InvertedRed => "1 - Red",
        SourceChannel::InvertedGreen => "1 - Green",
        SourceChannel::InvertedBlue => "1 - Blue",
        SourceChannel::InvertedAlpha => "1 - Alpha",
        SourceChannel::Zero => "0",
        SourceChannel::One => "1",
    }
}

const SOURCE_CHANNELS: [SourceChannel; 10] = [
    SourceChannel::Red,
    SourceChannel::Green,
    SourceChannel::Blue,
    SourceChannel::Alpha,
    SourceChannel::InvertedRed,
    SourceChannel::InvertedGreen,
    SourceChannel::InvertedBlue,
    SourceChannel::InvertedAlpha,
    SourceChannel::Zero,
    SourceChannel::One,
];

/// A combo box over a small enum, by its labels.
fn choice<T: PartialEq + Copy>(ui: &mut egui::Ui, id: &str, value: &mut T, options: &[(T, &str)]) {
    let shown = options
        .iter()
        .find(|(option, _)| option == value)
        .map_or("", |(_, label)| label);
    egui::ComboBox::from_id_salt(id)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            for (option, label) in options {
                ui.selectable_value(value, *option, *label);
            }
        });
}

/// The texture's `<texture>.texture.ron` as a form: Apply saves it (one undo step), Revert goes
/// back to the file, Remove deletes it; **Create Settings** makes one where there is none.
fn texture_settings_card(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    path: &Path,
    info: &TextureInfo,
) {
    let sidecar = TextureSettings::path_for(path);
    let sidecar_name = sidecar
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let editing = editor.is_editing();
    let saved = match &info.settings {
        Some(Ok(saved)) => saved.clone(),
        None => {
            let mut create = false;
            widgets::card(
                ui,
                "asset_texture_settings",
                Icon::Wrench,
                theme::ACCENT,
                "Texture Settings",
                None,
                |_| {},
                |ui| {
                    ui.label(
                        RichText::new(
                            "No settings file: it cooks as the material slots using it say, at \
                             its own size",
                        )
                        .size(11.5)
                        .color(theme::TEXT_TERTIARY),
                    );
                    ui.add_space(2.0);
                    if ui
                        .add_enabled_ui(editing, |ui| {
                            widgets::button(
                                ui,
                                Some(Icon::Plus),
                                "Create Settings",
                                ButtonKind::Accent,
                            )
                        })
                        .inner
                        .on_hover_text(format!(
                            "Write an empty {sidecar_name} beside it to fill in (an undo step)"
                        ))
                        .clicked()
                    {
                        create = true;
                    }
                },
            );
            if create {
                let result = editor.save_texture_settings(path, Some(&TextureSettings::default()));
                if let Err(error) = result {
                    state.asset.message = Some(error);
                }
                state.asset.texture_form = None;
            }
            return;
        }
        Some(Err(error)) => {
            let error = error.clone();
            let mut remove = false;
            widgets::card(
                ui,
                "asset_texture_settings",
                Icon::Wrench,
                theme::ERROR,
                "Texture Settings",
                Some(("unreadable", theme::ERROR)),
                |_| {},
                |ui| {
                    ui.label(RichText::new(&error).size(11.5).color(theme::ERROR));
                    ui.label(
                        RichText::new("The cook refuses it, and a loose run ignores it")
                            .size(11.5)
                            .color(theme::TEXT_TERTIARY),
                    );
                    ui.horizontal(|ui| {
                        if widgets::button(ui, Some(Icon::File), "Open", ButtonKind::Normal)
                            .clicked()
                            && let Err(error) =
                                ackee_editor_core::asset_inspector::open_in_default_app(&sidecar)
                        {
                            state.asset.message = Some(error);
                        }
                        if ui
                            .add_enabled_ui(editing, |ui| {
                                widgets::button(ui, Some(Icon::Trash), "Remove", ButtonKind::Normal)
                            })
                            .inner
                            .clicked()
                        {
                            remove = true;
                        }
                    });
                },
            );
            if remove && let Err(error) = editor.save_texture_settings(path, None) {
                state.asset.message = Some(error);
            }
            return;
        }
    };

    if state
        .asset
        .texture_form
        .as_ref()
        .is_none_or(|(seen, _)| seen != path)
    {
        state.asset.texture_form = Some((path.to_path_buf(), saved.clone()));
    }
    let form = &mut state.asset.texture_form.as_mut().expect("set above").1;
    let dirty = *form != saved;
    let (mut apply, mut revert, mut remove) = (false, false, false);
    widgets::card(
        ui,
        "asset_texture_settings",
        Icon::Wrench,
        theme::ACCENT,
        "Texture Settings",
        dirty.then_some(("unsaved", theme::ACCENT)),
        |_| {},
        |ui| {
            ui.label(
                RichText::new(&sidecar_name)
                    .monospace()
                    .size(10.5)
                    .color(theme::TEXT_TERTIARY),
            );
            egui::Grid::new("asset_texture_settings_grid")
                .num_columns(2)
                .spacing([14.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Largest on Full");
                    size_limit(ui, "texture_limit_full", &mut form.max_size.full);
                    ui.end_row();
                    ui.label("Largest on Downlevel");
                    size_limit(ui, "texture_limit_downlevel", &mut form.max_size.downlevel);
                    ui.end_row();
                    ui.label("Colour space");
                    choice(
                        ui,
                        "texture_color_space",
                        &mut form.color_space,
                        &[
                            (TextureColorSpace::Auto, "As its slot says"),
                            (TextureColorSpace::Srgb, "sRGB"),
                            (TextureColorSpace::Linear, "Linear"),
                        ],
                    );
                    ui.end_row();
                    ui.label("Compression");
                    choice(
                        ui,
                        "texture_compression",
                        &mut form.compression,
                        &[
                            (TextureCompression::Auto, "Auto"),
                            (TextureCompression::Bc7, "BC7"),
                            (TextureCompression::Bc5, "BC5 (normal maps)"),
                            (TextureCompression::Bc6h, "BC6H (HDR)"),
                            (TextureCompression::Small, "Smallest that holds it"),
                            (TextureCompression::Bc1, "BC1 (opaque colour)"),
                            (TextureCompression::Bc4, "BC4 (one channel)"),
                            (TextureCompression::None, "None"),
                        ],
                    );
                    ui.end_row();
                    ui.label("Mip filter");
                    choice(
                        ui,
                        "texture_mip_filter",
                        &mut form.mip_filter,
                        &[
                            (MipFilter::Box, "Box (average)"),
                            (MipFilter::Kaiser, "Kaiser (sharper; normals renormalised)"),
                            (MipFilter::Nearest, "Nearest (masks, pixel art)"),
                        ],
                    );
                    ui.end_row();
                    ui.label("Keep alpha coverage");
                    let mut keep = form.alpha_coverage.is_some();
                    ui.horizontal(|ui| {
                        if ui
                            .checkbox(&mut keep, "")
                            .on_hover_text(
                                "For masked foliage and fences: every mip level keeps as many \
                                 texels over the cutoff as the full size has, so it does not \
                                 thin out at distance",
                            )
                            .changed()
                        {
                            form.alpha_coverage = keep.then_some(0.5);
                        }
                        if let Some(cutoff) = &mut form.alpha_coverage {
                            ui.add(
                                egui::DragValue::new(cutoff)
                                    .range(0.01..=1.0)
                                    .speed(0.01)
                                    .prefix("cutoff "),
                            );
                        }
                    });
                    ui.end_row();
                    ui.label("Texture group");
                    let mut group = form.group.clone().unwrap_or_default();
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut group)
                                .hint_text("by its folder")
                                .desired_width(140.0),
                        )
                        .on_hover_text(
                            "A group of [texture_groups] in ackee.toml, over the one its \
                             folder puts it in",
                        )
                        .changed()
                    {
                        form.group = (!group.trim().is_empty()).then(|| group.trim().to_owned());
                    }
                    ui.end_row();
                    ui.label("DirectX normal map");
                    ui.checkbox(&mut form.flip_green, "Turn green over")
                        .on_hover_text(
                            "Unreal and Substance's DirectX presets write green pointing down; \
                             the engine reads OpenGL's, as glTF does",
                        );
                    ui.end_row();
                    ui.label("Channels");
                    let mut remap = form.channels.is_some();
                    if ui
                        .checkbox(&mut remap, "Take them from elsewhere")
                        .on_hover_text(
                            "For a map packed in another order than glTF's occlusion, \
                             roughness, metallic: a Unity mask map, say",
                        )
                        .changed()
                    {
                        form.channels = remap.then(ChannelMap::default);
                    }
                    ui.end_row();
                    if let Some(channels) = &mut form.channels {
                        let options = SOURCE_CHANNELS.map(|c| (c, channel_label(c)));
                        for (label, id, slot) in [
                            ("  Red from", "texture_channel_r", &mut channels.r),
                            ("  Green from", "texture_channel_g", &mut channels.g),
                            ("  Blue from", "texture_channel_b", &mut channels.b),
                            ("  Alpha from", "texture_channel_a", &mut channels.a),
                        ] {
                            ui.label(label);
                            choice(ui, id, slot, &options);
                            ui.end_row();
                        }
                    }
                });
            let valid = form.validate();
            if let Err(error) = &valid {
                ui.label(RichText::new(error).size(11.5).color(theme::ERROR));
            } else if dirty {
                // What Apply would make of it, before it is saved.
                let [full, downlevel] = info.cost_with(form);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("With these settings:")
                            .size(11.5)
                            .color(theme::TEXT_TERTIARY),
                    );
                    tier(ui, &full);
                    tier(ui, &downlevel);
                });
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled_ui(dirty && editing && valid.is_ok(), |ui| {
                        widgets::button(ui, Some(Icon::Check), "Apply", ButtonKind::Accent)
                    })
                    .inner
                    .on_hover_text(format!("Save {sidecar_name} (an undo step)"))
                    .clicked()
                {
                    apply = true;
                }
                if ui
                    .add_enabled_ui(dirty, |ui| {
                        widgets::button(ui, Some(Icon::Undo), "Revert", ButtonKind::Normal)
                    })
                    .inner
                    .clicked()
                {
                    revert = true;
                }
                if ui
                    .add_enabled_ui(editing, |ui| {
                        widgets::button(ui, Some(Icon::Trash), "Remove", ButtonKind::Quiet)
                    })
                    .inner
                    .on_hover_text("Delete the settings file, so it cooks as its use says")
                    .clicked()
                {
                    remove = true;
                }
            });
        },
    );
    let settings = form.clone();
    if revert {
        state.asset.texture_form = None;
    }
    if apply {
        match editor.save_texture_settings(path, Some(&settings)) {
            Ok(()) => {
                state.notify(format!("Saved {sidecar_name}"));
                state.asset.texture_form = None;
            }
            Err(error) => state.asset.message = Some(error),
        }
    }
    if remove {
        match editor.save_texture_settings(path, None) {
            Ok(()) => {
                state.notify(format!("Removed {sidecar_name}"));
                state.asset.texture_form = None;
            }
            Err(error) => state.asset.message = Some(error),
        }
    }
}

/// The Preview tab.
pub fn preview_tab(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let Some(path) = state.asset.shown.clone().filter(|p| p.exists()) else {
        widgets::empty_state(
            ui,
            Icon::Eye,
            "Nothing to preview",
            "Click a model, a texture or a material in the Content panel.",
        );
        return;
    };
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(relative(editor, &path))
                .monospace()
                .color(theme::TEXT),
        );
    });
    ui.add_space(2.0);
    match classify(&path) {
        AssetKind::Texture => texture_preview(ui, state, &path),
        AssetKind::Model | AssetKind::VirtualMesh | AssetKind::Material => {
            model_preview(ui, editor, state, &path)
        }
        kind => {
            widgets::empty_state(
                ui,
                Icon::Eye,
                "No preview for this kind",
                &format!("A {} has nothing to draw.", kind.label().to_lowercase()),
            );
        }
    }
}

fn model_preview(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, path: &Path) {
    // Measured before the rows of controls, which may be wider than the tab.
    let width = ui.available_width();
    let material = classify(path) == AssetKind::Material;
    let root = editor.asset_root().to_path_buf();
    // The levels and their counts come from the inspection.
    let lods = match (material, state.asset.model(&ui.ctx().clone(), &root, path)) {
        (false, Some(Ok(asset))) => asset.lods.clone(),
        _ => Vec::new(),
    };
    let preview = state
        .asset
        .preview
        .get_or_insert_with(|| editor.material_preview());

    ui.horizontal_wrapped(|ui| {
        if !material {
            widgets::segmented(
                ui,
                &mut preview.view,
                &PreviewView::ALL.map(|view| (view, view.label())),
            );
        }
        ui.add_space(6.0);
        let hdris: Vec<String> = ackee_editor_core::asset_ops::search(&root, ".hdr", 40)
            .into_iter()
            .filter_map(|entry| ackee_project::relative_to(&entry.path, &root))
            .filter(|p| p.to_lowercase().ends_with(".hdr"))
            .collect();
        let mut hdri = state.asset.hdri.clone();
        egui::ComboBox::from_id_salt("preview_hdri")
            .selected_text(hdri.clone().unwrap_or_else(|| "Scene sky".into()))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut hdri, None, "Scene sky");
                for file in hdris {
                    ui.selectable_value(&mut hdri, Some(file.clone()), file);
                }
            })
            .response
            .on_hover_text("What lights the preview: the scene's sky, or an HDRI of the project's");
        state.asset.hdri = hdri;
    });
    preview.set_hdri(state.asset.hdri.clone(), &editor.environment());

    // What the preview holds: the selected level of the model, or the material on a sphere.
    let shown = match material {
        true => editor
            .load_material_file(path)
            .map(|desc| preview.show(&desc, PreviewShape::Sphere)),
        false => {
            let level = state.asset.lod.min(lods.len().saturating_sub(1));
            let file = lods
                .get(level)
                .map(|lod| lod.model.clone())
                .unwrap_or_else(|| relative(editor, path));
            preview.show_model(&file)
        }
    };
    if let Err(error) = shown {
        ui.label(RichText::new(error).color(theme::ERROR));
        return;
    }

    let side = width.min(ui.available_height() - 40.0).clamp(160.0, 720.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(side, side), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, theme::INSET);
    let unit = |p: [f32; 2]| {
        egui::pos2(
            rect.left() + p[0] * rect.width(),
            rect.top() + p[1] * rect.height(),
        )
    };
    match preview.view {
        PreviewView::Uv if !material => {
            // A grid of the unit square under the layout.
            for step in 0..=4 {
                let t = step as f32 / 4.0;
                let stroke = egui::Stroke::new(1.0, theme::LINE);
                painter.line_segment([unit([t, 0.0]), unit([t, 1.0])], stroke);
                painter.line_segment([unit([0.0, t]), unit([1.0, t])], stroke);
            }
            let stroke = egui::Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.8));
            for [a, b] in preview.uv_layout() {
                painter.line_segment([unit(a), unit(b)], stroke);
            }
        }
        _ => {
            match state.asset.preview_texture {
                Some(texture) => {
                    painter.image(
                        texture,
                        rect,
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                }
                None => {
                    painter.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "No preview without a GPU",
                        egui::FontId::proportional(11.5),
                        theme::TEXT_TERTIARY,
                    );
                }
            }
            if preview.view == PreviewView::Wireframe {
                let stroke = egui::Stroke::new(1.0, theme::WIREFRAME);
                for [a, b] in preview.wireframe() {
                    painter.line_segment([unit(a), unit(b)], stroke);
                }
            }
        }
    }
    if response.dragged() {
        let delta = response.drag_delta();
        preview.yaw -= delta.x * 0.01;
        preview.pitch = (preview.pitch + delta.y * 0.01).clamp(-1.4, 1.4);
    }
    if response.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            preview.zoom = (preview.zoom * (1.0 - scroll * 0.002)).clamp(0.2, 5.0);
        }
    }
    let _ = response.on_hover_text("Drag to orbit, scroll to zoom");

    if lods.len() > 1 {
        let mut level = state.asset.lod.min(lods.len() - 1);
        ui.add(
            egui::Slider::new(&mut level, 0..=lods.len() - 1)
                .text("LOD")
                .integer(),
        );
        state.asset.lod = level;
    }
    if let Some(lod) = lods.get(state.asset.lod.min(lods.len().saturating_sub(1))) {
        ui.label(
            RichText::new(format!(
                "LOD {}: {} triangles, {} vertices, from {:.0}% of the screen",
                lod.level,
                lod.triangles,
                lod.vertices,
                lod.screen_size * 100.0
            ))
            .size(11.5)
            .color(theme::TEXT_SECONDARY),
        );
    }
}

/// A texture a channel at a time, decoded (and scaled to fit the viewer) on a worker; or, as
/// cooked (Phase 75f), one mip level at a time in the block format the cook gives it.
fn texture_preview(ui: &mut egui::Ui, state: &mut UiState, path: &Path) {
    let width = ui.available_width();
    if let Some((seen, at, receiver)) = &state.asset.pending_levels
        && let Ok(cooked) = receiver.try_recv()
    {
        state.asset.levels = Some((seen.clone(), *at, cooked));
        state.asset.pending_levels = None;
    }
    let levels = state
        .asset
        .levels
        .as_ref()
        .filter(|(seen, at, _)| seen == path && *at == texture_stamp(path))
        .map(|(_, _, (encoding, levels))| (*encoding, levels.clone()));
    ui.horizontal_wrapped(|ui| {
        widgets::segmented(
            ui,
            &mut state.asset.channel,
            &Channel::ALL.map(|c| (c, c.label())),
        );
        ui.add_space(6.0);
        ui.checkbox(&mut state.asset.cooked, "As cooked")
            .on_hover_text(
                "The texture as the cook stores it: its block format decoded as the GPU \
                 samples it, a mip level at a time",
            );
        if state.asset.cooked {
            let count = levels.as_ref().map_or(1, |(_, levels)| levels.len().max(1));
            state.asset.mip = state.asset.mip.min(count - 1);
            ui.add(egui::Slider::new(&mut state.asset.mip, 0..=count - 1).text("level"));
            if let Some((encoding, levels)) = &levels
                && let Some(level) = levels.get(state.asset.mip)
            {
                ui.label(
                    RichText::new(format!(
                        "{} · {} x {} · {}",
                        encoding.label(),
                        level.width,
                        level.height,
                        human_bytes(level.bytes as u64)
                    ))
                    .size(11.5)
                    .color(theme::TEXT_TERTIARY),
                );
            }
        }
    });
    let wanted = (state.asset.channel, state.asset.mip, state.asset.cooked);
    // The picture is the texture as its settings make it, so it is drawn again when they
    // change: a flipped green or moved channels show here before anything is cooked.
    let stamp = texture_stamp(path);
    let stale = state
        .asset
        .image
        .as_ref()
        .is_none_or(|(seen, shown, at, _)| seen != path || *shown != wanted || *at != stamp);
    if stale {
        let (sender, receiver) = channel();
        let (file, ctx) = (path.to_path_buf(), ui.ctx().clone());
        let (levels_sender, levels_receiver) = channel();
        let cooked_wanted = wanted.2;
        std::thread::spawn(move || {
            use ackee_editor_core::asset_inspector as inspector;
            let settings = match inspector::read_texture_settings(&file) {
                Some(Ok(settings)) => settings,
                _ => TextureSettings::default(),
            };
            let (channel_shown, mip, cooked) = wanted;
            let shown = match cooked {
                false => inspector::processed_texture(&file, &settings, CHANNEL_VIEW).ok(),
                true => inspector::cooked_levels(
                    &file,
                    &settings,
                    inspector::usage_by_name(&file),
                    CHANNEL_VIEW,
                )
                .ok()
                .map(|texture| {
                    let _ =
                        levels_sender.send((texture.encoding, inspector::level_infos(&texture)));
                    inspector::level_view(&texture, mip, Channel::Rgba)
                }),
            };
            let image = shown.map(|data| {
                let isolated = inspector::isolate_channel(&data, channel_shown);
                egui::ColorImage::from_rgba_unmultiplied(
                    [isolated.width as usize, isolated.height as usize],
                    &isolated.rgba8,
                )
            });
            let _ = sender.send(image);
            ctx.request_repaint();
        });
        if cooked_wanted {
            state.asset.pending_levels = Some((path.to_path_buf(), stamp, levels_receiver));
        }
        state.asset.image = Some((
            path.to_path_buf(),
            wanted,
            stamp,
            ImageState::Decoding(receiver),
        ));
    }
    let (_, _, _, image) = state.asset.image.as_mut().expect("made above");
    if let ImageState::Decoding(receiver) = image
        && let Ok(decoded) = receiver.try_recv()
    {
        *image = ImageState::Ready(decoded.map(|decoded| {
            ui.ctx().load_texture(
                format!("channel view {}", path.display()),
                decoded,
                egui::TextureOptions::NEAREST,
            )
        }));
    }
    let side = width.min(ui.available_height() - 20.0).clamp(160.0, 720.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), Sense::hover());
    ui.painter().rect_filled(rect, 6.0, theme::INSET);
    match image {
        ImageState::Ready(Some(texture)) => {
            let size = texture.size_vec2();
            let scale = (rect.width() / size.x).min(rect.height() / size.y);
            egui::Image::new(&*texture).paint_at(
                ui,
                egui::Rect::from_center_size(rect.center(), size * scale),
            );
        }
        ImageState::Ready(None) => {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "This build cannot decode the image",
                egui::FontId::proportional(11.5),
                theme::TEXT_TERTIARY,
            );
        }
        ImageState::Decoding(_) => {
            ui.put(
                egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(20.0)),
                egui::Spinner::new(),
            );
        }
    }
}

/// The Problems panel's asset rows: changed sources to reimport, the warnings of the last
/// imports, and what the last walk of the asset directory found. Returns whether it drew any.
pub fn problems(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) -> bool {
    let root = editor.asset_root().to_path_buf();
    state.asset.scan_problems(ui.ctx(), &root);
    let changes = editor.pending_source_changes();
    let warnings = state.import_warnings.clone();
    let found = state.asset.problems.clone();
    if changes.is_empty() && warnings.is_empty() && found.is_empty() {
        return false;
    }
    let mut jump = None;
    if !changes.is_empty() {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("SOURCES CHANGED")
                    .monospace()
                    .size(9.5)
                    .color(theme::TEXT_TERTIARY),
            );
            if changes.len() > 1
                && ui
                    .add_enabled(
                        editor.is_editing(),
                        egui::Button::new("Reimport All").small(),
                    )
                    .clicked()
            {
                reimport_all(editor, state);
            }
        });
        for change in &changes {
            ui.horizontal(|ui| {
                widgets::dot(ui, theme::WARNING);
                let name = change
                    .model
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if ui
                    .add(
                        egui::Label::new(
                            RichText::new(format!("{name}: its source changed"))
                                .color(theme::TEXT_SECONDARY),
                        )
                        .sense(Sense::click()),
                    )
                    .on_hover_text(change.source.display().to_string())
                    .clicked()
                {
                    jump = Some(change.model.clone());
                }
                if ui
                    .add_enabled(editor.is_editing(), egui::Button::new("Reimport").small())
                    .clicked()
                {
                    let result = editor.reimport_model(&change.model);
                    if let Some(file) = state.report(result) {
                        state.notify(format!(
                            "Reimported {}",
                            file.asset.file_name().unwrap_or_default().to_string_lossy()
                        ));
                    }
                }
                if ui.small_button("Dismiss").clicked() {
                    editor.dismiss_source_change(&change.model);
                }
            });
        }
        ui.add_space(6.0);
    }
    if !warnings.is_empty() || !found.is_empty() {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("ASSETS")
                    .monospace()
                    .size(9.5)
                    .color(theme::TEXT_TERTIARY),
            );
            if !warnings.is_empty() && ui.small_button("Clear import warnings").clicked() {
                state.import_warnings.clear();
            }
        });
        for (asset, warning) in &warnings {
            if crate::problems::row(ui, theme::WARNING, warning, &relative(editor, asset)).clicked()
            {
                jump = Some(asset.clone());
            }
        }
        for problem in &found {
            let color = match problem.kind.is_error() {
                true => theme::ERROR,
                false => theme::WARNING,
            };
            let place = format!(
                "{} · {}",
                relative(editor, &problem.path),
                problem.kind.label()
            );
            if crate::problems::row(ui, color, &problem.message, &place).clicked() {
                jump = Some(problem.path.clone());
            }
        }
    }
    if let Some(path) = jump {
        state.pending = Some(PendingAction::ShowAsset(path));
    }
    true
}

/// Reimports every model whose source changed.
pub fn reimport_all(editor: &mut Editor, state: &mut UiState) {
    let changes = editor.pending_source_changes();
    let mut done = 0;
    for change in changes {
        match editor.reimport_model(&change.model) {
            Ok(_) => done += 1,
            Err(error) => state.error(error),
        }
    }
    if done > 0 {
        state.notify(format!(
            "Reimported {done} model{}",
            if done == 1 { "" } else { "s" }
        ));
        if let Some(preview) = &mut state.asset.preview {
            preview.reload();
        }
    }
}

/// What the editor does with the sources it saw change this frame: reimports them at once with
/// Auto reimport on, and otherwise asks, through the bell and the Problems panel.
pub fn sources_changed(
    editor: &mut Editor,
    state: &mut UiState,
    changes: Vec<ackee_editor_core::import::SourceChange>,
) {
    if changes.is_empty() {
        return;
    }
    if state.prefs.auto_reimport && editor.is_editing() {
        for change in &changes {
            match editor.reimport_model(&change.model) {
                Ok(file) => state.notify(format!(
                    "{} changed; reimported {}",
                    change
                        .source
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy(),
                    file.asset.file_name().unwrap_or_default().to_string_lossy()
                )),
                Err(error) => state.error(error),
            }
        }
        if let Some(preview) = &mut state.asset.preview {
            preview.reload();
        }
        return;
    }
    let names: Vec<String> = changes
        .iter()
        .map(|c| {
            c.model
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .collect();
    state.notify(format!(
        "The source of {} changed: reimport from the Problems panel",
        names.join(", ")
    ));
}
