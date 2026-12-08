//! The command palette (Ctrl+K): one field that runs any command, creates any preset, selects
//! any entity, opens any asset and shows any panel. It is the answer to menus that keep
//! growing: nothing has to be found, only named.

use std::path::Path;

use ackee_editor_core::assets::{AssetEntry, AssetKind, list_directory};
use ackee_editor_core::{Editor, Matching, Preset};
use ackee_engine::ecs::Entity;
use egui::{Align2, Color32, CornerRadius, FontId, Key, Modifiers, Rect, RichText, Sense, Vec2};

use crate::app::Tab;
use crate::icons::{self, Icon};
use crate::theme;
use crate::widgets;

/// Something the editor does that has a name. The window runs it (see `EditorApp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Save,
    SaveAs,
    NewScene,
    Undo,
    Redo,
    Duplicate,
    Delete,
    Copy,
    Cut,
    Paste,
    FrameSelection,
    FrameAll,
    SelectAll,
    DeselectAll,
    InvertSelection,
    SelectChildren,
    SelectDescendants,
    SelectParent,
    SelectMatching(Matching),
    HideSelection,
    IsolateSelection,
    ShowAll,
    ToggleLock,
    UnlockAll,
    SnapToFloor,
    Group,
    Ungroup,
    ToggleSurfaceSnap,
    Measure,
    ToggleGameView,
    NextTool,
    Rename,
    Pilot,
    Pivot(crate::level::PivotMode),
    PlayOrStop,
    PauseOrResume,
    StepFrame,
    MoveTool,
    RotateTool,
    ScaleTool,
    ToggleSnap,
    ToggleLocalAxes,
    SceneView,
    GameView,
    TogglePhysicsOverlay,
    BuildModule,
    PackageGame,
    PlayOnDevice,
    BakeLighting,
    BakeNavigation,
    ToggleNavigationOverlay,
    ToggleRoomsOverlay,
    FitRoomToChildren,
    BakeFromDynamicGi,
    ProjectSettings,
    EditorPreferences,
    ResetLayout,
    About,
    /// Open the import dialog.
    Import,
    /// Reimport every model whose source changed.
    ReimportChanged,
}

/// Every command, for the keymap: its name and its default shortcut.
pub(crate) fn command_table() -> &'static [(Command, &'static str, &'static str, Icon)] {
    &COMMANDS
}

/// A command's name and default shortcut, on the platform the editor runs on.
pub(crate) fn command_names(command: Command) -> Option<(&'static str, &'static str)> {
    names_on(command, cfg!(target_os = "macos"))
}

/// Defaults a Mac takes in place of the table's, where the table's is a key macOS keeps for
/// itself: Cmd+H hides the application, so Show All is Option+H there (Blender's key for
/// showing everything again).
const MAC_DEFAULTS: [(Command, &str); 1] = [(Command::ShowAll, "Alt+H")];

fn names_on(command: Command, mac: bool) -> Option<(&'static str, &'static str)> {
    let (_, label, shortcut, _) = COMMANDS.iter().find(|(c, ..)| *c == command)?;
    let mac_default = MAC_DEFAULTS
        .iter()
        .find(|(c, _)| mac && *c == command)
        .map(|(_, key)| *key);
    Some((*label, mac_default.unwrap_or(shortcut)))
}

