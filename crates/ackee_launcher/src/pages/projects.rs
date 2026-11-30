//! The Projects page: every project the launcher knows, as cards or as rows.
//!
//! A card says what the project is (its picture, title, folder, language, whether it is 2D or
//! 3D, its engine) and what stands between it and opening, with the one button that deals with
//! that. Only the cards on screen are drawn, so a list of hundreds scrolls like a list of ten.

use ackee_launcher_core::Space;
use ackee_ui_kit::icons::{self, Icon};
use ackee_ui_kit::theme;
use ackee_ui_kit::widgets::{self, ButtonKind};
use egui::{Align, Layout, Rect, Sense, Vec2, vec2};

use crate::app::{LauncherApp, Page, PickFor, caption, heading, language_color, language_label};
use crate::model::{CardState, ProjectCard, SortBy};
use crate::thumbs::cover_uv;

const CARD: Vec2 = vec2(232.0, 258.0);
const PICTURE_HEIGHT: f32 = 122.0;
const GAP: f32 = 12.0;
const ROW_HEIGHT: f32 = 46.0;

/// What a card's buttons ask for. Collected while the cards are drawn and done afterwards,
/// when nothing is borrowing the list.
enum Action {
    Open(String),
    Run(String),
    Reveal(String),
    Pin(String, bool),
    Remove(String),
    Retarget(String, String),
    AddEngine(String),
    GoToEngines(Option<String>),
}

/// How long ago `then` was, in the words a list uses.
pub(crate) fn ago(now: u64, then: u64) -> String {
    if then == 0 {
        return "never opened".to_owned();
    }
    let seconds = now.saturating_sub(then);
    let plural =
        |count: u64, unit: &str| format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" });
    match seconds {
        0..60 => "just now".to_owned(),
        60..3_600 => plural(seconds / 60, "minute"),
        3_600..86_400 => plural(seconds / 3_600, "hour"),
        86_400..2_592_000 => plural(seconds / 86_400, "day"),
        2_592_000..31_536_000 => plural(seconds / 2_592_000, "month"),
        _ => plural(seconds / 31_536_000, "year"),
    }
}

/// What a card says when it cannot simply be opened.
fn trouble(state: &CardState) -> Option<String> {
    Some(match state {
        CardState::Ready => return None,
        CardState::Missing => "Its folder is not there any more.".to_owned(),
        CardState::Unreadable(why) => why.clone(),
        CardState::EngineUnregistered { root } => {
            format!("Its engine is not on the Engines page: {root}")
        }
        CardState::EngineMissing { root } => format!("Its engine has moved or gone: {root}"),
        CardState::EngineNotBuilt { engine } => format!("Engine {engine} is not built yet."),
        CardState::NoEngine => "There is no engine to open it with.".to_owned(),
    })
}

