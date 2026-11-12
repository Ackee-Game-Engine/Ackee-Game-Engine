//! The Samples page: what the chosen engine comes with, to play, to open, or to copy out as a
//! project of the developer's own. The list is the engine's (`ackee samples --json`).

use ackee_launcher_core::EngineState;
use ackee_launcher_core::probe::SampleInfo;
use ackee_ui_kit::icons::{self, Icon};
use ackee_ui_kit::theme;
use ackee_ui_kit::widgets::{self, ButtonKind};
use egui::{Align, Layout, Rect, Sense, Vec2, vec2};

use crate::app::{LauncherApp, Page, PickFor, caption, heading, language_label};
use crate::model::Loadable;
use crate::thumbs::cover_uv;

const ROW_HEIGHT: f32 = 58.0;

impl LauncherApp {
    /// The engine whose samples are shown: the chosen one while it is ready, else the default.
    fn samples_engine(&mut self) -> Option<String> {
        let ready = |id: &str| {
            self.model
                .engine(id)
                .is_some_and(|row| row.state == EngineState::Ready)
        };
        if self.samples.engine.as_deref().is_some_and(ready) {
            return self.samples.engine.clone();
        }
        let engine = self
            .model
            .default_engine()
            .filter(|row| row.state == EngineState::Ready)
            .or_else(|| {
                self.model
                    .engines
                    .iter()
                    .find(|row| row.state == EngineState::Ready)
            })
            .map(|row| row.entry.id.clone());
        self.samples.engine.clone_from(&engine);
        engine
    }

