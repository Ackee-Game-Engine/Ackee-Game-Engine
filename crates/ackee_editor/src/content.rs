//! The content browser: the asset directory's folders, scenes, prefabs, models, textures
//! and sounds. Drag prefabs and models into the viewport, textures onto materials. Search
//! the whole directory; right-click to rename (references follow), duplicate, delete (into
//! the trash), find what refers to an asset, show it in the file manager or copy its path.
//! Click an asset to see it in the inspector; drop files from Explorer on the panel to import
//! them into the folder it shows.
//!
//! The asset database (Phase 73c) adds filters by tag and licence, collections (fixed lists,
//! or saved searches) shown in place of a folder, ctrl-click to select many and edit one
//! property across them, the reference viewer, the size map and "Find Unused".

use ackee_editor_core::asset_ops;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ackee_editor_core::Editor;
use ackee_editor_core::assets::{AssetEntry, AssetKind, list_directory};
use egui::{Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Vec2};

use crate::app::{Dialog, PendingAction, UiState};
use crate::icons::{self, Icon};
use crate::theme;
use crate::viewport::AssetPayload;
use crate::widgets;

/// A folder in the tree: how deep it is, where it is, and its name.
pub type Folder = (usize, PathBuf, String);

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
    let panel = ui.max_rect();
    state.content_rect = Some(panel);
    if crate::import::files_hovering(ui.ctx()) {
        let folder = asset_ops::asset_reference(&root, &dir).unwrap_or_default();
        let folder = match folder.is_empty() {
            true => "the asset directory".to_owned(),
            false => folder,
        };
        crate::import::drop_highlight(ui, panel, &format!("Drop to import into {folder}"));
    }
    let selected_asset = state.asset_selection.as_ref().map(|(path, _)| path.clone());

    folder_tree(ui, state, &root, &dir);

    // Wrapped, so a narrow dock gets a second row of chips rather than half a chip.
    ui.horizontal_wrapped(|ui| {
        breadcrumbs(ui, state, &root, &dir);
        if widgets::icon_button(ui, Icon::Refresh, "List the folder again").clicked() {
            refresh(state);
        }
        ui.add_space(4.0);
        if widgets::chip(ui, state.content_kind.is_none(), "All").clicked() {
            state.content_kind = None;
        }
        for (label, kinds) in FILTERS {
            let selected = state.content_kind.is_some_and(|kind| kinds.contains(&kind));
            if widgets::chip(ui, selected, label).clicked() {
                state.content_kind = (!selected).then_some(kinds[0]);
            }
        }
        ui.add_space(4.0);
        widgets::filter_field(ui, &mut state.content_search, "Search assets", 170.0)
            .on_hover_text("Every folder under this one, by name");
        database_filters(ui, editor, state);
    });
    ui.add_space(2.0);

    let query = state.content_search.trim().to_owned();
    let filtered = state.content_tag.is_some()
        || state.content_licence.is_some()
        || state.content_collection.is_some();
    let entries = if filtered {
        database_entries(editor, state, &root, &dir, &query)
    } else if query.is_empty() {
        let stale = match &state.content_listing {
            Some((listed, at, _)) => *listed != dir || at.elapsed() > Duration::from_secs(2),
            None => true,
        };
        if stale {
            let entries = list_directory(&dir).unwrap_or_default();
            state.content_listing = Some((dir.clone(), Instant::now(), entries));
        }
        state
            .content_listing
            .as_ref()
            .map(|(_, _, e)| e.clone())
            .unwrap_or_default()
    } else {
        let stale = match &state.content_results {
            Some((searched, folder, at, _)) => {
                *searched != query || *folder != dir || at.elapsed() > Duration::from_secs(2)
            }
            None => true,
        };
        if stale {
            let found = asset_ops::search(&dir, &query, 500);
            state.content_results = Some((query.clone(), dir.clone(), Instant::now(), found));
        }
        state
            .content_results
            .as_ref()
            .map(|(_, _, _, e)| e.clone())
            .unwrap_or_default()
    };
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
    let mut command = None;
    // Source control (Phase 84b): each tile's badge, from status read on a worker thread.
    let badges = crate::pipeline::badges(editor, &dir, &visible);
    let vcs = editor.source_control().is_some();
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            if visible.is_empty() {
                if !query.is_empty() {
                    widgets::empty_state(
                        ui,
                        Icon::Search,
                        "No asset matches the search",
                        "The search looks through every folder under this one.",
                    );
                } else if entries.is_empty() {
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
                    let selected = selected_asset.as_deref() == Some(entry.path.as_path())
                        || state.content_selected.contains(&entry.path);
                    let response = tile(ui, entry, selected, &mut state.thumbnails).on_hover_text(
                        format!("{}\n{}{}", entry.name, entry.kind.label(), hint(entry.kind)),
                    );
                    let response = match badges.get(&entry.path) {
                        Some(badge) => crate::pipeline::paint_badge(ui, response, badge),
                        None => response,
                    };
                    let toggle = ui.input(|i| i.modifiers.command || i.modifiers.shift);
                    if response.clicked() && entry.kind != AssetKind::Folder {
                        command = Some(match toggle {
                            true => AssetCommand::ToggleSelected(entry.path.clone()),
                            false => AssetCommand::Select(entry.path.clone()),
                        });
                    }
                    if entry.kind.is_placeable()
                        || matches!(entry.kind, AssetKind::Texture | AssetKind::Material)
                    {
                        response.dnd_set_drag_payload(AssetPayload(entry.path.clone()));
                    }
                    if response.double_clicked() {
                        action = Some(entry.clone());
                    }
                    let many = state.content_selected.len();
                    response.context_menu(|ui| {
                        if let Some(chosen) = asset_menu(ui, entry, many, vcs) {
                            command = Some(chosen);
                        }
                    });
                }
            });
            // Right-clicking between the tiles is about the folder itself.
            let rest = ui.allocate_response(
                ui.available_size().max(egui::vec2(0.0, 40.0)),
                Sense::click(),
            );
            rest.context_menu(|ui| {
                if ui.button("Import Files Here...").clicked() {
                    command = Some(AssetCommand::ImportHere);
                    ui.close();
                }
                if ui.button("New Folder").clicked() {
                    command = Some(AssetCommand::NewFolder);
                    ui.close();
                }
                if ui.button("New Material").clicked() {
                    command = Some(AssetCommand::NewMaterial);
                    ui.close();
                }
                if ui.button("New Particles").clicked() {
                    command = Some(AssetCommand::NewParticles);
                    ui.close();
                }
                if ui.button("New Sequence").clicked() {
                    command = Some(AssetCommand::NewSequence);
                    ui.close();
                }
                if let Some(kind) = new_graph_menu(ui) {
                    command = Some(AssetCommand::NewGraph(kind));
                }
                if ui.button("Show in File Manager").clicked() {
                    command = Some(AssetCommand::Reveal(dir.clone()));
                    ui.close();
                }
                ui.separator();
                if ui.button("Find Unused Assets").clicked() {
                    command = Some(AssetCommand::FindUnused);
                    ui.close();
                }
                if ui.button("Fix Redirects").clicked() {
                    command = Some(AssetCommand::FixRedirects);
                    ui.close();
                }
                if (!state.content_search.trim().is_empty()
                    || state.content_tag.is_some()
                    || state.content_licence.is_some())
                    && ui.button("Save Search as Collection").clicked()
                {
                    command = Some(AssetCommand::SaveSearch);
                    ui.close();
                }
                if !state.content_selected.is_empty() && ui.button("Clear Selection").clicked() {
                    state.content_selected.clear();
                    ui.close();
                }
                if ui.button("Refresh").clicked() {
                    command = Some(AssetCommand::Refresh);
                    ui.close();
                }
            });
        });

    if let Some(entry) = action {
        open(editor, state, entry);
    }
    if let Some(command) = command {
        run(ui.ctx(), editor, state, &dir, command);
    }
}