/// Every command: its name as typed, its default shortcut, and its icon.
const COMMANDS: [(Command, &str, &str, Icon); 65] = [
    (Command::Save, "Save Scene", "Ctrl+S", Icon::File),
    (
        Command::SaveAs,
        "Save Scene As...",
        "Ctrl+Shift+S",
        Icon::File,
    ),
    (Command::NewScene, "New Scene", "Ctrl+N", Icon::Plus),
    (Command::Undo, "Undo", "Ctrl+Z", Icon::Undo),
    (Command::Redo, "Redo", "Ctrl+Y", Icon::Redo),
    (
        Command::Duplicate,
        "Duplicate Selection",
        "Ctrl+D",
        Icon::Plus,
    ),
    (Command::Delete, "Delete Selection", "Del", Icon::Trash),
    (Command::Copy, "Copy Selection", "Ctrl+C", Icon::Copy),
    (Command::Cut, "Cut Selection", "Ctrl+X", Icon::Copy),
    (Command::Paste, "Paste", "Ctrl+V", Icon::Paste),
    (
        Command::FrameSelection,
        "Frame Selection",
        "F",
        Icon::Search,
    ),
    (Command::FrameAll, "Frame All", "Home", Icon::Search),
    (Command::SelectAll, "Select All", "Ctrl+A", Icon::Check),
    (Command::DeselectAll, "Deselect All", "Esc", Icon::Close),
    (
        Command::InvertSelection,
        "Invert Selection",
        "Ctrl+I",
        Icon::Check,
    ),
    (Command::SelectChildren, "Select Children", "", Icon::Check),
    (
        Command::SelectDescendants,
        "Select All Descendants",
        "",
        Icon::Check,
    ),
    (Command::SelectParent, "Select Parent", "", Icon::Check),
    (
        Command::SelectMatching(Matching::Kind),
        "Select Matching: Same Kind",
        "",
        Icon::Check,
    ),
    (
        Command::SelectMatching(Matching::Prefab),
        "Select Matching: Same Prefab",
        "",
        Icon::Check,
    ),
    (
        Command::SelectMatching(Matching::Mesh),
        "Select Matching: Same Mesh",
        "",
        Icon::Check,
    ),
    (
        Command::SelectMatching(Matching::Material),
        "Select Matching: Same Material",
        "",
        Icon::Check,
    ),
    (Command::HideSelection, "Hide Selected", "H", Icon::EyeOff),
    (
        Command::IsolateSelection,
        "Show Only Selected",
        "Shift+H",
        Icon::Eye,
    ),
    (Command::ShowAll, "Show All", "Ctrl+H", Icon::Eye),
    (
        Command::ToggleLock,
        "Lock / Unlock Selected",
        "Ctrl+L",
        Icon::Lock,
    ),
    (Command::UnlockAll, "Unlock All", "", Icon::Unlock),
    (Command::SnapToFloor, "Snap to Floor", "End", Icon::Floor),
    (Command::Group, "Group Selection", "Ctrl+G", Icon::Box),
    (
        Command::ToggleSurfaceSnap,
        "Toggle Surface Snapping",
        "",
        Icon::Surface,
    ),
    (Command::Measure, "Measure Tool", "M", Icon::Ruler),
    (Command::ToggleGameView, "Toggle Game View", "G", Icon::Eye),
    (
        Command::NextTool,
        "Next Transform Tool",
        "Space",
        Icon::Move,
    ),
    (Command::Rename, "Rename Selection", "F2", Icon::File),
    (
        Command::Pilot,
        "Pilot Selection",
        "Ctrl+Shift+P",
        Icon::Camera,
    ),
    (Command::Ungroup, "Ungroup", "Ctrl+Shift+G", Icon::Empty),
    (
        Command::Pivot(crate::level::PivotMode::Primary),
        "Pivot: Primary Entity",
        "",
        Icon::Axes,
    ),
    (
        Command::Pivot(crate::level::PivotMode::Center),
        "Pivot: Selection Center",
        "",
        Icon::Axes,
    ),
    (
        Command::Pivot(crate::level::PivotMode::Bottom),
        "Pivot: Selection Bottom",
        "",
        Icon::Axes,
    ),
    (Command::PlayOrStop, "Play / Stop", "Ctrl+P", Icon::Play),
    (Command::PauseOrResume, "Pause / Resume", "", Icon::Pause),
    (Command::StepFrame, "Step One Frame", "", Icon::Step),
    (Command::MoveTool, "Move Tool", "W", Icon::Move),
    (Command::RotateTool, "Rotate Tool", "E", Icon::Rotate),
    (Command::ScaleTool, "Scale Tool", "R", Icon::Scale),
    (Command::ToggleSnap, "Toggle Snapping", "", Icon::Magnet),
    (
        Command::ToggleLocalAxes,
        "Toggle Local / World Axes",
        "",
        Icon::Globe,
    ),
    (Command::SceneView, "View: Scene Camera", "", Icon::Camera),
    (Command::GameView, "View: Game Camera", "", Icon::Camera),
    (
        Command::TogglePhysicsOverlay,
        "Toggle Physics Overlay",
        "",
        Icon::Physics,
    ),
    (Command::BuildModule, "Build Gameplay Module", "", Icon::Box),
    (Command::PackageGame, "Package Game", "", Icon::Box),
    (
        Command::PlayOnDevice,
        "Play on Device (the connected iPhone or iPad, or the Simulator)",
        "",
        Icon::Play,
    ),
    (Command::BakeLighting, "Bake Lighting", "", Icon::Sun),
    (
        Command::BakeNavigation,
        "Bake Navigation",
        "",
        Icon::Physics,
    ),
    (
        Command::ToggleNavigationOverlay,
        "Toggle Navigation Overlay",
        "",
        Icon::Physics,
    ),
    (
        Command::ToggleRoomsOverlay,
        "Toggle Rooms Overlay",
        "",
        Icon::Grid,
    ),
    (
        Command::FitRoomToChildren,
        "Fit Room to Children",
        "",
        Icon::Grid,
    ),
    (
        Command::BakeFromDynamicGi,
        "Bake from Dynamic GI",
        "",
        Icon::Sun,
    ),
    (
        Command::ProjectSettings,
        "Project Settings...",
        "",
        Icon::Wrench,
    ),
    (
        Command::EditorPreferences,
        "Editor Preferences...",
        "",
        Icon::Wrench,
    ),
    (Command::ResetLayout, "Reset Layout", "", Icon::Grid),
    (Command::Import, "Import Files...", "", Icon::Plus),
    (
        Command::ReimportChanged,
        "Reimport Changed Sources",
        "",
        Icon::Refresh,
    ),
    (Command::About, "About Ackee Editor", "", Icon::Info),
];

