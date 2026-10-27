//! Gameplay frameworks in the editor (Phase 54): the tags, attributes and smart-object
//! sections in the inspector, and data tables edited as a grid with CSV in and out.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_engine::gameplay::rules::attributes::AttributeDesc;
use ackee_engine::gameplay::rules::smart_objects::{SlotDesc, SmartObjectDesc};
use ackee_engine::gameplay::rules::tables::{Cell, ColumnType, DataTable};
use ackee_engine::gameplay::rules::tags::{TAGS_FILE, TagRegistry, is_valid};
use egui::{Color32, Ui};

/// The project's declared tags, for the inspector's suggestions and warnings. `None` when the
/// project has no `tags.ron`.
pub fn project_tags(root: &Path) -> Option<TagRegistry> {
    let text = std::fs::read_to_string(root.join(TAGS_FILE)).ok()?;
    TagRegistry::parse(&text).ok()
}

/// A list of tags: each editable, removable, and marked when it is not a tag or the project
/// does not declare it.
pub fn tag_list_ui(ui: &mut Ui, id: &str, tags: &mut Vec<String>, registry: Option<&TagRegistry>) {
    let mut remove = None;
    for (i, tag) in tags.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(tag)
                    .desired_width(180.0)
                    .id_salt((id, i)),
            );
            if !is_valid(tag) {
                ui.colored_label(Color32::from_rgb(230, 90, 80), "not a tag")
                    .on_hover_text("Dotted names of letters, digits and _: `Status.Burning`.");
            } else if registry.is_some_and(|r| !r.contains(tag)) {
                ui.colored_label(Color32::from_rgb(230, 180, 60), "undeclared")
                    .on_hover_text("tags.ron does not declare it.");
            } else if let Some(description) = registry.and_then(|r| r.description(tag)) {
                ui.weak(description);
            }
            if ui.small_button("✕").on_hover_text("Remove").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        tags.remove(i);
    }
    ui.horizontal(|ui| {
        if ui.button("Add tag").clicked() {
            tags.push(String::new());
        }
        if let Some(registry) = registry {
            egui::ComboBox::from_id_salt((id, "declared"))
                .selected_text("Declared…")
                .show_ui(ui, |ui| {
                    for tag in registry.tags() {
                        if !tags.iter().any(|t| t == tag)
                            && ui.selectable_label(false, tag).clicked()
                        {
                            tags.push(tag.to_owned());
                        }
                    }
                });
        }
    });
}

/// The `tags` section.
pub fn tags_ui(ui: &mut Ui, tags: &mut Vec<String>, root: &Path) {
    let registry = project_tags(root);
    tag_list_ui(ui, "entity tags", tags, registry.as_ref());
}

/// The `attributes` section: one row an attribute, its base and bounds.
pub fn attributes_ui(ui: &mut Ui, attributes: &mut BTreeMap<String, AttributeDesc>) {
    let mut remove = None;
    let mut rename = None;
    egui::Grid::new("attributes")
        .num_columns(5)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            ui.strong("Attribute");
            ui.strong("Base");
            ui.strong("Min");
            ui.strong("Max");
            ui.end_row();
            for (name, desc) in attributes.iter_mut() {
                let mut edited = name.clone();
                if ui
                    .add(egui::TextEdit::singleline(&mut edited).desired_width(110.0))
                    .lost_focus()
                    && edited != *name
                    && !edited.is_empty()
                {
                    rename = Some((name.clone(), edited));
                }
                ui.add(
                    egui::DragValue::new(&mut desc.base)
                        .speed(0.5)
                        .max_decimals(2),
                );
                bound(ui, &mut desc.min, f32::MIN);
                bound(ui, &mut desc.max, f32::MAX);
                if ui.small_button("✕").clicked() {
                    remove = Some(name.clone());
                }
                ui.end_row();
            }
        });
    if let Some(name) = remove {
        attributes.remove(&name);
    }
    if let Some((from, to)) = rename
        && !attributes.contains_key(&to)
        && let Some(desc) = attributes.remove(&from)
    {
        attributes.insert(to, desc);
    }
    if ui.button("Add attribute").clicked() {
        let mut n = attributes.len() + 1;
        while attributes.contains_key(&format!("attribute{n}")) {
            n += 1;
        }
        attributes.insert(format!("attribute{n}"), AttributeDesc::default());
    }
}