/// Something the content browser's menus do to an asset or a folder.
#[derive(Debug, Clone)]
enum AssetCommand {
    Open(AssetEntry),
    /// Show it in the inspector.
    Select(PathBuf),
    /// Import it again from its recorded source.
    Reimport(PathBuf),
    OpenSource(PathBuf),
    /// Open the import dialog on the folder shown.
    ImportHere,
    Reveal(PathBuf),
    CopyPath(PathBuf),
    Assign(PathBuf),
    NewMaterial,
    NewParticles,
    NewSequence,
    /// A new graph of a kind (Phase 38): a component, a library, a `Types` asset and so on.
    NewGraph(ackee_engine::graph::GraphKind),
    Rename(PathBuf),
    Duplicate(PathBuf),
    Delete(PathBuf),
    References(PathBuf),
    NewFolder,
    Refresh,
    /// Open the prefab on its own (Phase 47a).
    EditPrefab(PathBuf),
    /// Write a prefab based on this one beside it.
    MakeVariant(PathBuf),
    /// Write a calibrated `*.sky.ron` beside an HDRI (Phase 50).
    MakeSky(PathBuf),
    /// Make a sky asset the scene's sky, its sun light matched.
    UseSky(PathBuf),
    /// Add it to, or take it from, the many-asset selection (ctrl-click, Phase 73c).
    ToggleSelected(PathBuf),
    ReferenceViewer(PathBuf),
    SizeMap(PathBuf),
    /// Edit one property across the selection, or this asset when nothing is selected.
    EditMany(PathBuf),
    AddToCollection(PathBuf),
    FindUnused,
    FixRedirects,
    /// Keep the search and filters as a collection that runs them again.
    SaveSearch,
    /// Check out, lock, unlock or refresh through Git or Perforce (Phase 84b).
    SourceControl(PathBuf, crate::pipeline::VcsAction),
}