/// What a chosen row does.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Run(Command),
    Create(Preset),
    Select(Entity),
    Show(Tab),
    Open(AssetEntry),
}

/// Which rows the palette lists. Tab moves through them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    All,
    Create,
    Commands,
    Entities,
    Assets,
    Panels,
}

impl Scope {
    const ORDER: [Self; 6] = [
        Self::All,
        Self::Create,
        Self::Commands,
        Self::Entities,
        Self::Assets,
        Self::Panels,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Create => "Create",
            Self::Commands => "Commands",
            Self::Entities => "Entities",
            Self::Assets => "Assets",
            Self::Panels => "Panels",
        }
    }
}

/// The open palette.
#[derive(Debug, Clone)]
pub struct Palette {
    query: String,
    scope: Scope,
    /// The lit row, counted through every group.
    selected: usize,
    focus: bool,
    /// The keyboard moved the lit row, so it scrolls into view.
    follow: bool,
    /// Every asset under the asset root, listed once when the palette opens.
    assets: Vec<AssetEntry>,
}

impl Palette {
    pub fn open(asset_root: &Path) -> Self {
        let mut assets = Vec::new();
        collect_assets(asset_root, 0, &mut assets);
        Self {
            query: String::new(),
            scope: Scope::All,
            selected: 0,
            focus: true,
            follow: false,
            assets,
        }
    }

    /// Types `query` into the field, as a test or a script would.
    pub fn set_query(&mut self, query: &str) {
        query.clone_into(&mut self.query);
        self.selected = 0;
    }
}

/// Everything under `dir`, folders included, to a sane depth and count.
fn collect_assets(dir: &Path, depth: usize, out: &mut Vec<AssetEntry>) {
    const LIMIT: usize = 4000;
    for entry in list_directory(dir).unwrap_or_default() {
        if out.len() >= LIMIT {
            return;
        }
        let folder = (entry.kind == AssetKind::Folder).then(|| entry.path.clone());
        out.push(entry);
        if let Some(folder) = folder
            && depth < 6
        {
            collect_assets(&folder, depth + 1, out);
        }
    }
}

/// How well `text` answers `query`: higher is better, `None` is no match. A run of the query
/// in the text beats its letters scattered through it, and earlier beats later.
fn score(query: &str, text: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let text = text.to_lowercase();
    if let Some(at) = text.find(query) {
        let word_start = at == 0 || !text.as_bytes()[at - 1].is_ascii_alphanumeric();
        return Some(1000 - at as i32 + if word_start { 200 } else { 0 } - text.len() as i32 / 4);
    }
    let mut gaps = 0;
    let mut rest = text.chars();
    for wanted in query.chars().filter(|c| !c.is_whitespace()) {
        loop {
            match rest.next() {
                Some(found) if found == wanted => break,
                Some(_) => gaps += 1,
                None => return None,
            }
        }
    }
    Some(300 - gaps)
}

