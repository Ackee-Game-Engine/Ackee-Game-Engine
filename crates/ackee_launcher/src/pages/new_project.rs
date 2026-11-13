//! New Project: a gallery of what the chosen engine can make, and the few things to decide.
//!
//! The templates are the engine's own list (`ackee new --templates --json`), so an engine
//! that adds a template adds it here with no change to the launcher. The project is made by
//! that engine's `ackee new`.

use std::path::PathBuf;

use ackee_launcher_core::actions;
use ackee_launcher_core::probe::{GraphicsChoices, TemplateInfo};
use ackee_ui_kit::icons::{self, Icon};
use ackee_ui_kit::theme;
use ackee_ui_kit::widgets::{self, ButtonKind};
use egui::{Align, Layout, Rect, Sense, Vec2, vec2};

use crate::app::{LauncherApp, Page, PickFor, caption, heading, language_label};
use crate::model::{Loadable, NewProject};
use crate::thumbs::cover_uv;

const TILE: Vec2 = vec2(196.0, 150.0);

/// The graphics a new project starts with: the engine's presets as chips, and under them a
/// switch for each thing it can turn on. Returns what `--graphics` takes for the choice,
/// which is nothing for "Template's own".
///
/// The list is the engine's own (`ackee new --templates --json`), so an engine with another
/// switch shows it here, and one from before there were any shows no block at all.
fn graphics_block(
    ui: &mut egui::Ui,
    choices: Option<&GraphicsChoices>,
    picked: &mut Option<Vec<u32>>,
) -> String {
    let Some(choices) = choices.filter(|choices| !choices.switches.is_empty()) else {
        *picked = None;
        return String::new();
    };
    field(ui, "Graphics");
    ui.horizontal_wrapped(|ui| {
        if widgets::chip(ui, picked.is_none(), "Template's own")
            .on_hover_text("Each scene draws with what the template set up")
            .clicked()
        {
            *picked = None;
        }
        for preset in &choices.presets {
            let selected = picked.as_ref() == Some(&preset.values);
            if widgets::chip(ui, selected, &preset.title)
                .on_hover_text(&preset.description)
                .clicked()
            {
                *picked = Some(preset.values.clone());
            }
        }
    });
    let Some(values) = picked else {
        caption(
            ui,
            "Each scene draws with what the template set up. Choose a preset to decide what is on.",
        );
        return String::new();
    };
    values.resize(choices.switches.len(), 0);
    ui.add_space(2.0);
    for (switch, value) in choices.switches.iter().zip(values.iter_mut()) {
        ui.horizontal(|ui| {
            if switch.choices.is_empty() {
                let mut on = *value != 0;
                if widgets::switch(ui, &mut on, &switch.title)
                    .on_hover_text(&switch.description)
                    .changed()
                {
                    *value = u32::from(on);
                }
                return;
            }
            ui.label(&switch.title).on_hover_text(&switch.description);
            let name = |index: u32| {
                switch
                    .choices
                    .get(index as usize)
                    .map(|choice| choice.to_uppercase())
                    .unwrap_or_default()
            };
            egui::ComboBox::from_id_salt(("ackee_launcher_graphics", &switch.name))
                .selected_text(name(*value))
                .show_ui(ui, |ui| {
                    for index in 0..switch.choices.len() as u32 {
                        ui.selectable_value(value, index, name(index));
                    }
                });
        });
    }
    caption(
        ui,
        "Laid over every scene, in the editor and in the game. The editor's Graphics menu changes them later.",
    );
    choices.arg(values)
}

/// A label over a field.
fn field(ui: &mut egui::Ui, label: &str) {
    ui.add_space(8.0);
    ui.label(
        egui::RichText::new(label)
            .size(12.0)
            .color(theme::TEXT_SECONDARY),
    );
}

impl LauncherApp {
    /// The engine New Project makes with: the chosen one while it is listed and built, and
    /// the default otherwise.
    fn new_project_engine(&mut self) -> Option<String> {
        let ready = |id: &str| {
            self.model
                .engine(id)
                .is_some_and(|row| row.state == ackee_launcher_core::EngineState::Ready)
        };
        if self.new_project.engine.as_deref().is_some_and(ready) {
            return self.new_project.engine.clone();
        }
        let engine = self
            .model
            .default_engine()
            .filter(|row| row.state == ackee_launcher_core::EngineState::Ready)
            .or_else(|| {
                self.model
                    .engines
                    .iter()
                    .find(|row| row.state == ackee_launcher_core::EngineState::Ready)
            })
            .map(|row| row.entry.id.clone());
        self.new_project.engine.clone_from(&engine);
        engine
    }

