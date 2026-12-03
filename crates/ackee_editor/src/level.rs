//! Level-editing commands shared by the menu bar, the hierarchy's and the scene view's
//! context menus and the keyboard: the entity clipboard, selecting by rule, hiding and
//! locking, snapping to the floor, and the snap sizes the transform tools use.

use ackee_editor_core::{Editor, Matching};
use ackee_engine::core::math::Vec3;

use std::collections::BTreeMap;

use crate::app::UiState;
use crate::palette::Command;

/// Where the gizmo sits, and so what the selection turns and scales around.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PivotMode {
    /// The primary entity's origin.
    #[default]
    Primary,
    /// The middle of the selection's bounds.
    Center,
    /// The middle of the bottom of the selection's bounds.
    Bottom,
}

impl PivotMode {
    pub const ALL: [Self; 3] = [Self::Primary, Self::Center, Self::Bottom];

    pub fn label(self) -> &'static str {
        match self {
            Self::Primary => "Pivot: Primary Entity",
            Self::Center => "Pivot: Selection Center",
            Self::Bottom => "Pivot: Selection Bottom",
        }
    }
}

/// The point the gizmo sits on: a pivot set with "Set Pivot Here" while the selection is the
/// one it was set for, or else what the pivot mode says.
pub fn pivot_point(editor: &mut Editor, state: &UiState) -> Option<Vec3> {
    let selected = editor.selected();
    if let Some((for_selection, point)) = &state.pivot_here
        && *for_selection == selected
    {
        return Some(*point);
    }
    let primary = editor.world_transform(editor.selection()?)?.translation;
    match state.pivot {
        PivotMode::Primary => Some(primary),
        PivotMode::Center => editor.selection_bounds().map(|b| b.center()),
        PivotMode::Bottom => editor
            .selection_bounds()
            .map(|b| Vec3::new(b.center().x, b.min.y, b.center().z)),
    }
    .or(Some(primary))
}

/// How far the transform tools step while snapping.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SnapSettings {
    /// Metres.
    pub translate: f32,
    /// Degrees.
    pub rotate: f32,
    /// Scale factor steps.
    pub scale: f32,
}

impl Default for SnapSettings {
    fn default() -> Self {
        Self {
            translate: 0.5,
            rotate: 15.0,
            scale: 0.1,
        }
    }
}

impl SnapSettings {
    pub const TRANSLATE_STEPS: [f32; 9] = [0.01, 0.05, 0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0];
    pub const ROTATE_STEPS: [f32; 8] = [1.0, 5.0, 10.0, 15.0, 22.5, 30.0, 45.0, 90.0];
    pub const SCALE_STEPS: [f32; 6] = [0.01, 0.05, 0.1, 0.25, 0.5, 1.0];
}

/// Snap sizes kept under a name (Phase 78d): the built-in ones and those saved from the
/// toolbar, which the preferences keep.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SnapPreset {
    pub name: String,
    pub snap: SnapSettings,
}

/// The presets every project has: a blockout grid, architecture, props, and fine work.
pub fn builtin_snap_presets() -> Vec<SnapPreset> {
    let preset = |name: &str, translate, rotate, scale| SnapPreset {
        name: name.to_owned(),
        snap: SnapSettings {
            translate,
            rotate,
            scale,
        },
    };
    vec![
        preset("Blockout (1 m, 15°)", 1.0, 15.0, 0.25),
        preset("Architecture (0.25 m, 90°)", 0.25, 90.0, 0.25),
        preset("Props (0.1 m, 5°)", 0.1, 5.0, 0.1),
        preset("Fine (0.01 m, 1°)", 0.01, 1.0, 0.01),
    ]
}

/// The toolbar's preset menu: picking one sets every snap size (and turns snapping on);
/// "Save Current" keeps the sizes now in use under a name.
pub fn snap_presets(ui: &mut egui::Ui, state: &mut UiState) {
    ui.menu_button("Presets", |ui| {
        let mut all = builtin_snap_presets();
        all.extend(state.prefs.snap_presets.iter().cloned());
        for preset in &all {
            if ui
                .radio(state.snap == preset.snap, preset.name.as_str())
                .clicked()
            {
                state.snap = preset.snap;
                state.snapping = true;
                ui.close();
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut state.level_design.preset_name)
                    .hint_text("name")
                    .desired_width(100.0),
            );
            let name = state.level_design.preset_name.trim().to_owned();
            if ui
                .add_enabled(!name.is_empty(), egui::Button::new("Save Current"))
                .clicked()
            {
                state.prefs.snap_presets.retain(|p| p.name != name);
                state.prefs.snap_presets.push(SnapPreset {
                    name,
                    snap: state.snap,
                });
                state.level_design.preset_name.clear();
            }
        });
        if !state.prefs.snap_presets.is_empty() && ui.button("Forget Saved Presets").clicked() {
            state.prefs.snap_presets.clear();
        }
    })
    .response
    .on_hover_text("Snap presets: every snap size at once");
}