    pub(crate) fn samples_page(&mut self, ui: &mut egui::Ui) {
        let engine = self.samples_engine();
        ui.horizontal(|ui| {
            heading(ui, "Samples");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let engines: Vec<(String, String)> = self
                    .model
                    .engines
                    .iter()
                    .filter(|row| row.state == EngineState::Ready)
                    .map(|row| (row.entry.id.clone(), row.entry.title().to_owned()))
                    .collect();
                if engines.len() > 1 {
                    let current = engines
                        .iter()
                        .find(|(id, _)| Some(id) == engine.as_ref())
                        .map(|(_, title)| title.clone())
                        .unwrap_or_default();
                    egui::ComboBox::from_id_salt("ackee_launcher_samples_engine")
                        .selected_text(current)
                        .show_ui(ui, |ui| {
                            for (id, title) in &engines {
                                ui.selectable_value(
                                    &mut self.samples.engine,
                                    Some(id.clone()),
                                    title,
                                );
                            }
                        });
                    caption(ui, "From");
                }
            });
        });
        caption(
            ui,
            "Small games and scenes that come with the engine, each in the languages listed.",
        );
        ui.add_space(10.0);
        let Some(engine) = engine else {
            widgets::empty_state(
                ui,
                Icon::Wrench,
                "No engine is ready",
                "Samples come with an engine. Add or build one on the Engines page.",
            );
            ui.vertical_centered(|ui| {
                ui.add_space(8.0);
                if widgets::button(ui, None, "Go to Engines", ButtonKind::Accent).clicked() {
                    self.page = Page::Engines;
                }
            });
            return;
        };
        self.model.want_samples(&engine);
        let samples = match self.model.samples.get(&engine) {
            Some(Loadable::Ready(list)) => list.samples.clone(),
            Some(Loadable::Failed(why)) => {
                widgets::empty_state(
                    ui,
                    Icon::Warning,
                    "This engine could not list its samples",
                    why,
                );
                return;
            }
            _ => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    caption(ui, "Asking the engine for its samples…");
                });
                return;
            }
        };
        widgets::filter_field(ui, &mut self.samples.query, "Search samples", 260.0);
        ui.add_space(8.0);
        let words: Vec<String> = self
            .samples
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let shown: Vec<&SampleInfo> = samples
            .iter()
            .filter(|sample| {
                let text = format!("{} {} {}", sample.title, sample.name, sample.description)
                    .to_lowercase();
                words.iter().all(|word| text.contains(word))
            })
            .collect();
        if shown.is_empty() {
            widgets::empty_state(
                ui,
                Icon::Search,
                "Nothing matches",
                "No sample has those words.",
            );
            return;
        }
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            ROW_HEIGHT,
            shown.len(),
            |ui, range| {
                for sample in &shown[range] {
                    self.sample_row(ui, &engine, sample);
                }
            },
        );
    }

    fn sample_row(&mut self, ui: &mut egui::Ui, engine: &str, sample: &SampleInfo) {
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
        if !ui.is_rect_visible(rect) || sample.languages.is_empty() {
            return;
        }
        if response.hovered() || ui.rect_contains_pointer(rect) {
            ui.painter()
                .rect_filled(rect, egui::CornerRadius::same(theme::RADIUS), theme::RAISED);
        }
        let picture = Rect::from_min_size(rect.min + vec2(6.0, 6.0), vec2(82.0, 46.0));
        let radius = egui::CornerRadius::same(3);
        ui.painter().rect_filled(picture, radius, theme::INSET);
        let texture = sample
            .picture
            .as_deref()
            .and_then(|path| self.thumbs.get(ui.ctx(), std::path::Path::new(path)));
        match texture {
            Some(texture) => {
                egui::Image::new((texture.id(), picture.size()))
                    .uv(cover_uv(texture.size_vec2(), picture.size()))
                    .corner_radius(radius)
                    .paint_at(ui, picture);
            }
            None => icons::paint(
                ui.painter(),
                Rect::from_center_size(picture.center(), Vec2::splat(20.0)),
                Icon::Cube,
                theme::LINE,
            ),
        }
        // The language this row acts in: the one chosen, while the sample is in it.
        let chosen = self
            .samples
            .language
            .get(&sample.name)
            .filter(|language| sample.languages.iter().any(|l| l.language == **language))
            .cloned()
            .unwrap_or_else(|| sample.languages[0].language.clone());
        let dir = sample
            .languages
            .iter()
            .find(|language| language.language == chosen)
            .map(|language| language.dir.clone())
            .unwrap_or_default();

        let rest = Rect::from_min_max(
            egui::pos2(picture.right() + 12.0, rect.top()),
            rect.max - vec2(6.0, 0.0),
        );
        let mut row_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rest)
                .layout(Layout::left_to_right(Align::Center)),
        );
        let ui = &mut row_ui;
        ui.allocate_ui_with_layout(
            vec2((rest.width() * 0.42).max(180.0), ROW_HEIGHT),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_min_width(ui.available_width());
                ui.add_space(9.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&sample.title)
                            .font(theme::semibold(13.0))
                            .color(theme::TEXT),
                    )
                    .truncate(),
                );
                let detail = if sample.description.is_empty() {
                    format!("samples/{}", sample.name)
                } else {
                    sample.description.clone()
                };
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&detail)
                            .size(11.5)
                            .color(theme::TEXT_TERTIARY),
                    )
                    .truncate(),
                )
                .on_hover_text(detail);
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::button(ui, Some(Icon::Copy), "Copy", ButtonKind::Quiet)
                .on_hover_text("Copy it out of the engine as a project of your own")
                .clicked()
            {
                let start = self.somewhere();
                self.pick(
                    &format!("Copy {}: choose where", sample.title),
                    "Copy it here",
                    &start,
                    PickFor::CopySample {
                        engine: engine.to_owned(),
                        sample: sample.name.clone(),
                        language: chosen.clone(),
                    },
                );
            }
            if widgets::button(ui, None, "Open", ButtonKind::Normal)
                .on_hover_text("Open it in the editor, where it is in the engine")
                .clicked()
            {
                let opened = self.model.open_sample(engine, &dir, &sample.title);
                self.started(opened);
            }
            if widgets::button(
                ui,
                Some(Icon::Play),
                "Play",
                ButtonKind::Solid(theme::PLAY, theme::ON_PLAY),
            )
            .on_hover_text("Build it and play it")
            .clicked()
            {
                let played = self.model.play_sample(engine, &dir, &sample.title);
                self.started(played);
            }
            ui.add_space(8.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                for language in &sample.languages {
                    let selected = language.language == chosen;
                    if widgets::chip(ui, selected, language_label(&language.language)).clicked() {
                        self.samples
                            .language
                            .insert(sample.name.clone(), language.language.clone());
                    }
                }
            });
        });
    }
}
