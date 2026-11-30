//! Choosing a folder: to add a project, to scan, to add an engine, to say where a new project
//! goes.
//!
//! The launcher draws its own, in its own look, on every platform. It walks folders by name,
//! marks the ones that are Ackee projects or engine checkouts, and takes a typed or pasted
//! path as well as clicks.

use std::path::{Path, PathBuf};

use ackee_launcher_core::engines::is_engine_checkout;
use ackee_ui_kit::icons::Icon;
use ackee_ui_kit::theme;
use ackee_ui_kit::widgets::{self, ButtonKind};

/// What a folder in the list is, as far as the launcher cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Folder,
    /// It has an `ackee.toml`.
    Project,
    /// It has the two SDKs where a checkout has them.
    Engine,
}

/// A folder being chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderPicker {
    /// What the choice is for, for the heading: "Add a project".
    pub title: String,
    /// What the button that takes the folder says: "Add this project".
    pub accept: String,
    /// The folder shown.
    pub dir: PathBuf,
    /// The path as typed; it follows `dir` until the developer edits it.
    typed: String,
    /// The folders in `dir`, by name.
    entries: Vec<(String, Kind)>,
    /// Why `dir` could not be listed, when it could not.
    error: Option<String>,
}

/// What the picker's frame came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Picked {
    /// Still choosing.
    Open,
    Cancelled,
    Chosen(PathBuf),
}

pub fn kind_of(dir: &Path) -> Kind {
    if dir.join("ackee.toml").is_file() {
        Kind::Project
    } else if is_engine_checkout(dir) {
        Kind::Engine
    } else {
        Kind::Folder
    }
}

/// The drives a Windows machine has, as folders to start from. Elsewhere, the root.
pub fn roots() -> Vec<PathBuf> {
    if cfg!(windows) {
        (b'A'..=b'Z')
            .map(|letter| PathBuf::from(format!("{}:\\", letter as char)))
            .filter(|drive| drive.is_dir())
            .collect()
    } else {
        vec![PathBuf::from("/")]
    }
}

impl FolderPicker {
    /// A picker that starts in `start`, or in the nearest folder above it that is there.
    pub fn new(title: &str, accept: &str, start: &Path) -> Self {
        let start = start
            .ancestors()
            .find(|dir| dir.is_dir())
            .map(Path::to_path_buf)
            .or_else(|| roots().into_iter().next())
            .unwrap_or_default();
        let mut picker = Self {
            title: title.to_owned(),
            accept: accept.to_owned(),
            dir: PathBuf::new(),
            typed: String::new(),
            entries: Vec::new(),
            error: None,
        };
        picker.go(&start);
        picker
    }

    /// Shows `dir`.
    pub fn go(&mut self, dir: &Path) {
        self.dir = dir.to_path_buf();
        self.typed = dir.to_string_lossy().into_owned();
        self.entries.clear();
        self.error = None;
        match std::fs::read_dir(dir) {
            Ok(read) => {
                self.entries = read
                    .flatten()
                    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                    .filter_map(|entry| {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        // Hidden folders and the system's own are noise in a list to pick from.
                        (!name.starts_with(['.', '$'])).then(|| (name, kind_of(&entry.path())))
                    })
                    .collect();
                self.entries.sort_by_key(|(name, _)| name.to_lowercase());
            }
            Err(e) => self.error = Some(format!("cannot open this folder: {e}")),
        }
    }

    /// The folders in the one shown.
    pub fn entries(&self) -> &[(String, Kind)] {
        &self.entries
    }