/// A bound that is unbounded until it is set.
fn bound(ui: &mut Ui, value: &mut f32, unbounded: f32) {
    let mut on = *value != unbounded;
    ui.horizontal(|ui| {
        if ui.checkbox(&mut on, "").changed() {
            *value = if on { 0.0 } else { unbounded };
        }
        if on {
            ui.add(egui::DragValue::new(value).speed(0.5).max_decimals(2));
        } else {
            ui.weak("none");
        }
    });
}

/// The `state_machine` section (Phase 87a): the `*.states.ron` it runs and whether it runs
/// from the start.
pub fn state_machine_ui(ui: &mut Ui, section: &mut ackee_engine::scene::ai::StateMachineDesc) {
    ui.horizontal(|ui| {
        ui.label("Machine");
        ui.add(egui::TextEdit::singleline(&mut section.machine).hint_text("ai/guard.states.ron"));
    });
    ui.checkbox(&mut section.running, "Running from the start");
}

/// The `abilities` section (Phase 87b): the `*.ability.ron` files granted, one a line.
pub fn abilities_ui(ui: &mut Ui, abilities: &mut Vec<String>) {
    let mut text = abilities.join("\n");
    if ui
        .add(
            egui::TextEdit::multiline(&mut text)
                .desired_rows(2)
                .hint_text("abilities/dash.ability.ron"),
        )
        .changed()
    {
        *abilities = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect();
    }
}

/// The `camera_rig` section (Phase 87c): a rig file or a rig written as RON, and the scene id
/// of what it follows (none follows player 0's pawn).
pub fn camera_rig_ui(ui: &mut Ui, section: &mut ackee_engine::scene::gameplay::CameraRigDesc) {
    let mut asset = section.asset.clone().unwrap_or_default();
    ui.horizontal(|ui| {
        ui.label("Rig file");
        if ui
            .add(egui::TextEdit::singleline(&mut asset).hint_text("cameras/third.camera.ron"))
            .changed()
        {
            section.asset = (!asset.trim().is_empty()).then(|| asset.trim().to_owned());
        }
    });
    let mut follows = section.target.is_some();
    ui.horizontal(|ui| {
        ui.checkbox(&mut follows, "Follows the entity with id");
        let mut id = section.target.unwrap_or(0);
        ui.add_enabled(follows, egui::DragValue::new(&mut id));
        section.target = follows.then_some(id);
    });
    let id = ui.make_persistent_id("camera rig text");
    let mut text: String = ui.data_mut(|d| d.get_temp(id)).unwrap_or_else(|| {
        section
            .rig
            .as_ref()
            .and_then(|rig| ron::to_string(rig).ok())
            .unwrap_or_default()
    });
    ui.label("Rig (RON)");
    let response = ui.add(
        egui::TextEdit::multiline(&mut text)
            .code_editor()
            .desired_rows(3)
            .hint_text("(mode: SpringArm(length: 4.0), fov: 70.0)"),
    );
    if response.changed() {
        if text.trim().is_empty() {
            section.rig = None;
        } else if let Ok(rig) = ackee_engine::gameplay_cameras::cameras::RigDesc::parse(&text) {
            section.rig = Some(rig);
        }
    }
    ui.data_mut(|d| d.insert_temp(id, text));
}