/// The right-click menu of a tile. `many` is how many assets are ctrl-click selected.
fn asset_menu(
    ui: &mut egui::Ui,
    entry: &AssetEntry,
    many: usize,
    vcs: bool,
) -> Option<AssetCommand> {
    let mut chosen = None;
    let mut item = |ui: &mut egui::Ui, label: &str, command: AssetCommand| {
        if ui.button(label).clicked() {
            chosen = Some(command);
            ui.close();
        }
    };
    let path = entry.path.clone();
    item(ui, "Open", AssetCommand::Open(entry.clone()));
    item(
        ui,
        "Show in File Manager",
        AssetCommand::Reveal(path.clone()),
    );
    item(ui, "Copy Path", AssetCommand::CopyPath(path.clone()));
    let name = path.to_string_lossy().to_ascii_lowercase();
    if name.ends_with(".hdr") || name.ends_with(".exr") {
        ui.separator();
        item(ui, "Make Sky", AssetCommand::MakeSky(path.clone()));
    }
    if name.ends_with(".sky.ron") {
        ui.separator();
        item(ui, "Use as Sky", AssetCommand::UseSky(path.clone()));
    }
    if entry.kind == AssetKind::Prefab {
        ui.separator();
        item(ui, "Edit Prefab", AssetCommand::EditPrefab(path.clone()));
        item(ui, "Make Variant", AssetCommand::MakeVariant(path.clone()));
        ui.separator();
    }
    if matches!(entry.kind, AssetKind::Material | AssetKind::Texture) {
        item(
            ui,
            "Assign to Selection",
            AssetCommand::Assign(path.clone()),
        );
    }
    if entry.kind != AssetKind::Folder {
        item(
            ui,
            "Find References",
            AssetCommand::References(path.clone()),
        );
        item(
            ui,
            "Reference Viewer",
            AssetCommand::ReferenceViewer(path.clone()),
        );
        item(ui, "Size Map", AssetCommand::SizeMap(path.clone()));
        let edit = match many {
            0 | 1 => "Edit Tags, Licence or Settings...".to_owned(),
            n => format!("Edit {n} Selected Assets..."),
        };
        item(ui, &edit, AssetCommand::EditMany(path.clone()));
        item(
            ui,
            "Add to Collection...",
            AssetCommand::AddToCollection(path.clone()),
        );
    }
    if matches!(entry.kind, AssetKind::Model | AssetKind::VirtualMesh)
        && ackee_import::recorded_source(&path).is_ok()
    {
        ui.separator();
        item(ui, "Reimport", AssetCommand::Reimport(path.clone()));
        item(
            ui,
            "Open Source File",
            AssetCommand::OpenSource(path.clone()),
        );
    }
    ui.separator();
    item(ui, "Rename...", AssetCommand::Rename(path.clone()));
    item(ui, "Duplicate", AssetCommand::Duplicate(path.clone()));
    item(ui, "Delete...", AssetCommand::Delete(path));
    ui.separator();
    item(ui, "New Folder", AssetCommand::NewFolder);
    item(ui, "New Material", AssetCommand::NewMaterial);
    item(ui, "New Particles", AssetCommand::NewParticles);
    item(ui, "New Sequence", AssetCommand::NewSequence);
    if let Some(kind) = new_graph_menu(ui) {
        chosen = Some(AssetCommand::NewGraph(kind));
    }
    if vcs && entry.kind != AssetKind::Folder {
        ui.separator();
        ui.menu_button("Source Control", |ui| {
            for (label, vcs_action) in crate::pipeline::VCS_ACTIONS {
                if ui.button(*label).clicked() {
                    chosen = Some(AssetCommand::SourceControl(entry.path.clone(), *vcs_action));
                    ui.close();
                }
            }
        });
    }
    chosen
}

/// The New Graph submenu: one item for each kind of graph a project can hold.
fn new_graph_menu(ui: &mut egui::Ui) -> Option<ackee_engine::graph::GraphKind> {
    use ackee_engine::graph::GraphKind;
    let mut chosen = None;
    ui.menu_button("New Graph", |ui| {
        for kind in [
            GraphKind::Component,
            GraphKind::FunctionLibrary,
            GraphKind::MacroLibrary,
            GraphKind::Types,
            GraphKind::Animation,
            GraphKind::Behaviour,
            GraphKind::StateMachine,
            GraphKind::Synth,
            GraphKind::Material,
        ] {
            if ui
                .button(ackee_editor_core::graph_editor::kind_label(kind))
                .clicked()
            {
                chosen = Some(kind);
                ui.close();
            }
        }
    });
    chosen
}

/// Forgets the listings, so the next frame reads the disk again.
fn refresh(state: &mut UiState) {
    state.content_listing = None;
    state.content_tree = None;
    state.content_results = None;
}