impl LauncherApp {
    pub(crate) fn projects_page(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            heading(ui, "Projects");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::button(ui, Some(Icon::Plus), "New project", ButtonKind::Accent)
                    .clicked()
                {
                    self.page = Page::NewProject;
                }
                if widgets::button(ui, Some(Icon::Folder), "Add existing", ButtonKind::Normal)
                    .on_hover_text("Put a project you already have on this list")
                    .clicked()
                {
                    let start = self.somewhere();
                    self.pick(
                        "Add a project",
                        "Add this project",
                        &start,
                        PickFor::AddProject,
                    );
                }
                if widgets::button(ui, Some(Icon::Search), "Scan a folder", ButtonKind::Quiet)
                    .on_hover_text("Add every project under a folder, up to three folders down")
                    .clicked()
                {
                    let start = self.somewhere();
                    self.pick(
                        "Scan a folder for projects",
                        "Scan this folder",
                        &start,
                        PickFor::ScanFolder,
                    );
                }
            });
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            widgets::filter_field(ui, &mut self.projects.query, "Search projects", 260.0);
            ui.add_space(6.0);
            widgets::segmented(
                ui,
                &mut self.projects.sort,
                &[(SortBy::Recent, "Recent"), (SortBy::Title, "Name")],
            );
            widgets::segmented(
                ui,
                &mut self.projects.rows,
                &[(false, "Grid"), (true, "Rows")],
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let count = self.model.projects.len();
                caption(
                    ui,
                    format!("{count} project{}", if count == 1 { "" } else { "s" }),
                );
            });
        });
        ui.add_space(12.0);

        if self.model.projects.is_empty() {
            widgets::empty_state(
                ui,
                Icon::Cube,
                "No projects yet",
                "Make one with New project, or add one you already have.",
            );
            return;
        }
        let shown = self.model.visible(&self.projects.query, self.projects.sort);
        if shown.is_empty() {
            widgets::empty_state(
                ui,
                Icon::Search,
                "Nothing matches",
                "No project's title, name or folder holds those words.",
            );
            return;
        }

        let mut actions = Vec::new();
        let now = ackee_launcher_core::now();
        if self.projects.rows {
            self.projects_scroll_area()
                .show_rows(ui, ROW_HEIGHT, shown.len(), |ui, range| {
                    for &index in &shown[range] {
                        self.project_row(ui, index, now, &mut actions);
                    }
                });
        } else {
            let columns = (((ui.available_width() + GAP) / (CARD.x + GAP)).floor() as usize).max(1);
            let rows = shown.len().div_ceil(columns);
            self.projects_scroll_area().show_rows(
                ui,
                CARD.y + GAP - ui.spacing().item_spacing.y,
                rows,
                |ui, range| {
                    for row in range {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = GAP;
                            for &index in shown.iter().skip(row * columns).take(columns) {
                                self.project_card(ui, index, now, &mut actions);
                            }
                        });
                        ui.add_space(GAP - ui.spacing().item_spacing.y);
                    }
                },
            );
        }
        for action in actions {
            self.act(action);
        }
    }

    /// The list's scroll area, scrolled to where a measurement put it if one did.
    fn projects_scroll_area(&self) -> egui::ScrollArea {
        let area = egui::ScrollArea::vertical().auto_shrink(false);
        match self.projects.scroll {
            Some(offset) => area.vertical_scroll_offset(offset),
            None => area,
        }
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Open(path) => self.open(&path),
            Action::Run(path) => {
                let ran = self.model.run_project(&path);
                self.started(ran);
            }
            Action::Reveal(path) => self.model.reveal_project(&path),
            Action::Pin(path, pinned) => self.model.pin_project(&path, pinned),
            Action::Remove(path) => self.model.remove_project(&path),
            Action::Retarget(path, engine) => self.model.retarget_project(&path, &engine),
            Action::AddEngine(root) => {
                self.model.add_engine(std::path::Path::new(&root), None, "");
            }
            Action::GoToEngines(engine) => {
                self.page = Page::Engines;
                if engine.is_some() {
                    self.engines.selected = engine;
                }
            }
        }
    }

    /// The picture at the top of a card, or the stand-in for one.
    fn picture(
        &mut self,
        ui: &egui::Ui,
        card: &ProjectCard,
        rect: Rect,
        radius: egui::CornerRadius,
    ) {
        let painter = ui.painter();
        painter.rect_filled(rect, radius, theme::INSET);
        let texture = card
            .info
            .thumbnail
            .as_deref()
            .and_then(|path| self.thumbs.get(ui.ctx(), path));
        match texture {
            Some(texture) => {
                let uv = cover_uv(texture.size_vec2(), rect.size());
                egui::Image::new((texture.id(), rect.size()))
                    .uv(uv)
                    .corner_radius(radius)
                    .paint_at(ui, rect);
            }
            None => {
                // No picture yet: the mark of its language, large and quiet.
                let icon = match card.info.language.as_str() {
                    "graph" => Icon::Graph,
                    "cpp" | "rust" => Icon::Code,
                    _ => Icon::Cube,
                };
                icons::paint(
                    painter,
                    Rect::from_center_size(rect.center(), Vec2::splat(34.0)),
                    icon,
                    theme::LINE,
                );
            }
        }
    }

    /// The small tags under a title: language, 2D or 3D, engine.
    fn tags(&self, ui: &mut egui::Ui, card: &ProjectCard) {
        ui.spacing_mut().item_spacing.x = 5.0;
        if !card.info.language.is_empty() {
            widgets::badge(
                ui,
                language_label(&card.info.language),
                language_color(&card.info.language),
            );
        }
        if let Some(space) = card.info.space {
            let label = match space {
                Space::TwoD => "2D",
                Space::ThreeD => "3D",
            };
            widgets::badge(ui, label, theme::TEXT_TERTIARY);
        }
        if let Some(row) = card.engine.as_deref().and_then(|id| self.model.engine(id)) {
            let text = match row.version() {
                Some(version) => format!("{} · {version}", row.entry.title()),
                None => row.entry.title().to_owned(),
            };
            ui.add(
                egui::Label::new(
                    egui::RichText::new(text)
                        .size(11.5)
                        .color(theme::TEXT_TERTIARY),
                )
                .truncate(),
            );
        }
    }

    /// The one button a card leads with: Open, or what deals with why it cannot open.
    fn main_button(&self, ui: &mut egui::Ui, card: &ProjectCard, actions: &mut Vec<Action>) {
        let path = card.entry.path.clone();
        if card.job.is_some() && !card.open {
            ui.spinner();
            caption(ui, "Working…");
            return;
        }
        if card.open {
            if widgets::button(ui, Some(Icon::Eye), "Bring forward", ButtonKind::Normal)
                .on_hover_text("It is open in an editor: bring that window to the front")
                .clicked()
            {
                actions.push(Action::Open(path));
            }
            return;
        }
        match &card.state {
            CardState::Ready => {
                if widgets::button(ui, None, "Open", ButtonKind::Accent)
                    .on_hover_text("Build its module and open it in the editor")
                    .clicked()
                {
                    actions.push(Action::Open(path));
                }
            }
            CardState::Missing => {
                if widgets::button(ui, Some(Icon::Trash), "Remove", ButtonKind::Normal)
                    .on_hover_text("Take it off the list")
                    .clicked()
                {
                    actions.push(Action::Remove(path));
                }
            }
            CardState::Unreadable(_) => {
                if widgets::button(ui, Some(Icon::Folder), "Show folder", ButtonKind::Normal)
                    .clicked()
                {
                    actions.push(Action::Reveal(path));
                }
            }
            CardState::EngineUnregistered { root } => {
                if widgets::button(ui, Some(Icon::Plus), "Add its engine", ButtonKind::Accent)
                    .on_hover_text(format!("List the engine at {root}"))
                    .clicked()
                {
                    actions.push(Action::AddEngine(root.clone()));
                }
            }
            CardState::EngineMissing { .. } => {
                let response =
                    widgets::button(ui, Some(Icon::Link), "Point at…", ButtonKind::Accent)
                        .on_hover_text("Build it against an engine that is here");
                egui::Popup::menu(&response).show(|ui| {
                    self.engine_choices(ui, &path, actions);
                });
            }
            CardState::EngineNotBuilt { engine } => {
                if widgets::button(ui, Some(Icon::Wrench), "Build engine", ButtonKind::Accent)
                    .clicked()
                {
                    actions.push(Action::GoToEngines(Some(engine.clone())));
                }
            }
            CardState::NoEngine => {
                if widgets::button(ui, Some(Icon::Plus), "Add an engine", ButtonKind::Accent)
                    .clicked()
                {
                    actions.push(Action::GoToEngines(None));
                }
            }
        }
    }

    /// The engines a project can be pointed at, as menu entries.
    fn engine_choices(&self, ui: &mut egui::Ui, path: &str, actions: &mut Vec<Action>) {
        if self.model.engines.is_empty() {
            ui.label("No engines are listed yet.");
        }
        for row in &self.model.engines {
            let label = match row.version() {
                Some(version) => format!("{} ({version})", row.entry.title()),
                None => row.entry.title().to_owned(),
            };
            if ui.button(label).clicked() {
                actions.push(Action::Retarget(path.to_owned(), row.entry.id.clone()));
                ui.close();
            }
        }
    }

    /// The `...` of a card: everything that is not its main button.
    fn more(&self, ui: &mut egui::Ui, card: &ProjectCard, actions: &mut Vec<Action>) {
        let path = card.entry.path.clone();
        let present = !matches!(card.state, CardState::Missing);
        widgets::kebab_menu(ui, |ui| {
            if ui
                .add_enabled(card.state == CardState::Ready, egui::Button::new("Run"))
                .on_hover_text("Build it and play it in the player")
                .clicked()
            {
                actions.push(Action::Run(path.clone()));
                ui.close();
            }
            if ui
                .add_enabled(present, egui::Button::new("Show in folder"))
                .clicked()
            {
                actions.push(Action::Reveal(path.clone()));
                ui.close();
            }
            let pin = if card.entry.pinned {
                "Unpin"
            } else {
                "Pin to the top"
            };
            if ui.button(pin).clicked() {
                actions.push(Action::Pin(path.clone(), !card.entry.pinned));
                ui.close();
            }
            if present {
                ui.menu_button("Point at engine", |ui| {
                    self.engine_choices(ui, &path, actions);
                });
            }
            ui.separator();
            if ui
                .button("Remove from the list")
                .on_hover_text("Its files are not touched")
                .clicked()
            {
                actions.push(Action::Remove(path.clone()));
                ui.close();
            }
        });
    }

    fn project_card(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        now: u64,
        actions: &mut Vec<Action>,
    ) {
        let card = self.model.projects[index].clone();
        let (rect, response) = ui.allocate_exact_size(CARD, Sense::hover());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let radius = egui::CornerRadius::same(6);
        let hovered = response.hovered() || ui.rect_contains_pointer(rect);
        ui.painter().rect_filled(
            rect,
            radius,
            if hovered {
                theme::RAISED
            } else {
                theme::HEADER
            },
        );
        let picture = Rect::from_min_size(rect.min, vec2(rect.width(), PICTURE_HEIGHT));
        self.picture(
            ui,
            &card,
            picture,
            egui::CornerRadius {
                nw: 6,
                ne: 6,
                sw: 0,
                se: 0,
            },
        );
        if card.entry.pinned {
            icons::paint(
                ui.painter(),
                Rect::from_center_size(picture.left_top() + vec2(14.0, 14.0), Vec2::splat(13.0)),
                Icon::Bookmark,
                theme::ACCENT,
            );
        }
        if card.open {
            let badge =
                Rect::from_min_size(picture.right_top() + vec2(-52.0, 8.0), vec2(44.0, 18.0));
            ui.painter()
                .rect_filled(badge, egui::CornerRadius::same(9), theme::PLAY);
            ui.painter().text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                "OPEN",
                theme::semibold(10.5),
                theme::ON_PLAY,
            );
        }
        ui.painter().rect_stroke(
            rect,
            radius,
            egui::Stroke::new(
                1.0,
                if hovered {
                    theme::LINE
                } else {
                    theme::LINE_SOFT
                },
            ),
            egui::StrokeKind::Inside,
        );

        let body = Rect::from_min_max(
            picture.left_bottom() + vec2(10.0, 8.0),
            rect.max - vec2(10.0, 9.0),
        );
        let mut body_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body)
                .layout(Layout::top_down(Align::Min)),
        );
        let ui = &mut body_ui;
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.add(
            egui::Label::new(
                egui::RichText::new(&card.info.title)
                    .font(theme::semibold(13.5))
                    .color(theme::TEXT),
            )
            .truncate(),
        );
        ui.add(
            egui::Label::new(
                egui::RichText::new(&card.entry.path)
                    .size(11.5)
                    .color(theme::TEXT_TERTIARY),
            )
            .truncate(),
        )
        .on_hover_text(&card.entry.path);
        ui.horizontal(|ui| self.tags(ui, &card));
        match trouble(&card.state) {
            Some(text) => {
                ui.add(
                    egui::Label::new(egui::RichText::new(&text).size(11.5).color(theme::WARNING))
                        .truncate(),
                )
                .on_hover_text(text);
            }
            None => caption(ui, ago(now, card.entry.last_opened)),
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.horizontal(|ui| {
                self.main_button(ui, &card, actions);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.more(ui, &card, actions);
                });
            });
        });
    }

    fn project_row(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        now: u64,
        actions: &mut Vec<Action>,
    ) {
        let card = self.model.projects[index].clone();
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
        if !ui.is_rect_visible(rect) {
            return;
        }
        if response.hovered() || ui.rect_contains_pointer(rect) {
            ui.painter()
                .rect_filled(rect, egui::CornerRadius::same(theme::RADIUS), theme::RAISED);
        }
        let picture = Rect::from_min_size(rect.min + vec2(6.0, 5.0), vec2(64.0, 36.0));
        self.picture(ui, &card, picture, egui::CornerRadius::same(3));
        let rest = Rect::from_min_max(
            egui::pos2(picture.right() + 10.0, rect.top()),
            rect.max - vec2(6.0, 0.0),
        );
        let mut row_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rest)
                .layout(Layout::left_to_right(Align::Center)),
        );
        let ui = &mut row_ui;
        ui.allocate_ui_with_layout(
            vec2((rest.width() * 0.34).max(160.0), ROW_HEIGHT),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_min_width(ui.available_width());
                ui.add_space(6.0);
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.horizontal(|ui| {
                    if card.entry.pinned {
                        widgets::icon(ui, Icon::Bookmark, theme::ACCENT);
                    }
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&card.info.title)
                                .font(theme::semibold(13.0))
                                .color(theme::TEXT),
                        )
                        .truncate(),
                    );
                });
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&card.entry.path)
                            .size(11.5)
                            .color(theme::TEXT_TERTIARY),
                    )
                    .truncate(),
                )
                .on_hover_text(&card.entry.path);
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            self.more(ui, &card, actions);
            self.main_button(ui, &card, actions);
            ui.add_space(8.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                self.tags(ui, &card);
                ui.add_space(6.0);
                match trouble(&card.state) {
                    Some(text) => {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&text).size(11.5).color(theme::WARNING),
                            )
                            .truncate(),
                        )
                        .on_hover_text(text);
                    }
                    None if card.open => {
                        widgets::badge(ui, "OPEN", theme::OK);
                    }
                    None => caption(ui, ago(now, card.entry.last_opened)),
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_said_the_way_a_list_says_them() {
        let now = 1_000_000_000;
        assert_eq!(ago(now, 0), "never opened");
        assert_eq!(ago(now, now), "just now");
        assert_eq!(ago(now, now - 59), "just now");
        assert_eq!(ago(now, now - 60), "1 minute ago");
        assert_eq!(ago(now, now - 3 * 3_600), "3 hours ago");
        assert_eq!(ago(now, now - 86_400), "1 day ago");
        assert_eq!(ago(now, now - 40 * 86_400), "1 month ago");
        assert_eq!(ago(now, now - 800 * 86_400), "2 years ago");
        assert_eq!(ago(now, now + 500), "just now", "a clock that went back");
    }

    #[test]
    fn a_card_that_can_open_says_nothing_and_the_rest_say_why() {
        assert_eq!(trouble(&CardState::Ready), None);
        for state in [
            CardState::Missing,
            CardState::Unreadable("invalid `ackee.toml`".into()),
            CardState::EngineUnregistered {
                root: "D:/e".into(),
            },
            CardState::EngineMissing {
                root: "D:/e".into(),
            },
            CardState::EngineNotBuilt {
                engine: "main".into(),
            },
            CardState::NoEngine,
        ] {
            assert!(!trouble(&state).unwrap().is_empty(), "{state:?}");
        }
    }
}