    /// Draws the picker as a modal window over the page.
    pub fn show(&mut self, context: &egui::Context) -> Picked {
        let mut picked = Picked::Open;
        let mut go_to: Option<PathBuf> = None;
        egui::Modal::new(egui::Id::new("ackee_launcher_folder_picker")).show(context, |ui| {
            ui.set_width(560.0);
            ui.label(
                egui::RichText::new(&self.title)
                    .font(theme::semibold(15.0))
                    .color(theme::TEXT),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if widgets::icon_button(ui, Icon::Undo, "Up one folder").clicked()
                    && let Some(parent) = self.dir.parent()
                {
                    go_to = Some(parent.to_path_buf());
                }
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.typed)
                        .desired_width(ui.available_width() - 4.0)
                        .hint_text("A folder's path"),
                );
                if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    go_to = Some(PathBuf::from(self.typed.trim()));
                }
            });
            ui.horizontal_wrapped(|ui| {
                for root in roots() {
                    let label = root.to_string_lossy().trim_end_matches('\\').to_owned();
                    if widgets::chip(ui, self.dir.starts_with(&root), &label).clicked() {
                        go_to = Some(root);
                    }
                }
                if let Some(home) = home_dir()
                    && widgets::chip(ui, false, "Home").clicked()
                {
                    go_to = Some(home);
                }
            });
            ui.add_space(4.0);
            egui::Frame::NONE
                .fill(theme::INSET)
                .inner_margin(4)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(300.0)
                        .min_scrolled_height(300.0)
                        .auto_shrink(false)
                        .show(ui, |ui| {
                            if let Some(error) = &self.error {
                                ui.label(egui::RichText::new(error).color(theme::ERROR));
                            } else if self.entries.is_empty() {
                                ui.label(
                                    egui::RichText::new("No folders in here.")
                                        .color(theme::TEXT_TERTIARY),
                                );
                            }
                            for (name, kind) in &self.entries {
                                let (icon, color, note) = match kind {
                                    Kind::Folder => (Icon::Folder, theme::TEXT_SECONDARY, ""),
                                    Kind::Project => (Icon::Cube, theme::ACCENT, "Ackee project"),
                                    Kind::Engine => (Icon::Wrench, theme::BLUE, "Ackee engine"),
                                };
                                let row = ui.horizontal(|ui| {
                                    widgets::icon(ui, icon, color);
                                    let clicked = ui
                                        .add(
                                            egui::Label::new(
                                                egui::RichText::new(name).color(theme::TEXT),
                                            )
                                            .sense(egui::Sense::click()),
                                        )
                                        .clicked();
                                    if !note.is_empty() {
                                        ui.label(
                                            egui::RichText::new(note)
                                                .size(11.0)
                                                .color(theme::TEXT_TERTIARY),
                                        );
                                    }
                                    clicked
                                });
                                if row.inner {
                                    go_to = Some(self.dir.join(name));
                                }
                            }
                        });
                });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let kind = kind_of(&self.dir);
                let what = match kind {
                    Kind::Folder => "",
                    Kind::Project => "This folder is an Ackee project.",
                    Kind::Engine => "This folder is an Ackee engine checkout.",
                };
                ui.label(egui::RichText::new(what).color(theme::TEXT_TERTIARY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::button(ui, None, &self.accept, ButtonKind::Accent).clicked() {
                        picked = Picked::Chosen(self.dir.clone());
                    }
                    if widgets::button(ui, None, "Cancel", ButtonKind::Quiet).clicked() {
                        picked = Picked::Cancelled;
                    }
                });
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                picked = Picked::Cancelled;
            }
        });
        if let Some(dir) = go_to {
            if dir.is_dir() {
                self.go(&dir);
            } else {
                self.error = Some(format!("`{}` is not a folder", dir.display()));
            }
        }
        picked
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|home| home.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picker_lists_folders_by_name_and_says_what_each_is() {
        let dir =
            std::env::temp_dir().join(format!("ackee_launcher_picker_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Zebra")).unwrap();
        std::fs::create_dir_all(dir.join("apple")).unwrap();
        std::fs::create_dir_all(dir.join(".hidden")).unwrap();
        std::fs::create_dir_all(dir.join("my_game")).unwrap();
        std::fs::write(dir.join("my_game/ackee.toml"), "").unwrap();
        std::fs::create_dir_all(dir.join("engine/sdk/rust/ackee")).unwrap();
        std::fs::create_dir_all(dir.join("engine/sdk/cpp")).unwrap();
        std::fs::write(dir.join("engine/sdk/rust/ackee/Cargo.toml"), "").unwrap();
        std::fs::write(dir.join("engine/sdk/cpp/ackeeConfig.cmake"), "").unwrap();
        std::fs::write(dir.join("a_file.txt"), "").unwrap();

        let picker = FolderPicker::new("Add a project", "Add", &dir);
        assert_eq!(picker.dir, dir);
        assert_eq!(
            picker.entries(),
            [
                ("apple".to_owned(), Kind::Folder),
                ("engine".to_owned(), Kind::Engine),
                ("my_game".to_owned(), Kind::Project),
                ("Zebra".to_owned(), Kind::Folder),
            ],
            "folders only, hidden ones left out, by name whatever the case"
        );

        // A start that is not there falls back to the nearest folder that is.
        let deep = FolderPicker::new("x", "y", &dir.join("apple/not/there"));
        assert_eq!(deep.dir, dir.join("apple"));
        assert!(deep.entries().is_empty());
        assert!(!roots().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
