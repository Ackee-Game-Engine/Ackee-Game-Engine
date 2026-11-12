//! The Engines page: the engines on this machine, what each says about itself, building one,
//! and what its doctor finds.
//!
//! An engine is a source checkout and the folder its programs were built in (Phase 93: source
//! checkouts for now). The page lists them, builds them, and shows the engine's own
//! `ackee doctor` report with each fix.

use ackee_launcher_core::EngineState;
use ackee_launcher_core::probe::{Finding, Status};
use ackee_ui_kit::icons::Icon;
use ackee_ui_kit::theme;
use ackee_ui_kit::widgets::{self, ButtonKind};
use egui::{Align, Layout};

use crate::app::{Dialog, LauncherApp, PickFor, caption, heading};
use crate::model::{EngineRow, Loadable};

fn state_badge(ui: &mut egui::Ui, state: EngineState) {
    let (text, color) = match state {
        EngineState::Ready => ("READY", theme::OK),
        EngineState::NotBuilt => ("NOT BUILT", theme::WARNING),
        EngineState::Missing => ("MISSING", theme::ERROR),
    };
    widgets::badge(ui, text, color);
}

/// A name and its value on one line of an engine's details.
fn fact(ui: &mut egui::Ui, name: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(84.0, theme::ROW),
            Layout::left_to_right(Align::Center),
            |ui| caption(ui, name),
        );
        ui.add(
            egui::Label::new(egui::RichText::new(value).color(theme::TEXT_SECONDARY)).truncate(),
        )
        .on_hover_text(value);
    });
}

