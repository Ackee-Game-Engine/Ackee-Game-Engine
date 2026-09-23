//! Editor preferences: how the transform tools snap, what the scene view shows, how the
//! camera flies, how often the scene is autosaved, and the scenes opened lately. Kept per
//! project in `.ackee/editor.ron`, beside the dock layout, and saved when the editor closes.

use std::path::{Path, PathBuf};

use crate::level::SnapSettings;
use crate::viewport::ShowFlags;

/// How many scenes File > Open Recent remembers.
const RECENT: usize = 10;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub snap: SnapSettings,
    pub snapping: bool,
    pub show: ShowFlags,
    /// How the scene view is split.
    pub layout: crate::viewport::ViewLayout,
    pub camera_speed: f32,
    pub camera_fov: f32,
    /// Minutes between autosaves of a scene with unsaved changes; 0 turns them off.
    pub autosave_minutes: u32,
    /// Scenes opened lately, the latest first.
    pub recent_scenes: Vec<PathBuf>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            snap: SnapSettings::default(),
            snapping: false,
            show: ShowFlags::default(),
            layout: Default::default(),
            camera_speed: 1.0,
            camera_fov: 60.0,
            autosave_minutes: 5,
            recent_scenes: Vec::new(),
        }
    }
}

impl Preferences {
    pub fn path(project: &Path) -> PathBuf {
        project.join(".ackee").join("editor.ron")
    }

    /// The project's preferences, or the defaults when there are none or they don't read.
    pub fn load(project: &Path) -> Self {
        std::fs::read_to_string(Self::path(project))
            .ok()
            .and_then(|text| ron::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, project: &Path) -> Result<(), String> {
        let path = Self::path(project);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let text = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())?;
        std::fs::write(&path, text + "\n").map_err(|e| e.to_string())
    }

    /// Puts a scene at the top of the recent list.
    pub fn opened(&mut self, scene: &Path) {
        self.recent_scenes.retain(|s| s != scene);
        self.recent_scenes.insert(0, scene.to_path_buf());
        self.recent_scenes.truncate(RECENT);
    }
}

/// The Editor Preferences window's contents. Returns whether anything changed.
pub fn preferences_ui(ui: &mut egui::Ui, prefs: &mut Preferences) -> bool {
    let before = prefs.clone();
    egui::Grid::new("editor preferences")
        .num_columns(2)
        .spacing([16.0, 8.0])
        .show(ui, |ui| {
            ui.label("Autosave every");
            ui.horizontal(|ui| {
                ui.add(
                    egui::DragValue::new(&mut prefs.autosave_minutes)
                        .range(0..=120)
                        .suffix(" min"),
                );
                if prefs.autosave_minutes == 0 {
                    ui.label(egui::RichText::new("off").color(crate::theme::TEXT_TERTIARY));
                }
            });
            ui.end_row();

            ui.label("Snap while moving");
            ui.checkbox(&mut prefs.snapping, "");
            ui.end_row();
            ui.label("Snap sizes");
            ui.horizontal(|ui| crate::level::snap_sizes(ui, &mut prefs.snap));
            ui.end_row();

            ui.label("Camera fly speed");
            ui.add(
                egui::Slider::new(&mut prefs.camera_speed, 0.05..=16.0)
                    .logarithmic(true)
                    .suffix("×"),
            );
            ui.end_row();
            ui.label("Camera field of view");
            ui.add(egui::Slider::new(&mut prefs.camera_fov, 20.0..=120.0).suffix("°"));
            ui.end_row();

            ui.label("Grid spacing");
            egui::ComboBox::from_id_salt("preferences grid")
                .selected_text(format!("{} m", prefs.show.grid_size))
                .show_ui(ui, |ui| {
                    for size in ShowFlags::GRID_SIZES {
                        ui.selectable_value(&mut prefs.show.grid_size, size, format!("{size} m"));
                    }
                });
            ui.end_row();
            ui.label("Scene view shows");
            ui.vertical(|ui| {
                ui.checkbox(&mut prefs.show.grid, "Grid");
                ui.checkbox(&mut prefs.show.icons, "Camera and light icons");
                ui.checkbox(&mut prefs.show.bounds, "Selection bounds");
                ui.checkbox(&mut prefs.show.gizmos, "Selection gizmos");
                ui.checkbox(&mut prefs.show.axes, "World axes");
                ui.checkbox(&mut prefs.show.stats, "Stats");
            });
            ui.end_row();

            ui.label("Recent scenes");
            ui.horizontal(|ui| {
                ui.label(format!("{}", prefs.recent_scenes.len()));
                if ui
                    .add_enabled(!prefs.recent_scenes.is_empty(), egui::Button::new("Clear"))
                    .clicked()
                {
                    prefs.recent_scenes.clear();
                }
            });
            ui.end_row();
        });
    ui.add_space(8.0);
    egui::CollapsingHeader::new("Keyboard shortcuts")
        .default_open(false)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    egui::Grid::new("shortcuts")
                        .num_columns(2)
                        .striped(true)
                        .show(ui, |ui| {
                            for (keys, what) in SHORTCUTS {
                                ui.label(egui::RichText::new(*keys).monospace());
                                ui.label(*what);
                                ui.end_row();
                            }
                        });
                });
        });
    *prefs != before
}

/// Every shortcut of the scene editor, for the preferences' reference list.
pub const SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+K", "Search or run anything"),
    ("Ctrl+S / Ctrl+Shift+S", "Save the scene / save it as"),
    ("Ctrl+N", "New scene"),
    ("Ctrl+Z / Ctrl+Y", "Undo / redo"),
    ("Ctrl+P", "Play / stop"),
    ("Ctrl+C / Ctrl+X / Ctrl+V", "Copy / cut / paste entities"),
    ("Ctrl+D", "Duplicate"),
    ("Del", "Delete"),
    ("F2", "Rename"),
    ("Ctrl+A / Ctrl+I / Esc", "Select all / invert / deselect"),
    (
        "H / Shift+H / Ctrl+H",
        "Hide / show only selected / show all",
    ),
    ("Ctrl+L", "Lock or unlock the selection"),
    ("End", "Snap the selection to the floor"),
    ("F / Home", "Frame the selection / everything"),
    ("W / E / R / Space", "Move / rotate / scale / next tool"),
    ("Ctrl (held)", "Snap while dragging the gizmo"),
    ("Alt+drag gizmo", "Copy the selection and move the copies"),
    ("Drag on empty space", "Select what is inside the rectangle"),
    ("RMB drag + WASD QE", "Fly (Shift: faster; wheel: speed)"),
    ("MMB drag / Alt+LMB drag", "Pan / orbit"),
    ("Ctrl+1..9 / 1..9", "Save / go to a camera bookmark"),
    ("Ctrl+Shift+P", "Pilot the selection"),
    ("G", "Game view: hide the editor's overlays"),
];