/// The `cine_camera` section (Phase 81b): a rail's points, a crane, the look-at and focus
/// targets by path, and the keyable numbers' starting values. A shake is written as RON.
pub fn cine_camera_ui(ui: &mut Ui, rig: &mut ackee_engine::cine_cameras::cine::CineRigDesc) {
    use ackee_engine::cine_cameras::cine::{CraneDesc, FocusDesc, LookAtDesc, RailDesc};
    let mut on_rail = rig.rail.is_some();
    ui.checkbox(&mut on_rail, "On a rail");
    match (on_rail, rig.rail.is_some()) {
        (true, false) => {
            rig.rail = Some(RailDesc {
                points: vec![[0.0, 1.6, 4.0], [4.0, 1.6, 0.0]],
                closed: false,
            })
        }
        (false, true) => rig.rail = None,
        _ => {}
    }
    if let Some(rail) = &mut rig.rail {
        let mut remove = None;
        for (i, point) in rail.points.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!("Point {i}"));
                for v in point.iter_mut() {
                    ui.add(egui::DragValue::new(v).speed(0.05));
                }
                if ui.small_button("x").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove.filter(|_| rail.points.len() > 2) {
            rail.points.remove(i);
        }
        ui.horizontal(|ui| {
            if ui.button("Add point").clicked() {
                let last = rail.points.last().copied().unwrap_or([0.0; 3]);
                rail.points.push([last[0] + 1.0, last[1], last[2]]);
            }
            ui.checkbox(&mut rail.closed, "Closed");
        });
        ui.add(egui::Slider::new(&mut rig.rail_position, 0.0..=1.0).text("Rail position"));
    }
    let mut on_crane = rig.crane.is_some();
    ui.checkbox(&mut on_crane, "On a crane");
    match (on_crane, rig.crane.is_some()) {
        (true, false) => {
            rig.crane = Some(CraneDesc {
                base: [0.0; 3],
                height: 1.5,
                arm: 3.0,
                yaw: 0.0,
                lift: 0.0,
            })
        }
        (false, true) => rig.crane = None,
        _ => {}
    }
    if let Some(crane) = &mut rig.crane {
        ui.horizontal(|ui| {
            ui.label("Base");
            for v in crane.base.iter_mut() {
                ui.add(egui::DragValue::new(v).speed(0.05));
            }
        });
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut crane.height)
                    .speed(0.05)
                    .prefix("height "),
            );
            ui.add(
                egui::DragValue::new(&mut crane.arm)
                    .speed(0.05)
                    .range(0.0..=100.0)
                    .prefix("arm "),
            );
            ui.add(
                egui::DragValue::new(&mut crane.yaw)
                    .speed(0.5)
                    .prefix("yaw "),
            );
            ui.add(
                egui::DragValue::new(&mut crane.lift)
                    .speed(0.5)
                    .range(-90.0..=90.0)
                    .prefix("lift "),
            );
        });
    }
    let target = |ui: &mut Ui, label: &str, path: &mut String, lag: &mut f32| {
        ui.horizontal(|ui| {
            ui.label(label);
            ui.add(
                egui::TextEdit::singleline(path)
                    .hint_text("Hero/Head")
                    .desired_width(140.0),
            );
            ui.add(
                egui::DragValue::new(lag)
                    .speed(0.01)
                    .range(0.0..=5.0)
                    .prefix("lag ")
                    .suffix(" s"),
            );
        });
    };
    let mut looks = rig.look_at.is_some();
    ui.checkbox(&mut looks, "Looks at a target");
    match (looks, rig.look_at.is_some()) {
        (true, false) => rig.look_at = Some(LookAtDesc::default()),
        (false, true) => rig.look_at = None,
        _ => {}
    }
    if let Some(look) = &mut rig.look_at {
        target(ui, "Look at", &mut look.target, &mut look.lag);
    }
    let mut focuses = rig.focus.is_some();
    ui.checkbox(
        &mut focuses,
        "Focus follows a target (needs a physical camera)",
    );
    match (focuses, rig.focus.is_some()) {
        (true, false) => rig.focus = Some(FocusDesc::default()),
        (false, true) => rig.focus = None,
        _ => {}
    }
    if let Some(focus) = &mut rig.focus {
        target(ui, "Focus on", &mut focus.target, &mut focus.lag);
        ui.add(
            egui::DragValue::new(&mut focus.offset)
                .speed(0.05)
                .prefix("offset ")
                .suffix(" m"),
        );
    }
    let id = ui.make_persistent_id("cine shake text");
    let mut text: String = ui.data_mut(|d| d.get_temp(id)).unwrap_or_else(|| {
        rig.shake
            .as_ref()
            .and_then(|shake| ron::to_string(shake).ok())
            .unwrap_or_default()
    });
    ui.label("Handheld shake (RON)");
    let response = ui.add(
        egui::TextEdit::multiline(&mut text)
            .code_editor()
            .desired_rows(2)
            .hint_text("(duration: 0.0, frequency: 2.0, rotation: (0.4, 0.6, 0.2))"),
    );
    if response.changed() {
        if text.trim().is_empty() {
            rig.shake = None;
        } else if let Ok(shake) = ron::from_str(&text) {
            rig.shake = Some(shake);
        }
    }
    ui.data_mut(|d| d.insert_temp(id, text));
    ui.add(egui::Slider::new(&mut rig.shake_scale, 0.0..=4.0).text("Shake"));
}