struct Row {
    icon: Icon,
    tint: Color32,
    title: String,
    detail: String,
    hint: String,
    action: Action,
    score: i32,
}

/// Draws the palette over everything. Returns the chosen action; closes itself when one is
/// chosen, on Escape and on a click outside.
pub fn show(
    ctx: &egui::Context,
    slot: &mut Option<Palette>,
    editor: &Editor,
    keys: &std::collections::BTreeMap<String, String>,
) -> Option<Action> {
    let palette = slot.as_mut()?;
    let query = palette.query.trim().to_lowercase();
    let scope = palette.scope;
    let cap = if scope == Scope::All { 5 } else { 60 };
    let root = editor.asset_root().to_path_buf();

    let mut groups: Vec<(&str, Vec<Row>)> = Vec::new();
    let mut group = |name: &'static str, wanted: Scope, rows: Vec<Row>| {
        if scope != Scope::All && scope != wanted {
            return;
        }
        let mut rows = rows;
        rows.sort_by_key(|row| std::cmp::Reverse(row.score));
        rows.truncate(cap);
        if !rows.is_empty() {
            groups.push((name, rows));
        }
    };
    group(
        "Create",
        Scope::Create,
        Preset::ALL
            .into_iter()
            .filter_map(|preset| {
                Some(Row {
                    icon: Icon::Plus,
                    tint: theme::ACCENT,
                    title: preset.label().to_owned(),
                    detail: "Placed in front of the camera".to_owned(),
                    hint: String::new(),
                    action: Action::Create(preset),
                    score: score(&query, preset.label())?,
                })
            })
            .collect(),
    );
    group(
        "Commands",
        Scope::Commands,
        COMMANDS
            .iter()
            .filter_map(|(command, label, _, icon)| {
                Some(Row {
                    icon: *icon,
                    tint: theme::TEXT_SECONDARY,
                    title: (*label).to_owned(),
                    detail: String::new(),
                    hint: crate::keymap::shown(keys, *command),
                    action: Action::Run(*command),
                    score: score(&query, label)?,
                })
            })
            .collect(),
    );
    group(
        "Entities",
        Scope::Entities,
        // With nothing typed, the whole scene is noise: entities answer a name.
        if query.is_empty() && scope == Scope::All {
            Vec::new()
        } else {
            editor
                .hierarchy()
                .into_iter()
                .filter_map(|row| {
                    let (icon, tint) = crate::hierarchy::kind_icon(row.kind);
                    Some(Row {
                        icon,
                        tint,
                        score: score(&query, &row.label)?,
                        title: row.label,
                        detail: row.prefab.unwrap_or_default(),
                        hint: "Select".to_owned(),
                        action: Action::Select(row.entity),
                    })
                })
                .collect()
        },
    );
    group(
        "Assets",
        Scope::Assets,
        if query.is_empty() && scope == Scope::All {
            Vec::new()
        } else {
            palette
                .assets
                .iter()
                .filter_map(|entry| {
                    let (icon, tint) = crate::content::look(entry.kind);
                    let folder = entry
                        .path
                        .parent()
                        .and_then(|parent| parent.strip_prefix(&root).ok())
                        .map(|relative| relative.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_default();
                    Some(Row {
                        icon,
                        tint,
                        title: entry.name.clone(),
                        detail: folder,
                        hint: entry.kind.label().to_owned(),
                        action: Action::Open(entry.clone()),
                        score: score(&query, &entry.name)?,
                    })
                })
                .collect()
        },
    );
    group(
        "Panels",
        Scope::Panels,
        Tab::ALL
            .into_iter()
            .filter_map(|tab| {
                Some(Row {
                    icon: Icon::Grid,
                    tint: theme::TEXT_SECONDARY,
                    title: tab.title().to_owned(),
                    detail: String::new(),
                    hint: "Show".to_owned(),
                    action: Action::Show(tab),
                    score: score(&query, tab.title())?,
                })
            })
            .collect(),
    );
    // The group holding the best match leads, so the first row is the one most wanted.
    if !query.is_empty() {
        groups.sort_by_key(|(_, rows)| std::cmp::Reverse(rows.first().map_or(0, |row| row.score)));
    }
    let count: usize = groups.iter().map(|(_, rows)| rows.len()).sum();
    palette.selected = palette.selected.min(count.saturating_sub(1));

    // The keys that are the palette's own, taken before the text field sees them.
    let (down, up, enter, tab, back_tab) = ctx.input_mut(|input| {
        (
            input.consume_key(Modifiers::NONE, Key::ArrowDown),
            input.consume_key(Modifiers::NONE, Key::ArrowUp),
            input.consume_key(Modifiers::NONE, Key::Enter),
            input.consume_key(Modifiers::NONE, Key::Tab),
            input.consume_key(Modifiers::SHIFT, Key::Tab),
        )
    });
    if down && count > 0 {
        palette.selected = (palette.selected + 1) % count;
        palette.follow = true;
    }
    if up && count > 0 {
        palette.selected = (palette.selected + count - 1) % count;
        palette.follow = true;
    }
    if tab || back_tab {
        let at = Scope::ORDER.iter().position(|s| *s == scope).unwrap_or(0);
        let next = if back_tab {
            at + Scope::ORDER.len() - 1
        } else {
            at + 1
        };
        palette.scope = Scope::ORDER[next % Scope::ORDER.len()];
        palette.selected = 0;
    }

    let mut chosen: Option<Action> = None;
    let id = egui::Id::new("ackee_palette");
    let modal = egui::Modal::new(id)
        .area(egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, egui::vec2(0.0, 92.0)))
        .backdrop_color(Color32::from_black_alpha(120))
        .frame(
            egui::Frame::new()
                .fill(theme::PANEL)
                .stroke(egui::Stroke::new(1.0, theme::ACCENT_LINE))
                .corner_radius(10)
                .shadow(egui::Shadow {
                    offset: [0, 12],
                    blur: 40,
                    spread: 0,
                    color: Color32::from_black_alpha(140),
                })
                .inner_margin(egui::Margin::same(10)),
        )
        .show(ctx, |ui| {
            ui.set_width(600.0);
            ui.horizontal(|ui| {
                let (slot, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(slot.center(), Vec2::splat(16.0)),
                    Icon::Search,
                    theme::TEXT_TERTIARY,
                );
                let before = palette.query.clone();
                let field = ui.add(
                    egui::TextEdit::singleline(&mut palette.query)
                        .hint_text("Run a command, create, select, open...")
                        .font(FontId::proportional(15.0))
                        .frame(egui::Frame::NONE)
                        .desired_width(ui.available_width() - 44.0),
                );
                if palette.focus || !field.has_focus() {
                    field.request_focus();
                    palette.focus = false;
                }
                if palette.query != before {
                    palette.selected = 0;
                }
                key_hint(ui, "Esc");
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                for option in Scope::ORDER {
                    if widgets::chip(ui, palette.scope == option, option.label()).clicked() {
                        palette.scope = option;
                        palette.selected = 0;
                    }
                }
            });
            ui.add_space(4.0);
            ui.painter().hline(
                ui.max_rect().x_range(),
                ui.cursor().top(),
                egui::Stroke::new(1.0, theme::LINE_SOFT),
            );
            ui.add_space(4.0);

            egui::ScrollArea::vertical()
                .max_height(420.0)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    let mut index = 0;
                    for (name, rows) in &groups {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(name.to_uppercase())
                                .monospace()
                                .size(9.5)
                                .color(theme::TEXT_TERTIARY),
                        );
                        for row in rows {
                            let selected = index == palette.selected;
                            let response = draw_row(ui, row, selected);
                            if selected && palette.follow {
                                response.scroll_to_me(None);
                            }
                            if response.clicked() || (selected && enter) {
                                chosen = Some(row.action.clone());
                            }
                            index += 1;
                        }
                    }
                    if count == 0 {
                        ui.add_space(10.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new("Nothing matches. Tab changes what is searched.")
                                    .color(theme::TEXT_TERTIARY),
                            );
                        });
                        ui.add_space(10.0);
                    }
                });
            palette.follow = false;

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                for (key, what) in [("Up Down", "move"), ("Enter", "run"), ("Tab", "scope")] {
                    key_hint(ui, key);
                    ui.label(RichText::new(what).size(11.0).color(theme::TEXT_TERTIARY));
                    ui.add_space(8.0);
                }
            });
        });

    if chosen.is_some() || modal.should_close() {
        *slot = None;
    }
    chosen
}