impl LauncherApp {
    pub(crate) fn engines_page(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            heading(ui, "Engines");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::button(ui, Some(Icon::Plus), "Add an engine", ButtonKind::Accent)
                    .on_hover_text("List an engine's source checkout")
                    .clicked()
                {
                    let start = self.somewhere();
                    self.pick(
                        "Add an engine: choose its checkout",
                        "Add this engine",
                        &start,
                        PickFor::AddEngine,
                    );
                }
            });
        });
        caption(
            ui,
            "An engine is a source checkout and the folder its programs were built in.",
        );
        ui.add_space(10.0);
        if self.model.engines.is_empty() {
            widgets::empty_state(
                ui,
                Icon::Wrench,
                "No engines yet",
                "Add the folder you checked the engine out into.",
            );
            return;
        }
        if self
            .engines
            .selected
            .as_deref()
            .is_none_or(|id| self.model.engine(id).is_none())
        {
            self.engines.selected = self.model.default_engine().map(|row| row.entry.id.clone());
        }
        let rows: Vec<EngineRow> = self.model.engines.clone();
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                for row in &rows {
                    self.engine_card(ui, row);
                    ui.add_space(8.0);
                }
            });
    }

    fn engine_card(&mut self, ui: &mut egui::Ui, row: &EngineRow) {
        let id = row.entry.id.clone();
        let selected = self.engines.selected.as_deref() == Some(id.as_str());
        let building = self.model.jobs.iter().any(|tracked| {
            tracked.job.is_running()
                && matches!(&tracked.purpose, crate::model::Purpose::BuildEngine { engine, .. } if *engine == id)
        });
        let frame = egui::Frame::NONE
            .fill(theme::HEADER)
            .stroke(egui::Stroke::new(
                1.0,
                if selected {
                    theme::ACCENT_LINE
                } else {
                    theme::LINE_SOFT
                },
            ))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(14, 10));
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let title = ui.add(
                    egui::Label::new(
                        egui::RichText::new(row.entry.title())
                            .font(theme::semibold(14.0))
                            .color(theme::TEXT),
                    )
                    .sense(egui::Sense::click()),
                );
                if title.clicked() {
                    self.engines.selected = Some(id.clone());
                }
                state_badge(ui, row.state);
                if row.is_default {
                    widgets::badge(ui, "DEFAULT", theme::ACCENT);
                }
                match &row.info {
                    Loadable::Ready(info) if info.older => {
                        caption(ui, format!("{} (an older engine)", info.version));
                    }
                    Loadable::Ready(info) => caption(
                        ui,
                        format!(
                            "{} · ABI {}.{} · {}",
                            info.version, info.abi.major, info.abi.minor, info.profile
                        ),
                    ),
                    Loadable::Loading => {
                        ui.spinner();
                    }
                    Loadable::Failed(why) => {
                        ui.label(egui::RichText::new(why).size(12.0).color(theme::WARNING));
                    }
                    Loadable::NotAsked => {}
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    widgets::kebab_menu(ui, |ui| {
                        if ui
                            .add_enabled(!row.is_default, egui::Button::new("Make default"))
                            .on_hover_text("New projects are made with the default engine")
                            .clicked()
                        {
                            self.model.set_default_engine(&id);
                            ui.close();
                        }
                        if ui.button("Show in folder").clicked() {
                            let shown = ackee_launcher_core::actions::reveal(std::path::Path::new(
                                &row.entry.root,
                            ));
                            self.started(shown);
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .button("Remove from the list")
                            .on_hover_text("Its files are not touched")
                            .clicked()
                        {
                            self.dialog = Some(Dialog::RemoveEngine {
                                id: id.clone(),
                                title: row.entry.title().to_owned(),
                            });
                            ui.close();
                        }
                    });
                    if row.state != EngineState::Missing {
                        if building {
                            ui.spinner();
                            caption(ui, "Building…");
                        } else {
                            let label = if row.state == EngineState::Ready {
                                "Rebuild"
                            } else {
                                "Build"
                            };
                            let kind = if row.state == EngineState::Ready {
                                ButtonKind::Normal
                            } else {
                                ButtonKind::Accent
                            };
                            if widgets::button(ui, Some(Icon::Wrench), label, kind)
                                .on_hover_text(
                                    "cargo build of ackee, the player, the editor and the launcher",
                                )
                                .clicked()
                            {
                                let built = self.model.build_engine(&id, self.engines.release);
                                self.started(built);
                            }
                            widgets::segmented(
                                ui,
                                &mut self.engines.release,
                                &[(false, "Debug"), (true, "Release")],
                            );
                        }
                    }
                    if row.state == EngineState::Ready
                        && widgets::button(ui, Some(Icon::Check), "Check", ButtonKind::Quiet)
                            .on_hover_text("Have this engine's doctor look at this machine")
                            .clicked()
                    {
                        self.engines.selected = Some(id.clone());
                        self.model.run_doctor(&id);
                    }
                });
            });
            ui.add_space(4.0);
            fact(ui, "Checkout", &row.entry.root);
            fact(ui, "Programs", &row.entry.bin);
            if let Loadable::Ready(info) = &row.info
                && !info.older
            {
                let commit = info.commit.as_deref().unwrap_or("not from git");
                fact(
                    ui,
                    "Built from",
                    &format!("commit {commit}, with Rust {}", info.rustc),
                );
            }
            match row.state {
                EngineState::NotBuilt => {
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new(
                            "Its programs are not in that folder yet. Build it to use it.",
                        )
                        .color(theme::WARNING),
                    );
                }
                EngineState::Missing => {
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new(
                            "The checkout is not there any more. Remove it, or add it again \
                             where it is now.",
                        )
                        .color(theme::ERROR),
                    );
                }
                EngineState::Ready => {}
            }
            if selected {
                self.findings(ui, &id);
            }
        });
    }

    /// The doctor's report for the selected engine.
    fn findings(&mut self, ui: &mut egui::Ui, id: &str) {
        let report = match self.model.doctor.get(id) {
            None | Some(Loadable::NotAsked) => return,
            Some(Loadable::Loading) => {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    caption(
                        ui,
                        "Checking this machine… (looking for the GPU takes a moment)",
                    );
                });
                return;
            }
            Some(Loadable::Failed(why)) => {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(why).color(theme::WARNING));
                return;
            }
            Some(Loadable::Ready(report)) => report.clone(),
        };
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);
        let missing = report
            .findings
            .iter()
            .filter(|finding| finding.status == Status::Missing)
            .count();
        let summary = if report.ok {
            "Everything this engine needs is here.".to_owned()
        } else {
            format!(
                "{missing} thing{} this engine needs {} missing.",
                if missing == 1 { "" } else { "s" },
                if missing == 1 { "is" } else { "are" }
            )
        };
        ui.label(
            egui::RichText::new(summary)
                .font(theme::semibold(12.5))
                .color(if report.ok { theme::OK } else { theme::ERROR }),
        );
        ui.add_space(2.0);
        for finding in &report.findings {
            self.finding(ui, id, finding);
        }
    }

    fn finding(&mut self, ui: &mut egui::Ui, id: &str, finding: &Finding) {
        let color = match finding.status {
            Status::Ok => theme::OK,
            Status::Warning => theme::WARNING,
            Status::Missing => theme::ERROR,
        };
        ui.horizontal_top(|ui| {
            ui.add_space(2.0);
            ui.allocate_ui_with_layout(
                egui::vec2(12.0, theme::ROW),
                Layout::left_to_right(Align::Center),
                |ui| widgets::dot(ui, color),
            );
            ui.allocate_ui_with_layout(
                egui::vec2(132.0, theme::ROW),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.label(egui::RichText::new(&finding.title).color(theme::TEXT));
                },
            );
            ui.vertical(|ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&finding.detail).color(theme::TEXT_SECONDARY),
                    )
                    .wrap(),
                );
                if !finding.fix.is_empty() {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("Fix: {}", finding.fix))
                                .size(12.0)
                                .color(theme::TEXT_TERTIARY),
                        )
                        .wrap(),
                    );
                }
                // The two optional libraries the engine's own scripts fetch.
                if cfg!(windows)
                    && finding.status != Status::Ok
                    && matches!(finding.id.as_str(), "dxc" | "agility")
                    && widgets::button(ui, Some(Icon::Cloud), "Fetch it", ButtonKind::Normal)
                        .clicked()
                {
                    self.dialog = Some(Dialog::Fetch {
                        id: id.to_owned(),
                        what: finding.id.clone(),
                    });
                }
            });
        });
    }
}