fn run(
    ctx: &egui::Context,
    editor: &mut Editor,
    state: &mut UiState,
    dir: &Path,
    command: AssetCommand,
) {
    let root = editor.asset_root().to_path_buf();
    match command {
        AssetCommand::Open(entry) => open(editor, state, entry),
        AssetCommand::SourceControl(path, vcs_action) => {
            crate::pipeline::source_control_command(editor, state, dir, &path, vcs_action);
        }
        AssetCommand::Select(path) => crate::asset::select(editor, state, path),
        AssetCommand::Reimport(path) => {
            if let Some(file) = state.report(editor.reimport_model(&path)) {
                state.notify(format!(
                    "Reimported {}",
                    file.asset.file_name().unwrap_or_default().to_string_lossy()
                ));
                if let Some(preview) = &mut state.asset.preview {
                    preview.reload();
                }
            }
            refresh(state);
        }
        AssetCommand::OpenSource(path) => {
            let opened = ackee_import::recorded_source(&path)
                .map_err(|e| e.to_string())
                .and_then(|(_, source)| {
                    ackee_editor_core::asset_inspector::open_in_default_app(&source)
                });
            state.report(opened);
        }
        AssetCommand::ImportHere => {
            if state.import.is_none() {
                state.import = Some(crate::import::ImportDialog::new(
                    editor,
                    Vec::new(),
                    dir,
                    None,
                    Some(ctx),
                ));
            }
        }
        AssetCommand::Reveal(path) => {
            if let Err(error) = reveal(&path) {
                state.error(error);
            }
        }
        AssetCommand::CopyPath(path) => {
            let text = asset_ops::asset_reference(&root, &path)
                .unwrap_or_else(|| path.display().to_string());
            ctx.copy_text(text.clone());
            state.notify(format!("Copied {text}"));
        }
        AssetCommand::Rename(path) => {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            state.dialog = Some(Dialog::RenameAsset { path, name });
        }
        AssetCommand::MakeSky(path) => {
            let made = editor.make_sky(&path, ackee_editor_core::sky_tools::DEFAULT_SKY_LUX);
            if let Some(sky) = state.report(made) {
                state.notify(format!(
                    "Made {}; Use as Sky makes it the scene's",
                    sky.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
            refresh(state);
        }
        AssetCommand::UseSky(path) => {
            if let Some(sun) = state.report(editor.use_sky(&path)) {
                state.notify(match sun {
                    Some(sun) => format!(
                        "The sky and its sun ({:.1} klx) are the scene's",
                        sun.illuminance
                    ),
                    None => "The sky is the scene's; it has no sun to match".to_owned(),
                });
            }
        }
        AssetCommand::EditPrefab(path) => {
            if state.report(editor.open_prefab(&path)).is_some() {
                state.notify(format!(
                    "Editing {} on its own; save writes the prefab",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
        }
        AssetCommand::MakeVariant(path) => {
            let stem = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let variant = (1..)
                .map(|n| match n {
                    1 => path.with_file_name(format!("{stem}_variant.ron")),
                    n => path.with_file_name(format!("{stem}_variant_{n}.ron")),
                })
                .find(|p| !p.exists())
                .expect("a free name");
            if state.report(editor.make_variant(&path, &variant)).is_some() {
                state.notify(format!(
                    "Made {}",
                    variant.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
            refresh(state);
        }
        AssetCommand::Duplicate(path) => {
            if let Some(copy) = state.report(asset_ops::duplicate(&path)) {
                state.notify(format!(
                    "Made {}",
                    copy.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
            refresh(state);
        }
        AssetCommand::Delete(path) => {
            let (files, in_scene) = referrers(editor, &path);
            state.dialog = Some(Dialog::DeleteAsset {
                path,
                files,
                in_scene,
            });
        }
        AssetCommand::References(path) => {
            let (files, in_scene) = referrers(editor, &path);
            state.dialog = Some(Dialog::AssetReferences {
                path,
                files,
                in_scene,
            });
        }
        AssetCommand::NewFolder => {
            if let Some(folder) = state.report(asset_ops::new_folder(dir)) {
                state.dialog = Some(Dialog::RenameAsset {
                    name: folder
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    path: folder,
                });
            }
            refresh(state);
        }
        AssetCommand::Refresh => refresh(state),
        AssetCommand::Assign(path) => {
            if editor.selection().is_none() {
                state.error("select the entities to assign it to");
            }
            for entity in editor.selected() {
                let result = if ackee_editor_core::assets::classify(&path) == AssetKind::Texture {
                    editor.assign_texture(entity, &path)
                } else {
                    editor.assign_material(entity, &path)
                };
                state.report(result);
            }
        }
        AssetCommand::NewMaterial => {
            if let Some(path) = state.report(editor.new_material_file(dir)) {
                state.pending = Some(PendingAction::OpenMaterial(path));
            }
            refresh(state);
        }
        AssetCommand::NewSequence => {
            if let Some(path) = state.report(editor.new_sequence_file(dir)) {
                state.pending = Some(PendingAction::OpenSequence(path));
            }
            refresh(state);
        }
        AssetCommand::NewParticles => {
            if let Some(path) = state.report(editor.new_particles_file(dir)) {
                state.pending = Some(PendingAction::OpenParticles(path));
            }
            refresh(state);
        }
        AssetCommand::ToggleSelected(path) => {
            if !state.content_selected.remove(&path) {
                state.content_selected.insert(path);
            }
        }
        AssetCommand::ReferenceViewer(path) => {
            state.dialog = Some(Dialog::ReferenceViewer { path, depth: 2 });
        }
        AssetCommand::SizeMap(path) => state.dialog = Some(Dialog::SizeMap { path }),
        AssetCommand::EditMany(path) => {
            let mut paths: Vec<PathBuf> = state.content_selected.iter().cloned().collect();
            if !paths.contains(&path) {
                paths = vec![path];
            }
            state.dialog = Some(Dialog::BulkEdit(crate::asset_db::BulkEditState {
                paths,
                field: crate::asset_db::BulkField::AddTag,
                text: String::new(),
                value: String::new(),
            }));
        }
        AssetCommand::AddToCollection(path) => {
            let mut paths: Vec<PathBuf> = state.content_selected.iter().cloned().collect();
            if !paths.contains(&path) {
                paths = vec![path];
            }
            state.dialog = Some(Dialog::AddToCollection {
                paths,
                name: state.content_collection.clone().unwrap_or_default(),
            });
        }
        AssetCommand::FindUnused => {
            if let Some(paths) = state.report(editor.unused_assets()) {
                state.dialog = Some(Dialog::UnusedAssets { paths });
            }
        }
        AssetCommand::FixRedirects => {
            if let Some(removed) = state.report(editor.fix_redirects()) {
                state.notify(match removed {
                    0 => "No redirects to fix".to_owned(),
                    n => format!(
                        "Fixed {n} redirect{}; references now name where the assets are",
                        if n == 1 { "" } else { "s" }
                    ),
                });
            }
            refresh(state);
        }
        AssetCommand::SaveSearch => {
            let query = ackee_engine::assetdb::Query {
                text: state.content_search.trim().to_owned(),
                tags: state.content_tag.iter().cloned().collect(),
                licences: state.content_licence.iter().cloned().collect(),
                folder: asset_ops::asset_reference(&root, dir).filter(|f| !f.is_empty()),
                ..Default::default()
            };
            let name = [
                Some(state.content_search.trim().to_owned()).filter(|s| !s.is_empty()),
                state.content_tag.clone(),
                state.content_licence.clone(),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
            let saved =
                editor.set_collection(&name, ackee_editor_core::asset_db::Collection::Saved(query));
            if state.report(saved).is_some() {
                state.notify(format!("Saved the search as the collection {name}"));
            }
        }
        AssetCommand::NewGraph(kind) => {
            if let Some(path) =
                state.report(ackee_editor_core::graph_editor::new_graph_file(dir, kind))
            {
                state.pending = Some(PendingAction::OpenGraph(path));
            }
            refresh(state);
        }
    }
}

/// The files that refer to an asset (the open scene's file left out: what counts for it is
/// the scene in memory) and how many entities of the open scene do.
pub(crate) fn referrers(editor: &Editor, path: &Path) -> (Vec<PathBuf>, usize) {
    let root = editor.asset_root();
    let Some(reference) = asset_ops::asset_reference(root, path) else {
        return (Vec::new(), 0);
    };
    let scene = editor.scene_path();
    let files = asset_ops::references(root, &reference)
        .into_iter()
        .filter(|f| Some(f.as_path()) != scene)
        .collect();
    (files, editor.scene_references(&reference))
}

/// Shows a file or folder in the system's file manager.
fn reveal(path: &Path) -> Result<(), String> {
    let mut command = if cfg!(target_os = "windows") {
        let mut command = std::process::Command::new("explorer");
        command.arg(format!("/select,{}", path.display()));
        command
    } else if cfg!(target_os = "macos") {
        let mut command = std::process::Command::new("open");
        command.arg("-R").arg(path);
        command
    } else {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        });
        command
    };
    command
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("cannot open the file manager: {e}"))
}

/// The content browser's dialogs: rename, delete and references. Returns whether to close.
pub(crate) fn dialog(
    ctx: &egui::Context,
    editor: &mut Editor,
    state: &mut UiState,
    dialog: Dialog,
) -> bool {
    let root = editor.asset_root().to_path_buf();
    let shown = |path: &Path| {
        asset_ops::asset_reference(&root, path).unwrap_or_else(|| path.display().to_string())
    };
    let mut close = false;
    match dialog {
        Dialog::RenameAsset { path, mut name } => {
            egui::Modal::new(egui::Id::new("ackee_rename_asset")).show(ctx, |ui| {
                ui.heading("Rename");
                ui.label(shown(&path));
                let response = ui.text_edit_singleline(&mut name);
                response.request_focus();
                ui.label(
                    RichText::new("Scenes, prefabs and other assets that refer to it are updated.")
                        .size(11.5)
                        .color(theme::TEXT_SECONDARY),
                );
                ui.horizontal(|ui| {
                    let enter =
                        response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui.button("Rename").clicked() || enter {
                        if let Some(renamed) = state.report(editor.rename_asset(&path, &name)) {
                            if !renamed.updated.is_empty() {
                                state.notify(format!(
                                    "Renamed; updated {} file{} that referred to it",
                                    renamed.updated.len(),
                                    if renamed.updated.len() == 1 { "" } else { "s" }
                                ));
                            }
                            if state.content_dir.as_deref() == Some(path.as_path()) {
                                state.content_dir = Some(renamed.path);
                            }
                            close = true;
                        }
                        refresh(state);
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
            if !close {
                state.dialog = Some(Dialog::RenameAsset { path, name });
            }
        }
        Dialog::DeleteAsset {
            path,
            files,
            in_scene,
        } => {
            egui::Modal::new(egui::Id::new("ackee_delete_asset")).show(ctx, |ui| {
                ui.heading("Delete");
                ui.label(shown(&path));
                if files.is_empty() && in_scene == 0 {
                    ui.label("Nothing refers to it.");
                } else {
                    ui.label(
                        RichText::new(format!(
                            "Still used by {}{} — they will be missing it.",
                            if in_scene > 0 {
                                format!("{in_scene} entities of the open scene")
                            } else {
                                String::new()
                            },
                            if files.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    "{}{} file{}",
                                    if in_scene > 0 { " and " } else { "" },
                                    files.len(),
                                    if files.len() == 1 { "" } else { "s" }
                                )
                            }
                        ))
                        .color(theme::WARNING),
                    );
                    for file in files.iter().take(8) {
                        ui.label(RichText::new(shown(file)).monospace().size(11.0));
                    }
                }
                ui.label(
                    RichText::new(format!(
                        "It goes to {}, where it can be recovered.",
                        editor.trash_dir().display()
                    ))
                    .size(11.5)
                    .color(theme::TEXT_SECONDARY),
                );
                ui.horizontal(|ui| {
                    if ui.button("Delete").clicked() {
                        let trash = editor.trash_dir();
                        if state
                            .report(asset_ops::move_to_trash(&root, &path, &trash))
                            .is_some()
                        {
                            close = true;
                        }
                        refresh(state);
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
        }
        Dialog::AssetReferences {
            path,
            files,
            in_scene,
        } => {
            egui::Modal::new(egui::Id::new("ackee_asset_references")).show(ctx, |ui| {
                ui.heading("References");
                ui.label(shown(&path));
                ui.add_space(4.0);
                if in_scene > 0 {
                    ui.label(format!(
                        "{in_scene} entit{} of the open scene",
                        if in_scene == 1 { "y" } else { "ies" }
                    ));
                }
                if files.is_empty() && in_scene == 0 {
                    ui.label("Nothing refers to it.");
                }
                egui::ScrollArea::vertical()
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for file in &files {
                            let link = ui.add(
                                egui::Label::new(RichText::new(shown(file)).monospace().size(11.5))
                                    .sense(Sense::click()),
                            );
                            if link
                                .on_hover_text(
                                    "Open it (scenes and graphs) or show it in its folder",
                                )
                                .clicked()
                            {
                                let entry = AssetEntry {
                                    kind: ackee_editor_core::assets::classify(file),
                                    name: file
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_default(),
                                    path: file.clone(),
                                };
                                match entry.kind {
                                    AssetKind::Scene
                                    | AssetKind::Graph
                                    | AssetKind::AnimationGraph
                                    | AssetKind::SynthGraph
                                    | AssetKind::MaterialGraph => {
                                        open(editor, state, entry);
                                    }
                                    _ => state.content_dir = file.parent().map(Path::to_path_buf),
                                }
                                close = true;
                            }
                        }
                    });
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        }
        _ => close = true,
    }
    close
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

/// The asset directory's folders down the panel's left side, the open one lit. The tree is
/// walked when the listing is, every couple of seconds, not every frame.
fn folder_tree(ui: &mut egui::Ui, state: &mut UiState, root: &Path, dir: &Path) {
    let stale = state
        .content_tree
        .as_ref()
        .is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(2));
    if stale {
        let root_name = root
            .file_name()
            .map_or_else(|| "assets".into(), |n| n.to_string_lossy().into_owned());
        let mut folders = vec![(0, root.to_path_buf(), root_name)];
        collect_folders(root, 1, &mut folders);
        state.content_tree = Some((Instant::now(), folders));
    }
    let folders = state
        .content_tree
        .as_ref()
        .map(|(_, folders)| folders.clone())
        .unwrap_or_default();
    egui::Panel::left("ackee_content_tree")
        .resizable(true)
        .default_size(168.0)
        .size_range(110.0..=320.0)
        .frame(egui::Frame::new().inner_margin(egui::Margin {
            left: 0,
            right: 6,
            top: 0,
            bottom: 0,
        }))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    for (depth, path, name) in &folders {
                        let (rect, response) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), theme::ROW - 1.0),
                            Sense::click(),
                        );
                        let open = path == dir;
                        if open {
                            ui.painter()
                                .rect_filled(rect, theme::RADIUS, theme::ACCENT_TINT);
                        } else if response.hovered() {
                            ui.painter().rect_filled(rect, theme::RADIUS, theme::HOVER);
                        }
                        let left = rect.left() + 8.0 + *depth as f32 * 12.0;
                        icons::paint(
                            ui.painter(),
                            Rect::from_center_size(
                                egui::pos2(left + 6.0, rect.center().y),
                                Vec2::splat(12.0),
                            ),
                            Icon::Folder,
                            if open {
                                theme::ACCENT
                            } else {
                                look(AssetKind::Folder).1
                            },
                        );
                        ui.painter().with_clip_rect(rect).text(
                            egui::pos2(left + 18.0, rect.center().y),
                            Align2::LEFT_CENTER,
                            name,
                            FontId::proportional(12.0),
                            if open {
                                theme::TEXT
                            } else {
                                theme::TEXT_SECONDARY
                            },
                        );
                        if response.clicked() {
                            state.content_dir = Some(path.clone());
                        }
                    }
                });
        });
}

/// The folders under `dir`, depth first, to a depth and a count no project should reach.
fn collect_folders(dir: &Path, depth: usize, out: &mut Vec<Folder>) {
    if depth > 6 {
        return;
    }
    for entry in list_directory(dir).unwrap_or_default() {
        if out.len() >= 400 {
            return;
        }
        if entry.kind == AssetKind::Folder {
            out.push((depth, entry.path.clone(), entry.name.clone()));
            collect_folders(&entry.path, depth + 1, out);
        }
    }
}

fn tile(
    ui: &mut egui::Ui,
    entry: &AssetEntry,
    selected: bool,
    thumbnails: &mut crate::thumbnails::Thumbnails,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(TILE, Sense::click_and_drag());
    let (icon, color) = look(entry.kind);
    // A texture shows itself, and a model or a material a drawing of itself; everything
    // else its kind's icon (and those too, until their thumbnail has been made).
    let visible = ui.is_rect_visible(rect);
    let picture = match entry.kind {
        AssetKind::Texture if visible => thumbnails.get(ui.ctx(), &entry.path),
        AssetKind::Model | AssetKind::VirtualMesh | AssetKind::Material if visible => {
            thumbnails.get_rendered(ui.ctx(), &entry.path)
        }
        _ => None,
    };
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, CornerRadius::same(6), theme::ACCENT_TINT);
    } else if response.hovered() || response.dragged() {
        painter.rect_filled(rect, CornerRadius::same(6), theme::HOVER);
    }
    let thumbnail = Rect::from_min_size(
        rect.min + egui::vec2(4.0, 4.0),
        egui::vec2(rect.width() - 8.0, THUMBNAIL),
    );
    painter.rect_filled(thumbnail, CornerRadius::same(4), theme::RAISED);
    match &picture {
        Some(texture) => {
            // Fitted inside the thumbnail at the image's own shape.
            let size = texture.size_vec2();
            let scale = (thumbnail.width() / size.x).min(thumbnail.height() / size.y);
            egui::Image::new(texture)
                .corner_radius(3)
                .paint_at(ui, Rect::from_center_size(thumbnail.center(), size * scale));
        }
        None => icons::paint(
            painter,
            Rect::from_center_size(thumbnail.center(), Vec2::splat(28.0)),
            icon,
            color,
        ),
    }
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
        // Both graph kinds go to the graph editor: an animation graph is the same document
        // with pose pins.
        AssetKind::Graph
        | AssetKind::AnimationGraph
        | AssetKind::SynthGraph
        | AssetKind::MaterialGraph => state.pending = Some(PendingAction::OpenGraph(entry.path)),
        AssetKind::CharacterRecipe => {
            state.pending = Some(PendingAction::OpenCreator(Some(entry.path)))
        }
        AssetKind::Character => state.pending = Some(PendingAction::OpenModel(entry.path)),
        AssetKind::FaceCapture => {
            // A performance needs a face to play on, so it goes to whatever the Model view is
            // already previewing.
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
        AssetKind::Material => state.pending = Some(PendingAction::OpenMaterial(entry.path)),
        AssetKind::Particles | AssetKind::Effect => {
            state.pending = Some(PendingAction::OpenParticles(entry.path))
        }
        AssetKind::Sequence => state.pending = Some(PendingAction::OpenSequence(entry.path)),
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
        AssetKind::Character => (Icon::Person, Color32::from_rgb(235, 175, 150)),
        AssetKind::Ragdoll => (Icon::Person, Color32::from_rgb(210, 160, 120)),
        AssetKind::Terrain => (Icon::Mountain, Color32::from_rgb(140, 190, 110)),
        AssetKind::Foliage => (Icon::Particles, Color32::from_rgb(110, 170, 90)),
        AssetKind::Particles | AssetKind::Effect => (Icon::Spark, Color32::from_rgb(250, 190, 90)),
        AssetKind::Sequence => (Icon::Play, Color32::from_rgb(150, 200, 250)),
        AssetKind::Texture => (Icon::Image, Color32::from_rgb(240, 150, 110)),
        AssetKind::Sound => (Icon::Sound, Color32::from_rgb(110, 210, 220)),
        AssetKind::InputMap | AssetKind::InputRecording => {
            (Icon::File, Color32::from_rgb(190, 190, 190))
        }
        AssetKind::Graph => (Icon::Graph, theme::GRAPH),
        AssetKind::AnimationGraph => (Icon::Graph, Color32::from_rgb(230, 150, 210)),
        AssetKind::SynthGraph => (Icon::Sound, Color32::from_rgb(150, 220, 170)),
        AssetKind::MaterialGraph => (Icon::Graph, Color32::from_rgb(240, 200, 120)),
        AssetKind::Rig => (Icon::Person, Color32::from_rgb(200, 180, 140)),
        AssetKind::Retarget => (Icon::Person, Color32::from_rgb(190, 170, 200)),
        AssetKind::FaceCapture => (Icon::File, Color32::from_rgb(240, 170, 190)),
        AssetKind::FaceMap => (Icon::File, Color32::from_rgb(220, 160, 180)),
        AssetKind::CharacterRecipe => (Icon::Person, Color32::from_rgb(235, 195, 160)),
        AssetKind::Groom => (Icon::File, Color32::from_rgb(190, 150, 120)),
        AssetKind::Other => (Icon::File, Color32::from_rgb(150, 150, 150)),
    }
}

fn hint(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Folder => "\nDouble-click to open",
        AssetKind::Scene => "\nDouble-click to edit",
        AssetKind::Prefab | AssetKind::Model => {
            "\nClick to inspect it; drag into the viewport, or double-click to place"
        }
        AssetKind::Texture => "\nDrag onto a material, or double-click to assign to the selection",
        AssetKind::Material => {
            "\nDouble-click to edit it; drag onto a material's file field, or right-click to \
             assign it to the selection"
        }
        AssetKind::PhysicsMaterial => "\nDrag onto a collider's material field",
        AssetKind::Ragdoll => "\nName it in an entity's ragdoll field",
        AssetKind::Terrain => "\nName it in an entity's terrain field",
        AssetKind::Foliage => "\nName it in a terrain manifest's grass or trees",
        AssetKind::Graph
        | AssetKind::AnimationGraph
        | AssetKind::SynthGraph
        | AssetKind::MaterialGraph => "\nDouble-click to open in the graph editor",
        AssetKind::Character => "\nDouble-click to inspect and preview it",
        AssetKind::CharacterRecipe => "\nDouble-click to open it in the character creator",
        AssetKind::FaceCapture => "\nDouble-click to play it on the model preview",
        _ => "",
    }
}

/// The tag, licence and collection pickers (Phase 73c), from what the registry holds.
fn database_filters(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let Ok(registry) = editor.asset_registry() else {
        return;
    };
    let tags = registry.tags();
    let licences = registry.licences();
    let collections: Vec<String> = editor.collections().collections.into_keys().collect();
    let mut licence_options = licences;
    licence_options.push("none".into());
    picker(ui, "content_tag", "Tag", &mut state.content_tag, &tags);
    picker(
        ui,
        "content_licence",
        "Licence",
        &mut state.content_licence,
        &licence_options,
    );
    picker(
        ui,
        "content_collection",
        "Collection",
        &mut state.content_collection,
        &collections,
    );
}

/// What the browser lists while a tag, licence or collection filter is on: the registry's
/// answer, under the folder shown (a collection shows wherever its assets are).
fn database_entries(
    editor: &mut Editor,
    state: &mut UiState,
    root: &Path,
    dir: &Path,
    text: &str,
) -> Vec<AssetEntry> {
    let names: Vec<String> = match state.content_collection.clone() {
        Some(collection) => match editor.collection_assets(&collection) {
            Ok(names) => names,
            Err(error) => {
                state.error(error);
                state.content_collection = None;
                return Vec::new();
            }
        },
        None => {
            let query = ackee_engine::assetdb::Query {
                text: text.to_owned(),
                tags: state.content_tag.iter().cloned().collect(),
                licences: state.content_licence.iter().cloned().collect(),
                folder: asset_ops::asset_reference(root, dir).filter(|f| !f.is_empty()),
                ..Default::default()
            };
            editor
                .find_assets(&query)
                .unwrap_or_default()
                .into_iter()
                .map(|record| record.path)
                .collect()
        }
    };
    let filter_tag = state.content_tag.clone();
    let filter_licence = state.content_licence.clone();
    let registry = editor.asset_registry().ok();
    names
        .into_iter()
        .filter(|name| {
            // A collection still honours the tag and licence filters.
            let record = registry.and_then(|r| r.get(name));
            filter_tag
                .as_ref()
                .is_none_or(|tag| record.is_some_and(|r| r.tags.contains(tag)))
                && filter_licence.as_ref().is_none_or(|licence| {
                    record.is_some_and(|r| match &r.licence {
                        Some(l) => l.eq_ignore_ascii_case(licence),
                        None => licence == "none",
                    })
                })
        })
        .map(|name| {
            let path = root.join(&name);
            AssetEntry {
                kind: ackee_editor_core::assets::classify(&path),
                name: name.rsplit('/').next().unwrap_or(&name).to_owned(),
                path,
            }
        })
        .collect()
}

/// One of the content browser's database pickers: any, or one of `options`.
fn picker(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    value: &mut Option<String>,
    options: &[String],
) {
    if options.is_empty() && value.is_none() {
        return;
    }
    egui::ComboBox::from_id_salt(id)
        .selected_text(value.clone().unwrap_or_else(|| label.to_owned()))
        .width(96.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(value, None, format!("Any {}", label.to_lowercase()));
            for option in options {
                ui.selectable_value(value, Some(option.clone()), option);
            }
        });
}