fn key_hint(ui: &mut egui::Ui, key: &str) {
    let galley = ui.painter().layout_no_wrap(
        key.to_owned(),
        FontId::monospace(10.0),
        theme::TEXT_SECONDARY,
    );
    let (rect, _) = ui.allocate_exact_size(galley.size() + egui::vec2(10.0, 4.0), Sense::hover());
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(3),
        egui::Stroke::new(1.0, theme::LINE),
        egui::StrokeKind::Inside,
    );
    ui.painter().galley(
        rect.center() - galley.size() * 0.5,
        galley,
        theme::TEXT_SECONDARY,
    );
}

fn draw_row(ui: &mut egui::Ui, row: &Row, selected: bool) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), Sense::click());
    let radius = CornerRadius::same(6);
    if selected {
        ui.painter().rect_filled(rect, radius, theme::ACCENT_TINT);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, radius, theme::HOVER);
    }
    let painter = ui.painter().with_clip_rect(rect);
    let tile = Rect::from_center_size(
        egui::pos2(rect.left() + 18.0, rect.center().y),
        Vec2::splat(24.0),
    );
    painter.rect_filled(tile, CornerRadius::same(5), theme::RAISED);
    icons::paint(
        &painter,
        Rect::from_center_size(tile.center(), Vec2::splat(14.0)),
        row.icon,
        row.tint,
    );
    let title = painter.text(
        egui::pos2(rect.left() + 38.0, rect.center().y),
        Align2::LEFT_CENTER,
        &row.title,
        FontId::proportional(13.0),
        if selected {
            theme::TEXT
        } else {
            Color32::from_rgb(0xD9, 0xD1, 0xC3)
        },
    );
    if !row.detail.is_empty() {
        painter.text(
            egui::pos2(title.right() + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
            &row.detail,
            FontId::proportional(11.5),
            theme::TEXT_TERTIARY,
        );
    }
    if !row.hint.is_empty() {
        painter.text(
            egui::pos2(rect.right() - 10.0, rect.center().y),
            Align2::RIGHT_CENTER,
            &row.hint,
            FontId::monospace(10.0),
            theme::TEXT_TERTIARY,
        );
    }
    response
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_mac_leaves_cmd_h_to_the_system() {
        assert_eq!(
            names_on(Command::ShowAll, false),
            Some(("Show All", "Ctrl+H"))
        );
        assert_eq!(
            names_on(Command::ShowAll, true),
            Some(("Show All", "Alt+H"))
        );
        // No Mac default takes a key another command already has, nor a key macOS keeps:
        // Cmd+H, Cmd+Option+H, Cmd+M, Cmd+Q.
        let reserved = ["Ctrl+H", "Ctrl+Alt+H", "Ctrl+M", "Ctrl+Q"];
        let mut seen = std::collections::BTreeSet::new();
        for &(command, ..) in COMMANDS.iter() {
            let (_, key) = names_on(command, true).unwrap();
            assert!(
                !reserved.contains(&key),
                "{command:?} takes {key}, which macOS keeps"
            );
            assert!(key.is_empty() || seen.insert(key), "{key} is given twice");
        }
    }

    use super::*;

    #[test]
    fn a_run_of_the_query_beats_its_letters_scattered() {
        let run = score("point", "Point Light").unwrap();
        let scattered = score("point", "Pickup on the intersection").unwrap();
        assert!(run > scattered);
        assert!(
            score("pl", "Point Light").is_some(),
            "initials match loosely"
        );
        assert!(score("xyz", "Point Light").is_none());
    }

    #[test]
    fn a_match_at_the_start_of_a_word_beats_one_inside_it() {
        assert!(score("light", "Point Light") > score("light", "Highlighter"));
    }

    #[test]
    fn every_command_has_a_row() {
        let mut seen = Vec::new();
        for (command, label, _, _) in COMMANDS {
            assert!(!label.is_empty());
            assert!(!seen.contains(&command), "{command:?} is listed twice");
            seen.push(command);
        }
    }
}
