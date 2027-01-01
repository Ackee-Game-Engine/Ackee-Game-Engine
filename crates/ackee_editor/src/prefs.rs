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
    /// Shortcuts changed from their defaults, by command name ("" for none).
    pub keys: std::collections::BTreeMap<String, String>,
    /// Import a model again as soon as its source changes, rather than asking.
    pub auto_reimport: bool,
    /// The Library tab may search Poly Haven and ambientCG and download from them. Off until
    /// someone turns it on, so a fresh editor never reaches the network by itself.
    pub online_library: bool,
    /// Listen on localhost for the Blender add-on's live link (`.ackee/livelink.json`).
    pub live_link: bool,
    /// Count CPU allocations by tag from the moment the project opens, not only while the
    /// Profiler records (Phase 47b). Off by default: counting costs about 17 ns an allocation.
    pub count_memory: bool,
    /// Draw every frame even while nobody touches the editor (`idle.rs`). Off by default.
    pub draw_when_idle: bool,
    /// Snap presets saved from the toolbar (Phase 78d), after the built-in ones.
    pub snap_presets: Vec<crate::level::SnapPreset>,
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
            keys: Default::default(),
            auto_reimport: false,
            online_library: false,
            live_link: false,
            count_memory: false,
            draw_when_idle: false,
            snap_presets: Vec::new(),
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
pub fn preferences_ui(ui: &mut egui::Ui, prefs: &mut Preferences, keyboard: &mut bool) -> bool {
    let before = prefs.clone();
    // Two pages: the settings, and the keyboard.
    crate::widgets::segmented(ui, keyboard, &[(false, "General"), (true, "Keyboard")]);
    ui.add_space(8.0);
    if *keyboard {
        keymap_ui(ui, prefs);
        return *prefs != before;
    }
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

            ui.label("Draw every frame when idle");
            ui.checkbox(&mut prefs.draw_when_idle, "").on_hover_text(
                "Left alone, the editor draws ten frames a second until it is touched again",
            );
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

            ui.label("Auto reimport");
            ui.checkbox(&mut prefs.auto_reimport, "").on_hover_text(
                "Import a model again as soon as the file it was imported from changes, \
                     rather than asking in the Problems panel",
            );
            ui.end_row();

            ui.label("Online asset library");
            ui.checkbox(&mut prefs.online_library, "").on_hover_text(
                "Let the Library tab search Poly Haven and ambientCG and download from them. \
                 Off, nothing in the editor reaches the network",
            );
            ui.end_row();

            ui.label("Live link");
            ui.checkbox(&mut prefs.live_link, "").on_hover_text(
                "Listen on this machine for models sent from Blender's Ackee add-on, and \
                 import each one as it arrives (writes .ackee/livelink.json)",
            );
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
    *prefs != before
}

fn capture_id() -> egui::Id {
    egui::Id::new("ackee keymap capture")
}

/// Whether the preferences are waiting for a key to give a command, which the editor's own
/// shortcuts then leave alone.
pub fn capturing(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<crate::palette::Command>(capture_id()))
        .is_some()
}

/// Every command with its shortcut: click one and press the keys to change it, or clear it.
/// A shortcut given to one command is taken from any other that had it.
fn keymap_ui(ui: &mut egui::Ui, prefs: &mut Preferences) {
    use crate::keymap::{Binding, assign, shown};
    let capturing: Option<crate::palette::Command> = ui.ctx().data(|d| d.get_temp(capture_id()));
    // The key the preferences were waiting for.
    if let Some(command) = capturing {
        let pressed = ui.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => Some((*key, *modifiers)),
                _ => None,
            })
        });
        if let Some((key, modifiers)) = pressed {
            ui.ctx()
                .data_mut(|d| d.remove::<crate::palette::Command>(capture_id()));
            if key != egui::Key::Escape {
                let taken = assign(
                    &mut prefs.keys,
                    command,
                    Some(Binding::pressed(key, modifiers)),
                );
                if !taken.is_empty() {
                    let message = format!("Taken from {}", taken.join(", "));
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(egui::Id::new("ackee keymap note"), message));
                }
            }
        }
    }
    let note: Option<String> = ui
        .ctx()
        .data(|d| d.get_temp(egui::Id::new("ackee keymap note")));
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Click a shortcut and press the keys; Esc keeps it")
                .size(11.0)
                .color(crate::theme::TEXT_TERTIARY),
        );
        if ui.button("Reset All").clicked() {
            prefs.keys.clear();
        }
    });
    if let Some(note) = note {
        ui.label(
            egui::RichText::new(note)
                .size(11.0)
                .color(crate::theme::WARNING),
        );
    }
    egui::ScrollArea::vertical()
        .max_height(300.0)
        .show(ui, |ui| {
            egui::Grid::new("keymap")
                .num_columns(3)
                .striped(true)
                .show(ui, |ui| {
                    for &(command, label, ..) in crate::palette::command_table() {
                        ui.label(label);
                        let waiting = capturing == Some(command);
                        let text = if waiting {
                            "Press the keys...".to_owned()
                        } else {
                            let text = shown(&prefs.keys, command);
                            if text.is_empty() {
                                "-".to_owned()
                            } else {
                                text
                            }
                        };
                        if ui
                            .add(
                                egui::Button::new(egui::RichText::new(text).monospace())
                                    .selected(waiting),
                            )
                            .clicked()
                        {
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(capture_id(), command);
                                d.remove::<String>(egui::Id::new("ackee keymap note"));
                            });
                        }
                        if ui
                            .small_button("Clear")
                            .on_hover_text("No shortcut for this command")
                            .clicked()
                        {
                            assign(&mut prefs.keys, command, None);
                        }
                        ui.end_row();
                    }
                });
            ui.add_space(6.0);
            ui.label(egui::RichText::new("Not changeable").strong());
            egui::Grid::new("fixed shortcuts")
                .num_columns(2)
                .show(ui, |ui| {
                    for (keys, what) in FIXED {
                        ui.label(
                            egui::RichText::new(crate::keymap::platform_text(keys)).monospace(),
                        );
                        ui.label(*what);
                        ui.end_row();
                    }
                });
        });
}

/// The keys and mouse moves that are not commands, for the reference list.
const FIXED: &[(&str, &str)] = &[
    ("Ctrl+K", "Search or run anything"),
    ("Esc", "Leave the game, put the measure away, deselect"),
    ("Ctrl (held)", "Snap while dragging the gizmo"),
    ("V (held)", "Snap a move or a measure to a vertex"),
    ("Alt+drag gizmo", "Copy the selection and move the copies"),
    ("Drag on empty space", "Select what is inside the rectangle"),
    ("RMB drag + WASD QE", "Fly (Shift: faster; wheel: speed)"),
    ("MMB drag / Alt+LMB drag", "Pan / orbit"),
    ("Ctrl+1..9 / 1..9", "Save / go to a camera bookmark"),
];