/// A metre or scale step as the controls show it: "0.25", "1", "10".
fn step_label(step: f32) -> String {
    let text = format!("{step:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The toolbar's snap sizes: one drop-down for each tool.
pub fn snap_sizes(ui: &mut egui::Ui, snap: &mut SnapSettings) {
    let pick = |ui: &mut egui::Ui, id: &str, value: &mut f32, steps: &[f32], unit: &str| {
        egui::ComboBox::from_id_salt(id)
            .width(58.0)
            .selected_text(format!("{}{unit}", step_label(*value)))
            .show_ui(ui, |ui| {
                for &step in steps {
                    ui.selectable_value(value, step, format!("{}{unit}", step_label(step)));
                }
            })
            .response
    };
    pick(
        ui,
        "snap_translate",
        &mut snap.translate,
        &SnapSettings::TRANSLATE_STEPS,
        " m",
    )
    .on_hover_text("How far Move steps while snapping");
    pick(
        ui,
        "snap_rotate",
        &mut snap.rotate,
        &SnapSettings::ROTATE_STEPS,
        "°",
    )
    .on_hover_text("How far Rotate steps while snapping");
    pick(
        ui,
        "snap_scale",
        &mut snap.scale,
        &SnapSettings::SCALE_STEPS,
        "",
    )
    .on_hover_text("How far Scale steps while snapping");
}

// ----- Clipboard ---------------------------------------------------------------------------

/// Copies the selection to the system clipboard (and the editor's own, for the menus).
pub fn copy(editor: &Editor, state: &mut UiState) {
    match editor.copy_selection() {
        Ok(Some(text)) => {
            state.to_system_clipboard = Some(text.clone());
            let count = editor.selected().len();
            state.clipboard = Some(text);
            state.notify(format!(
                "Copied {count} entit{}",
                if count == 1 { "y" } else { "ies" }
            ));
        }
        Ok(None) => {}
        Err(error) => state.error(error),
    }
}

/// Copies the selection and deletes it.
pub fn cut(editor: &mut Editor, state: &mut UiState) {
    match editor.cut_selection() {
        Ok(Some(text)) => {
            state.to_system_clipboard = Some(text.clone());
            state.clipboard = Some(text);
        }
        Ok(None) => {}
        Err(error) => state.error(error),
    }
}

/// Pastes `text` (the system clipboard's, from a paste event), or else the editor's own
/// clipboard, at `at` or where the entities were copied from.
pub fn paste(editor: &mut Editor, state: &mut UiState, text: Option<String>, at: Option<Vec3>) {
    let text = text
        .filter(|t| Editor::is_entity_clipboard(t))
        .or_else(|| state.clipboard.clone());
    let Some(text) = text else {
        state.notify(crate::keymap::platform_text(
            "Nothing to paste: copy entities first (Ctrl+C)",
        ));
        return;
    };
    let result = editor.paste(&text, at);
    state.report(result);
}

/// Whether the editor's own clipboard holds entities to paste.
pub fn can_paste(state: &UiState) -> bool {
    state.clipboard.is_some()
}

// ----- Menus -------------------------------------------------------------------------------

fn item(ui: &mut egui::Ui, enabled: bool, label: &str, shortcut: &str) -> bool {
    let button = egui::Button::new(label).shortcut_text(shortcut);
    let clicked = ui.add_enabled(enabled, button).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// Cut, Copy, Paste and Paste Here (with a point to paste at).
pub fn clipboard_items(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    here: Option<Vec3>,
) {
    let keys = state.prefs.keys.clone();
    let key = |command| crate::keymap::shown(&keys, command);
    let editing = editor.is_editing();
    let selected = editor.selection().is_some();
    if item(ui, editing && selected, "Cut", &key(Command::Cut)) {
        cut(editor, state);
    }
    if item(ui, editing && selected, "Copy", &key(Command::Copy)) {
        copy(editor, state);
    }
    if item(
        ui,
        editing && can_paste(state),
        "Paste",
        &key(Command::Paste),
    ) {
        paste(editor, state, None, None);
    }
    if let Some(here) = here
        && item(ui, editing && can_paste(state), "Paste Here", "")
    {
        paste(editor, state, None, Some(here));
    }
}

/// The Select menu: everything, nothing, the inverse, children and parents, and entities
/// like the selected one.
pub fn select_menu(ui: &mut egui::Ui, editor: &mut Editor, keys: &BTreeMap<String, String>) {
    let key = |command| crate::keymap::shown(keys, command);
    let selected = editor.selection().is_some();
    if item(ui, true, "Select All", &key(Command::SelectAll)) {
        editor.select_all();
    }
    if item(ui, selected, "Deselect All", "Esc") {
        editor.select(None);
    }
    if item(ui, true, "Invert Selection", &key(Command::InvertSelection)) {
        editor.invert_selection();
    }
    ui.separator();
    if item(ui, selected, "Select Children", "") {
        editor.select_children(false);
    }
    if item(ui, selected, "Select All Descendants", "") {
        editor.select_children(true);
    }
    if item(ui, selected, "Select Parent", "") {
        editor.select_parents();
    }
    ui.separator();
    ui.add_enabled_ui(selected, |ui| {
        ui.menu_button("Select Matching", |ui| {
            for rule in Matching::ALL {
                if item(ui, true, rule.label(), "") {
                    editor.select_matching(rule);
                }
            }
        });
    });
}

/// Hiding, isolating, locking and snapping the selection to the floor.
pub fn entity_menu(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let keys = state.prefs.keys.clone();
    let key = |command| crate::keymap::shown(&keys, command);
    let selected = editor.selection().is_some();
    let editing = editor.is_editing();
    if item(ui, editing && selected, "Group", &key(Command::Group)) {
        group(editor, state);
    }
    if item(ui, editing && selected, "Ungroup", &key(Command::Ungroup)) {
        ungroup(editor, state);
    }
    ui.menu_button("Pivot", |ui| {
        for mode in PivotMode::ALL {
            if ui
                .radio(
                    state.pivot == mode && state.pivot_here.is_none(),
                    mode.label(),
                )
                .clicked()
            {
                state.pivot = mode;
                state.pivot_here = None;
                ui.close();
            }
        }
        if item(ui, state.pivot_here.is_some(), "Reset Pivot", "") {
            state.pivot_here = None;
        }
    });
    level_design_menu(ui, editor, state);
    ui.separator();
    if item(ui, selected, "Hide Selected", &key(Command::HideSelection)) {
        editor.hide_selection();
    }
    if item(
        ui,
        selected,
        "Show Only Selected",
        &key(Command::IsolateSelection),
    ) {
        editor.isolate_selection();
    }
    let hidden = editor.hidden_count();
    if item(
        ui,
        hidden > 0,
        &if hidden > 0 {
            format!("Show All ({hidden} hidden)")
        } else {
            "Show All".to_owned()
        },
        &key(Command::ShowAll),
    ) {
        editor.show_all();
    }
    ui.separator();
    let locked = editor
        .selection()
        .is_some_and(|e| editor.is_locked_itself(e));
    if item(
        ui,
        selected,
        if locked {
            "Unlock Selected"
        } else {
            "Lock Selected"
        },
        &key(Command::ToggleLock),
    ) {
        editor.toggle_lock_selection();
    }
    if item(ui, true, "Unlock All", "") {
        editor.unlock_all();
    }
    ui.separator();
    if item(
        ui,
        editing && selected,
        "Snap to Floor",
        &key(Command::SnapToFloor),
    ) {
        snap_to_floor(editor, state);
    }
    if item(
        ui,
        selected,
        "Frame Selection",
        &key(Command::FrameSelection),
    ) {
        editor.frame_selection();
    }
    if item(ui, true, "Frame All", &key(Command::FrameAll)) {
        editor.frame_all();
    }
}

/// Puts the selection in a new group.
pub fn group(editor: &mut Editor, state: &mut UiState) {
    match editor.group_selection() {
        Ok(Some(_)) => state.notify("Grouped: the group moves them together"),
        Ok(None) => {}
        Err(error) => state.error(error),
    }
}

/// Takes the selected groups apart.
pub fn ungroup(editor: &mut Editor, state: &mut UiState) {
    match editor.ungroup_selection() {
        Ok(freed) if freed.is_empty() => state.notify("Select a group (an entity with children)"),
        Ok(_) => {}
        Err(error) => state.error(error),
    }
}

/// Drops the selection onto what is below it, saying when nothing is.
pub fn snap_to_floor(editor: &mut Editor, state: &mut UiState) {
    match editor.snap_selection_to_floor() {
        Ok(0) => state.notify("Nothing below the selection to snap to"),
        Ok(_) => {}
        Err(error) => state.error(error),
    }
}

/// The Level Design panel's commands that act on the selection (Phase 78), for the context
/// menus.
fn level_design_menu(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let editing = editor.is_editing();
    let primary = editor.selection();
    let blockout = primary.is_some_and(|e| editor.blockout(e).is_some());
    ui.menu_button("Level Design", |ui| {
        if item(ui, editing && blockout, "Cut Doorway", "")
            && let Some(entity) = primary
        {
            let result = editor.cut_doorway(entity);
            state.report(result);
        }
        if item(
            ui,
            editing && blockout && editor.selected().len() > 1,
            "Subtract from Last Selected",
            "",
        ) {
            let result = editor.subtract_selection();
            state.report(result);
        }
        if item(
            ui,
            editing && primary.is_some(),
            "Make Prefab from Selection",
            "",
        ) && let Some(entity) = primary
        {
            let path = editor.prefab_path_for(entity);
            let result = editor.replace_selection_with_new_prefab(&path);
            if state.report(result).is_some() {
                state.notify(format!("Made `{}`", path.display()));
            }
        }
        if item(ui, editing && primary.is_some(), "Apply All to Prefab", "")
            && let Some(entity) = primary
        {
            let result = editor.apply_all_overrides(entity);
            state.report(result);
        }
    });
}