/// The `pawn` section (Phase 87d): the player who possesses the entity as the scene comes in.
pub fn pawn_ui(ui: &mut Ui, section: &mut ackee_engine::scene::gameplay::PawnDesc) {
    ui.horizontal(|ui| {
        ui.label("Player");
        ui.add(egui::DragValue::new(&mut section.player).range(0..=15));
    });
}

/// The `smart_object` section: the object's tags and its slots.
pub fn smart_object_ui(ui: &mut Ui, object: &mut SmartObjectDesc, root: &Path) {
    let registry = project_tags(root);
    ui.label("Object tags");
    tag_list_ui(ui, "object tags", &mut object.tags, registry.as_ref());
    ui.separator();
    let mut remove = None;
    for (i, slot) in object.slots.iter_mut().enumerate() {
        egui::CollapsingHeader::new(format!("Slot {i}: {}", slot.name))
            .id_salt(("slot", i))
            .default_open(true)
            .show(ui, |ui| {
                slot_ui(ui, i, slot, registry.as_ref());
                if ui.button("Remove slot").clicked() {
                    remove = Some(i);
                }
            });
    }
    if let Some(i) = remove {
        object.slots.remove(i);
    }
    if ui.button("Add slot").clicked() {
        object.slots.push(SlotDesc::default());
    }
}

fn slot_ui(ui: &mut Ui, i: usize, slot: &mut SlotDesc, registry: Option<&TagRegistry>) {
    egui::Grid::new(("slot grid", i))
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            ui.label("Name");
            ui.text_edit_singleline(&mut slot.name);
            ui.end_row();
            ui.label("Offset");
            ui.horizontal(|ui| {
                for v in &mut slot.offset {
                    ui.add(egui::DragValue::new(v).speed(0.01).max_decimals(2));
                }
            });
            ui.end_row();
            ui.label("Facing (°)");
            ui.add(
                egui::DragValue::new(&mut slot.yaw)
                    .speed(1.0)
                    .range(-180.0..=180.0),
            );
            ui.end_row();
            optional_text(ui, "Animation", &mut slot.animation);
            optional_text(ui, "Task", &mut slot.task);
        });
    ui.label("Slot tags");
    tag_list_ui(ui, &format!("slot tags {i}"), &mut slot.tags, registry);
}

fn optional_text(ui: &mut Ui, label: &str, value: &mut Option<String>) {
    ui.label(label);
    let mut text = value.clone().unwrap_or_default();
    if ui.text_edit_singleline(&mut text).changed() {
        *value = (!text.is_empty()).then_some(text);
    }
    ui.end_row();
}

// ----- Data tables -----------------------------------------------------------------------------

/// What the table editor keeps between frames: the table being edited, where it lives, and
/// what the last check or CSV round said.
#[derive(Debug, Default)]
pub struct TableEditor {
    pub path: Option<std::path::PathBuf>,
    pub table: DataTable,
    pub message: Option<Result<String, String>>,
    pub dirty: bool,
}

impl TableEditor {
    /// Opens `path`, a `*.table.ron`.
    pub fn open(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let table = DataTable::parse(&text)?;
        Ok(Self {
            path: Some(path.to_owned()),
            table,
            message: None,
            dirty: false,
        })
    }

    /// Writes the table back, if it checks.
    pub fn save(&mut self) {
        let Some(path) = &self.path else {
            return;
        };
        self.message = Some(
            self.table
                .validate()
                .and_then(|()| std::fs::write(path, self.table.to_ron()).map_err(|e| e.to_string()))
                .map(|()| format!("Saved {}", path.display())),
        );
        if matches!(self.message, Some(Ok(_))) {
            self.dirty = false;
        }
    }

    /// Writes the table as CSV beside it.
    pub fn export_csv(&mut self) {
        let Some(path) = &self.path else {
            return;
        };
        let csv = path.with_extension("").with_extension("csv");
        self.message = Some(
            std::fs::write(&csv, self.table.to_csv())
                .map(|()| format!("Exported {}", csv.display()))
                .map_err(|e| e.to_string()),
        );
    }

