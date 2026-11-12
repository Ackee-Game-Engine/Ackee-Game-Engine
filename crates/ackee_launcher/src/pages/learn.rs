//! The Learn page: the first steps, and the way into the book.
//!
//! Nothing here needs the network. A link opens the copy of the book built beside the engine
//! where there is one, and its source on the engine's repository otherwise.

use std::path::PathBuf;

use ackee_launcher_core::actions;
use ackee_ui_kit::icons::Icon;
use ackee_ui_kit::theme;
use ackee_ui_kit::widgets::{self, ButtonKind};

use crate::app::{LauncherApp, Page, caption, heading};

/// The first steps, in order: what to do, why, and where the button goes.
const STEPS: &[(&str, &str, &str, Step)] = &[
    (
        "Check your machine",
        "The engine needs Rust, the C++ build tools and CMake. The Engines page has each \
         engine's own check, with how to fix what is missing.",
        "Open Engines",
        Step::Go(Page::Engines),
    ),
    (
        "Play a sample",
        "The samples are small games and scenes that come with the engine. Playing one builds \
         it first, which also proves the toolchain works.",
        "Open Samples",
        Step::Go(Page::Samples),
    ),
    (
        "Make your first game",
        "Start from a small finished game (a shooter, a third-person game, a top-down arena or \
         co-op survival) in C++, Rust or graphs, or from a blank project.",
        "New Project",
        Step::Go(Page::NewProject),
    ),
    (
        "Change it",
        "The book's \"Your first game\" walks through changing a template: its gameplay, its \
         level, its animation, its UI and its sound.",
        "Read \"Your first game\"",
        Step::Book("first-game/index.md"),
    ),
    (
        "Write a component",
        "A component is the unit of gameplay: a few fields and the functions the engine calls. \
         The book builds one from nothing.",
        "Read \"Your first component\"",
        Step::Book("first-component.md"),
    ),
];

#[derive(Debug, Clone, Copy)]
enum Step {
    Go(Page),
    Book(&'static str),
}

/// More of the book, by what a developer goes looking for.
const TOPICS: &[(&str, &str)] = &[
    ("The editor", "editor.md"),
    ("Scenes and prefabs", "scenes.md"),
    ("The gameplay API", "gameplay-api.md"),
    ("Input", "input.md"),
    ("Physics", "physics.md"),
    ("Packaging a game", "packaging.md"),
    ("The command-line tool", "reference/cli.md"),
    ("Project files", "reference/project-files.md"),
    ("The launcher", "launcher.md"),
];

impl LauncherApp {
    /// Opens a page of the book: the built copy beside the default engine, or its source.
    fn open_book(&mut self, page: &str) {
        let root = self
            .model
            .default_engine()
            .map(|row| PathBuf::from(&row.entry.root));
        let opened = actions::open(&actions::book_page(root.as_deref(), page));
        self.started(opened);
    }

    pub(crate) fn learn_page(&mut self, ui: &mut egui::Ui) {
        heading(ui, "Learn");
        caption(ui, "The first steps with Ackee, and where to read more.");
        ui.add_space(10.0);
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                for (number, (title, text, button, step)) in STEPS.iter().enumerate() {
                    egui::Frame::NONE
                        .fill(theme::HEADER)
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                widgets::badge(ui, &(number + 1).to_string(), theme::ACCENT);
                                ui.label(
                                    egui::RichText::new(*title)
                                        .font(theme::semibold(13.5))
                                        .color(theme::TEXT),
                                );
                            });
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(*text).color(theme::TEXT_SECONDARY),
                                )
                                .wrap(),
                            );
                            ui.add_space(4.0);
                            let (icon, kind) = match step {
                                Step::Go(_) => (None, ButtonKind::Normal),
                                Step::Book(_) => (Some(Icon::Bookmark), ButtonKind::Normal),
                            };
                            if widgets::button(ui, icon, button, kind).clicked() {
                                match step {
                                    Step::Go(page) => self.page = *page,
                                    Step::Book(page) => self.open_book(page),
                                }
                            }
                        });
                    ui.add_space(8.0);
                }
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("More in the book")
                        .font(theme::semibold(13.5))
                        .color(theme::TEXT),
                );
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    for (title, page) in TOPICS {
                        if ui.link(*title).clicked() {
                            self.open_book(page);
                        }
                        ui.add_space(8.0);
                    }
                });
                ui.add_space(8.0);
                caption(
                    ui,
                    "Links open the book built beside the engine (mdbook build docs/book) where \
                     there is one, and its source on the engine's repository otherwise.",
                );
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every page the Learn page links to is a page of the book, except the launcher's own,
    /// which Phase 93i adds.
    #[test]
    fn every_link_is_a_page_of_the_book() {
        let book = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/book/src");
        let pages = STEPS
            .iter()
            .filter_map(|(_, _, _, step)| match step {
                Step::Book(page) => Some(*page),
                Step::Go(_) => None,
            })
            .chain(TOPICS.iter().map(|(_, page)| *page));
        for page in pages {
            assert!(book.join(page).is_file(), "{page} is in the book");
        }
    }
}