    pub(crate) fn new_project_page(&mut self, ui: &mut egui::Ui) {
        heading(ui, "New Project");
        ui.add_space(4.0);
        let Some(engine) = self.new_project_engine() else {
            widgets::empty_state(
                ui,
                Icon::Wrench,
                "No engine is ready to make one",
                "A project is made by an engine. Add or build one on the Engines page.",
            );
            ui.vertical_centered(|ui| {
                ui.add_space(8.0);
                if widgets::button(ui, None, "Go to Engines", ButtonKind::Accent).clicked() {
                    self.page = Page::Engines;
                }
            });
            return;
        };
        self.model.want_templates(&engine);
        let templates = match self.model.templates.get(&engine) {
            Some(Loadable::Ready(list)) => list.templates.clone(),
            Some(Loadable::Failed(why)) => {
                caption(
                    ui,
                    format!("This engine could not list its templates: {why}"),
                );
                // An engine from before the JSON answers can still make the blank project.
                vec![TemplateInfo {
                    title: "Blank project".to_owned(),
                    description: "One component on a spinning cube.".to_owned(),
                    languages: vec!["cpp".into(), "rust".into(), "graph".into()],
                    ..TemplateInfo::default()
                }]
            }
            _ => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    caption(ui, "Asking the engine what it can make…");
                });
                return;
            }
        };
        if self.new_project.parent.is_empty() {
            self.new_project.parent = self.model.projects_dir().to_string_lossy().into_owned();
        }
        if self.new_project.language.is_empty() {
            self.new_project.language = self
                .model
                .settings
                .language
                .clone()
                .unwrap_or_else(|| "rust".to_owned());
        }
        if !templates
            .iter()
            .any(|template| template.name == self.new_project.template)
        {
            self.new_project.template = templates[0].name.clone();
        }
        let chosen = templates
            .iter()
            .find(|template| template.name == self.new_project.template)
            .cloned()
            .unwrap_or_default();
        if !chosen.languages.contains(&self.new_project.language)
            && let Some(first) = chosen.languages.first()
        {
            self.new_project.language.clone_from(first);
        }

        let form_width = 320.0;
        let gallery_width = (ui.available_width() - form_width - 24.0).max(TILE.x);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                vec2(gallery_width, ui.available_height()),
                Layout::top_down(Align::Min),
                |ui| {
                    caption(ui, "Start from");
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("ackee_launcher_templates")
                        .auto_shrink(false)
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                                for template in &templates {
                                    self.template_tile(ui, template);
                                }
                            });
                            ui.add_space(10.0);
                            ui.label(
                                egui::RichText::new(&chosen.title)
                                    .font(theme::semibold(14.0))
                                    .color(theme::TEXT),
                            );
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&chosen.description)
                                        .color(theme::TEXT_SECONDARY),
                                )
                                .wrap(),
                            );
                            if let Some(page) = &chosen.book_page {
                                ui.add_space(4.0);
                                if ui.link("Read about it in the book").clicked() {
                                    let root = self
                                        .model
                                        .engine(&engine)
                                        .map(|row| PathBuf::from(&row.entry.root));
                                    let opened =
                                        actions::open(&actions::book_page(root.as_deref(), page));
                                    self.started(opened);
                                }
                            }
                        });
                },
            );
            ui.add_space(24.0);
            ui.allocate_ui_with_layout(
                vec2(form_width, ui.available_height()),
                Layout::top_down(Align::Min),
                |ui| {
                    // The form is longer than a small window is tall once it has graphics
                    // in it, and Create is at its end.
                    egui::ScrollArea::vertical()
                        .id_salt("ackee_launcher_new_form")
                        .auto_shrink(false)
                        .show(ui, |ui| self.new_project_form(ui, &engine, &chosen));
                },
            );
        });
    }

    fn template_tile(&mut self, ui: &mut egui::Ui, template: &TemplateInfo) {
        let selected = self.new_project.template == template.name;
        let (rect, response) = ui.allocate_exact_size(TILE, Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::RadioButton,
                true,
                selected,
                &template.title,
            )
        });
        let radius = egui::CornerRadius::same(6);
        let painter = ui.painter();
        painter.rect_filled(rect, radius, theme::HEADER);
        let picture = Rect::from_min_size(rect.min, vec2(rect.width(), 108.0));
        let top = egui::CornerRadius {
            nw: 6,
            ne: 6,
            sw: 0,
            se: 0,
        };
        painter.rect_filled(picture, top, theme::INSET);
        let texture = template
            .preview
            .as_deref()
            .and_then(|path| self.thumbs.get(ui.ctx(), std::path::Path::new(path)));
        match texture {
            Some(texture) => {
                egui::Image::new((texture.id(), picture.size()))
                    .uv(cover_uv(texture.size_vec2(), picture.size()))
                    .corner_radius(top)
                    .paint_at(ui, picture);
            }
            None => {
                let icon = match template.name.as_str() {
                    "" => Icon::Plus,
                    "fps" => Icon::Camera,
                    "third_person" => Icon::Person,
                    "top_down" => Icon::Grid,
                    "survival" => Icon::Mountain,
                    _ => Icon::Cube,
                };
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(picture.center(), Vec2::splat(34.0)),
                    icon,
                    if selected { theme::ACCENT } else { theme::LINE },
                );
            }
        }
        ui.painter().text(
            egui::pos2(rect.left() + 10.0, picture.bottom() + 21.0),
            egui::Align2::LEFT_CENTER,
            &template.title,
            theme::semibold(12.5),
            if selected {
                theme::TEXT
            } else {
                theme::TEXT_SECONDARY
            },
        );
        let (width, color) = if selected {
            (1.5, theme::ACCENT)
        } else if response.hovered() || response.has_focus() {
            (1.0, theme::LINE)
        } else {
            (1.0, theme::LINE_SOFT)
        };
        ui.painter().rect_stroke(
            rect,
            radius,
            egui::Stroke::new(width, color),
            egui::StrokeKind::Inside,
        );
        if response.clicked() {
            self.new_project.template.clone_from(&template.name);
        }
    }

    fn new_project_form(&mut self, ui: &mut egui::Ui, engine: &str, chosen: &TemplateInfo) {
        let state = &mut self.new_project;
        ui.label(
            egui::RichText::new("Your project")
                .font(theme::semibold(14.0))
                .color(theme::TEXT),
        );

        field(ui, "Title");
        let title = ui.add(
            egui::TextEdit::singleline(&mut state.title)
                .hint_text("My First Game")
                .desired_width(f32::INFINITY),
        );
        if title.changed() && !state.name_edited {
            state.name = actions::name_from_title(&state.title);
        }

        field(ui, "Name");
        let name = ui.add(
            egui::TextEdit::singleline(&mut state.name)
                .hint_text("my_first_game")
                .font(egui::TextStyle::Monospace)
                .desired_width(f32::INFINITY),
        );
        if name.changed() {
            // Typed by hand: the title stops writing it. Emptied: the title writes it again.
            state.name_edited = !state.name.is_empty();
        }
        caption(
            ui,
            "The module's name and the folder's: letters, digits and _.",
        );

        field(ui, "Language");
        let options: Vec<(String, &str)> = chosen
            .languages
            .iter()
            .map(|language| (language.clone(), language_label(language)))
            .collect();
        ui.horizontal(|ui| {
            for (value, label) in &options {
                if widgets::chip(ui, state.language == *value, label).clicked() {
                    state.language.clone_from(value);
                }
            }
        });

        field(ui, "Location");
        let mut browse = false;
        ui.horizontal(|ui| {
            browse =
                widgets::button(ui, Some(Icon::Folder), "Browse", ButtonKind::Normal).clicked();
            ui.add(egui::TextEdit::singleline(&mut state.parent).desired_width(f32::INFINITY));
        });
        let mut new = NewProject {
            engine: engine.to_owned(),
            template: state.template.clone(),
            language: state.language.clone(),
            name: state.name.clone(),
            title: state.title.trim().to_owned(),
            parent: PathBuf::from(state.parent.trim()),
            open_after: state.open_after,
            graphics: String::new(),
        };
        if !state.name.is_empty() {
            caption(ui, format!("It will be made in {}", new.dir().display()));
        }

        let choices = match self.model.templates.get(engine) {
            Some(Loadable::Ready(list)) => list.graphics.clone(),
            _ => None,
        };
        new.graphics = graphics_block(ui, choices.as_ref(), &mut self.new_project.graphics);

        field(ui, "Engine");
        let engines: Vec<(String, String)> = self
            .model
            .engines
            .iter()
            .filter(|row| row.state == ackee_launcher_core::EngineState::Ready)
            .map(|row| {
                let label = match row.version() {
                    Some(version) => format!("{} ({version})", row.entry.title()),
                    None => row.entry.title().to_owned(),
                };
                (row.entry.id.clone(), label)
            })
            .collect();
        let state = &mut self.new_project;
        let current = engines
            .iter()
            .find(|(id, _)| id == engine)
            .map(|(_, label)| label.clone())
            .unwrap_or_default();
        egui::ComboBox::from_id_salt("ackee_launcher_new_engine")
            .selected_text(current)
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (id, label) in &engines {
                    ui.selectable_value(&mut state.engine, Some(id.clone()), label);
                }
            });

        ui.add_space(10.0);
        ui.checkbox(
            &mut state.open_after,
            "Open it in the editor when it is made",
        );

        // Said as it is typed: the same words `ackee new` would refuse it with.
        let problem = (!state.name.is_empty() || state.problem.is_some())
            .then(|| new.problem())
            .flatten();
        if let Some(problem) = problem.as_ref().or(state.problem.as_ref()) {
            ui.add_space(4.0);
            ui.add(egui::Label::new(egui::RichText::new(problem).color(theme::WARNING)).wrap());
        }
        ui.add_space(12.0);
        let create = widgets::button(ui, Some(Icon::Plus), "Create project", ButtonKind::Accent);
        if create.clicked() {
            match self.model.create_project(new) {
                Ok(_) => {
                    self.new_project.problem = None;
                    self.new_project.title.clear();
                    self.new_project.name.clear();
                    self.new_project.name_edited = false;
                    self.page = Page::Projects;
                }
                Err(e) => self.new_project.problem = Some(e),
            }
        }
        if browse {
            let start = PathBuf::from(self.new_project.parent.trim());
            self.pick(
                "Where to make the project",
                "Make it here",
                &start,
                PickFor::NewProjectParent,
            );
        }
    }
}