    /// Reads the CSV beside the table into it, keeping the columns.
    pub fn import_csv(&mut self) {
        let Some(path) = &self.path else {
            return;
        };
        let csv = path.with_extension("").with_extension("csv");
        let read = std::fs::read_to_string(&csv)
            .map_err(|e| format!("{}: {e}", csv.display()))
            .and_then(|text| DataTable::from_csv(&text, &self.table.columns));
        self.message = Some(match read {
            Ok(mut table) => {
                table.row_type = self.table.row_type.take();
                self.table = table;
                self.dirty = true;
                Ok(format!("Imported {}", csv.display()))
            }
            Err(error) => Err(error),
        });
    }
}

/// The table as a grid: a column a column, a row a row, each cell edited as its type.
pub fn table_ui(ui: &mut Ui, editor: &mut TableEditor) {
    ui.horizontal(|ui| {
        if let Some(path) = &editor.path {
            ui.strong(
                path.file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
            );
        }
        if ui
            .add_enabled(editor.dirty, egui::Button::new("Save"))
            .clicked()
        {
            editor.save();
        }
        if ui.button("Export CSV").clicked() {
            editor.export_csv();
        }
        if ui.button("Import CSV").clicked() {
            editor.import_csv();
        }
        if ui.button("Add row").clicked() {
            let cells = editor
                .table
                .columns
                .iter()
                .map(|c| default_cell(c.ty))
                .collect();
            let mut n = editor.table.rows.len() + 1;
            while editor.table.row(&format!("row{n}")).is_some() {
                n += 1;
            }
            editor.table.rows.push((format!("row{n}"), cells));
            editor.dirty = true;
        }
    });
    match &editor.message {
        Some(Ok(message)) => {
            ui.weak(message);
        }
        Some(Err(error)) => {
            ui.colored_label(Color32::from_rgb(230, 90, 80), error);
        }
        None => {}
    }
    let mut remove = None;
    egui::ScrollArea::both().show(ui, |ui| {
        egui::Grid::new("data table")
            .striped(true)
            .num_columns(editor.table.columns.len() + 2)
            .show(ui, |ui| {
                ui.strong("key");
                for column in &editor.table.columns {
                    ui.strong(format!("{} ({:?})", column.name, column.ty));
                }
                ui.end_row();
                let columns = editor.table.columns.clone();
                for (r, (key, cells)) in editor.table.rows.iter_mut().enumerate() {
                    if ui
                        .add(egui::TextEdit::singleline(key).desired_width(90.0))
                        .changed()
                    {
                        editor.dirty = true;
                    }
                    for (cell, column) in cells.iter_mut().zip(&columns) {
                        if cell_ui(ui, cell, column.ty) {
                            editor.dirty = true;
                        }
                    }
                    if ui.small_button("✕").clicked() {
                        remove = Some(r);
                    }
                    ui.end_row();
                }
            });
    });
    if let Some(r) = remove {
        editor.table.rows.remove(r);
        editor.dirty = true;
    }
    if let Err(error) = editor.table.validate() {
        ui.colored_label(Color32::from_rgb(230, 180, 60), error);
    }
}

fn default_cell(ty: ColumnType) -> Cell {
    match ty {
        ColumnType::Int => Cell::Int(0),
        ColumnType::Float => Cell::Float(0.0),
        ColumnType::Bool => Cell::Bool(false),
        ColumnType::Text | ColumnType::Asset => Cell::Text(String::new()),
    }
}

/// One cell, edited as its column's type. Whether it changed.
fn cell_ui(ui: &mut Ui, cell: &mut Cell, ty: ColumnType) -> bool {
    match (cell, ty) {
        (Cell::Int(v), ColumnType::Int) => ui.add(egui::DragValue::new(v)).changed(),
        (Cell::Float(v), ColumnType::Float) => ui
            .add(egui::DragValue::new(v).speed(0.1).max_decimals(4))
            .changed(),
        (Cell::Bool(v), ColumnType::Bool) => ui.checkbox(v, "").changed(),
        (Cell::Text(v), ColumnType::Text | ColumnType::Asset) => ui
            .add(egui::TextEdit::singleline(v).desired_width(120.0))
            .changed(),
        (cell, ty) => {
            // A cell of the wrong type (a hand-edited file): offer to make it right.
            let wrong = ui
                .colored_label(Color32::from_rgb(230, 90, 80), format!("{cell:?}"))
                .on_hover_text("Not this column's type; click to reset it.");
            if wrong.clicked() {
                *cell = default_cell(ty);
                true
            } else {
                false
            }
        }
    }
}
