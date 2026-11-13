//! The launcher's window: a sidebar of pages, the page, the output of whatever is running, and
//! the dialogs. Everything it shows comes from [`Model`], and every button calls it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use ackee_launcher_core::job::JobState;
use ackee_launcher_core::{AfterOpen, Registry};
use ackee_ui_kit::icons::{self, Icon};
use ackee_ui_kit::shell::{ShellApp, ShellFrame};
use ackee_ui_kit::theme;
use ackee_ui_kit::widgets::{self, ButtonKind};

use crate::model::{Model, Opened, SortBy};
use crate::picker::{FolderPicker, Picked};
use crate::thumbs::Thumbs;

/// The launcher's pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Projects,
    NewProject,
    Engines,
    Samples,
    Learn,
}

impl Page {
    pub const ALL: [Self; 5] = [
        Self::Projects,
        Self::NewProject,
        Self::Engines,
        Self::Samples,
        Self::Learn,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Projects => "Projects",
            Self::NewProject => "New Project",
            Self::Engines => "Engines",
            Self::Samples => "Samples",
            Self::Learn => "Learn",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Projects => Icon::Grid,
            Self::NewProject => Icon::Plus,
            Self::Engines => Icon::Wrench,
            Self::Samples => Icon::Cube,
            Self::Learn => Icon::Bookmark,
        }
    }

    /// What `--page` takes: `projects`, `new`, `engines`, `samples`, `learn`.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "projects" => Some(Self::Projects),
            "new" | "new-project" => Some(Self::NewProject),
            "engines" => Some(Self::Engines),
            "samples" => Some(Self::Samples),
            "learn" => Some(Self::Learn),
            _ => None,
        }
    }
}

/// What the folder being picked is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PickFor {
    AddProject,
    ScanFolder,
    AddEngine,
    NewProjectParent,
    CopySample {
        engine: String,
        sample: String,
        language: String,
    },
}

/// A question the launcher is waiting on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Dialog {
    /// The project was saved by a newer engine than the one that would open it.
    NewerEngine {
        path: String,
        title: String,
        saved_by: String,
        engine: String,
    },
    RemoveEngine {
        id: String,
        title: String,
    },
    /// Fetching one of Microsoft's optional libraries, with what that means.
    Fetch {
        id: String,
        what: String,
    },
    /// The folder a copied sample goes in has been picked; its name is being typed.
    NameCopy {
        engine: String,
        sample: String,
        language: String,
        parent: PathBuf,
        folder: String,
    },
}

#[derive(Debug, Default)]
pub(crate) struct ProjectsState {
    pub query: String,
    pub sort: SortBy,
    /// Rows instead of the grid of cards.
    pub rows: bool,
    /// Where the list is scrolled to, when something other than the developer scrolls it: the
    /// measurement that times a long list.
    pub scroll: Option<f32>,
}

#[derive(Debug, Default)]
pub(crate) struct NewProjectState {
    /// The engine that will make it; `None` until the default is known.
    pub engine: Option<String>,
    /// The chosen template's name; empty is the blank project.
    pub template: String,
    pub language: String,
    pub title: String,
    pub name: String,
    /// Whether the developer typed the name, so the title no longer writes it.
    pub name_edited: bool,
    pub parent: String,
    pub open_after: bool,
    /// Why the last Create was refused.
    pub problem: Option<String>,
    /// The graphics the project starts with: a value for each of the engine's switches, or
    /// `None` to leave each scene as the template set it up.
    pub graphics: Option<Vec<u32>>,
}

#[derive(Debug, Default)]
pub(crate) struct EnginesState {
    /// The engine whose details and findings are shown.
    pub selected: Option<String>,
    /// Build as release instead of debug.
    pub release: bool,
}

#[derive(Debug, Default)]
pub(crate) struct SamplesState {
    pub engine: Option<String>,
    pub query: String,
    /// The language chosen for each sample that is in several.
    pub language: BTreeMap<String, String>,
}

/// The launcher, as the shell draws it.
pub struct LauncherApp {
    pub model: Model,
    pub page: Page,
    pub(crate) thumbs: Thumbs,
    pub(crate) picker: Option<(FolderPicker, PickFor)>,
    pub(crate) dialog: Option<Dialog>,
    pub(crate) projects: ProjectsState,
    pub(crate) new_project: NewProjectState,
    pub(crate) engines: EnginesState,
    pub(crate) samples: SamplesState,
    /// Whether the output of the latest job is shown.
    output_open: bool,
    /// Whether the window had the keyboard last frame.
    focused: bool,
    /// The project whose editor the launcher is waiting to see open, to then do what the
    /// "after opening" setting says.
    opening: Option<String>,
}

impl std::fmt::Debug for LauncherApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LauncherApp")
            .field("page", &self.page)
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

/// The launcher's lists, being read on another thread while the window opens.
#[derive(Debug)]
pub struct Preload {
    model: std::thread::JoinHandle<Model>,
    /// Where the model's waker finds the window, once there is one.
    context: Arc<OnceLock<egui::Context>>,
}

/// A screen reader's name for a control the kit paints itself.
pub(crate) fn named(response: egui::Response, name: &str) -> egui::Response {
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    response
}

/// A page's heading.
pub(crate) fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .font(theme::semibold(18.0))
            .color(theme::TEXT),
    );
}

/// A line of quieter text.
pub(crate) fn caption(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(
        egui::RichText::new(text)
            .size(12.0)
            .color(theme::TEXT_TERTIARY),
    );
}

/// The color a language is shown in, as the editor shows it.
pub(crate) fn language_color(language: &str) -> egui::Color32 {
    match language {
        "rust" => theme::RUST,
        "cpp" => theme::BLUE,
        "graph" => theme::GRAPH,
        _ => theme::TEXT_TERTIARY,
    }
}

/// A language as people write it.
pub(crate) fn language_label(language: &str) -> &str {
    match language {
        "rust" => "Rust",
        "cpp" => "C++",
        "graph" => "Graphs",
        other => other,
    }
}

impl LauncherApp {
    /// Starts reading the lists in `registry` on another thread. A program calls this first
    /// thing, opens its window, and hands the result to [`LauncherApp::from_preload`]: reading
    /// a long list of projects then overlaps opening the GPU device, which is most of the
    /// launcher's start, and adds nothing to it.
    pub fn preload(registry: Registry) -> Preload {
        let context: Arc<OnceLock<egui::Context>> = Arc::default();
        let waker = {
            let context = context.clone();
            // There is no window to wake until there is one; `from_preload` asks for a frame
            // itself, for whatever arrived before.
            Arc::new(move || {
                if let Some(context) = context.get() {
                    context.request_repaint();
                }
            })
        };
        let model = std::thread::spawn(move || {
            let mut model = Model::load(registry, waker);
            // The first time, on a machine with no engines listed: the engine this launcher
            // was built with is right beside it.
            if let Ok(exe) = std::env::current_exe()
                && let Some(dir) = exe.parent()
            {
                model.adopt_engine_beside(dir);
            }
            model
        });
        Preload { model, context }
    }

    /// The launcher on lists that [`LauncherApp::preload`] started reading.
    pub fn from_preload(context: &egui::Context, preload: Preload) -> Self {
        let _ = preload.context.set(context.clone());
        let model = preload
            .model
            .join()
            .expect("reading the lists does not panic");
        context.request_repaint();
        Self::with_model(model)
    }

    /// The launcher on the developer's own lists.
    pub fn new(context: &egui::Context, registry: Registry) -> Self {
        Self::from_preload(context, Self::preload(registry))
    }

    /// Chooses New Project's graphics: a value for each of the engine's switches, as its
    /// preset chips and switches set them.
    pub fn choose_graphics(&mut self, values: Vec<u32>) {
        self.new_project.graphics = Some(values);
    }

    /// Shows the projects as rows, or as the grid of cards.
    pub fn show_rows(&mut self, rows: bool) {
        self.projects.rows = rows;
    }

    /// Scrolls the Projects list to `offset` points from its top.
    pub fn scroll_projects(&mut self, offset: f32) {
        self.projects.scroll = Some(offset);
    }

    /// What the Projects page's search field holds.
    pub fn search_projects(&mut self, query: &str) {
        query.clone_into(&mut self.projects.query);
    }

    /// The launcher on a model made elsewhere: the screenshot tests' way in.
    pub fn with_model(model: Model) -> Self {
        Self {
            model,
            page: Page::default(),
            thumbs: Thumbs::default(),
            picker: None,
            dialog: None,
            projects: ProjectsState::default(),
            new_project: NewProjectState {
                open_after: true,
                ..Default::default()
            },
            engines: EnginesState::default(),
            samples: SamplesState::default(),
            output_open: false,
            focused: false,
            opening: None,
        }
    }

    /// Asks the engines everything the current page will want, and waits for the answers, no
    /// longer than `timeout`. A window never waits like this; a picture of a page, which is
    /// drawn once, does, so that it shows the page and not its spinner.
    pub fn settle(&mut self, timeout: Duration) {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            self.model.poll();
            let engine = self
                .model
                .default_engine()
                .map(|row| row.entry.id.clone())
                .unwrap_or_default();
            match self.page {
                Page::NewProject => self.model.want_templates(&engine),
                Page::Samples => self.model.want_samples(&engine),
                _ => {}
            }
            if !self.model.is_loading() || std::time::Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    // ---- what the pages share ----------------------------------------------------------

    /// Opens a project, asking first where its engine is older than the one that saved it.
    pub(crate) fn open(&mut self, path: &str) {
        let Some(card) = self.model.card(path).cloned() else {
            return;
        };
        match self.model.newer_than_its_engine(&card) {
            Some((saved_by, engine)) if !card.open => {
                self.dialog = Some(Dialog::NewerEngine {
                    path: path.to_owned(),
                    title: card.info.title,
                    saved_by,
                    engine,
                });
            }
            _ => self.open_now(path),
        }
    }

    pub(crate) fn open_now(&mut self, path: &str) {
        match self.model.open_project(path) {
            Ok(Opened::Started(_)) => self.opening = Some(path.to_owned()),
            Ok(Opened::Focused) => {}
            Err(e) => self.fail(e),
        }
    }

    pub(crate) fn fail(&mut self, text: impl Into<String>) {
        self.model.notice = Some(crate::model::Notice {
            text: text.into(),
            error: true,
        });
    }

    /// Starts a job and shows its output if it could not even start.
    pub(crate) fn started<T>(&mut self, result: Result<T, String>) {
        if let Err(e) = result {
            self.fail(e);
        }
    }

    pub(crate) fn pick(&mut self, title: &str, accept: &str, start: &Path, purpose: PickFor) {
        self.picker = Some((FolderPicker::new(title, accept, start), purpose));
    }

    /// Where a folder picker starts when nothing better is known.
    pub(crate) fn somewhere(&self) -> PathBuf {
        self.model.projects_dir()
    }

    /// While a project is opening, the launcher looks for its editor (the one thing it polls
    /// for), and when the editor has the project does what the setting says.
    fn watch_opening(&mut self, frame: &mut ShellFrame) {
        let Some(path) = self.opening.clone() else {
            return;
        };
        self.model.refresh_open();
        match self.model.card(&path) {
            Some(card) if card.open => {
                self.opening = None;
                match self.model.settings.after_open {
                    AfterOpen::Stay => {}
                    AfterOpen::Minimize => frame.minimize(),
                    AfterOpen::Close => frame.close(),
                }
            }
            // Still building.
            Some(card) if card.job.is_some() => frame.repaint_after(Duration::from_millis(500)),
            // The job ended without an editor: the build failed. Its output says why.
            _ => {
                self.opening = None;
                self.output_open = true;
            }
        }
    }

    // ---- the window --------------------------------------------------------------------

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            let (mark, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
            icons::paint_mark(ui.painter(), mark);
            ui.add_space(2.0);
            ui.label(
                egui::RichText::new("Ackee Launcher")
                    .font(theme::semibold(14.5))
                    .color(theme::TEXT),
            );
        });
        ui.add_space(16.0);
        for page in Page::ALL {
            let selected = self.page == page;
            let (rect, response) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::click());
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, page.title())
            });
            let inner = rect.shrink2(egui::vec2(8.0, 1.0));
            let radius = egui::CornerRadius::same(theme::RADIUS);
            if selected {
                ui.painter().rect_filled(inner, radius, theme::ACCENT_TINT);
            } else if response.hovered() || response.has_focus() {
                ui.painter().rect_filled(inner, radius, theme::HOVER);
            }
            let color = if selected {
                theme::ACCENT
            } else {
                theme::TEXT_SECONDARY
            };
            icons::paint(
                ui.painter(),
                egui::Rect::from_center_size(
                    egui::pos2(inner.left() + 18.0, inner.center().y),
                    egui::Vec2::splat(15.0),
                ),
                page.icon(),
                color,
            );
            ui.painter().text(
                egui::pos2(inner.left() + 36.0, inner.center().y),
                egui::Align2::LEFT_CENTER,
                page.title(),
                if selected {
                    theme::semibold(13.0)
                } else {
                    egui::FontId::proportional(13.0)
                },
                if selected { theme::TEXT } else { color },
            );
            if response.clicked() {
                self.page = page;
            }
        }
        // The engine new projects use, at the foot of the sidebar.
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.add_space(12.0);
            let (text, detail) = match self.model.default_engine() {
                Some(row) => (
                    row.entry.title().to_owned(),
                    match row.version() {
                        Some(version) => format!("Engine {version}"),
                        None => row.state.name().replace('_', " "),
                    },
                ),
                None => ("No engine yet".to_owned(), "Add one on Engines".to_owned()),
            };
            let mut after_open = None;
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                caption(ui, detail);
                // The launcher's one setting, in the corner where settings are looked for.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(8.0);
                    widgets::kebab_menu(ui, |ui| {
                        ui.label(
                            egui::RichText::new("After a project opens")
                                .color(theme::TEXT_TERTIARY),
                        );
                        for (value, label) in [
                            (AfterOpen::Stay, "Keep the launcher open"),
                            (AfterOpen::Minimize, "Minimize the launcher"),
                            (AfterOpen::Close, "Close the launcher"),
                        ] {
                            let chosen = self.model.settings.after_open == value;
                            if ui.radio(chosen, label).clicked() {
                                after_open = Some(value);
                                ui.close();
                            }
                        }
                    });
                });
            });
            if let Some(after_open) = after_open {
                self.model.set_after_open(after_open);
            }
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(text)
                            .size(12.5)
                            .color(theme::TEXT_SECONDARY),
                    )
                    .truncate(),
                );
            });
        });
    }

    /// What the last action came to, across the top of the page until it is dismissed.
    fn notice(&mut self, ui: &mut egui::Ui) {
        let Some(notice) = self.model.notice.clone() else {
            return;
        };
        let (fill, color, icon) = if notice.error {
            (theme::RAISED, theme::ERROR, Icon::Warning)
        } else {
            (theme::RAISED, theme::OK, Icon::Check)
        };
        egui::Frame::NONE
            .fill(fill)
            .corner_radius(egui::CornerRadius::same(theme::RADIUS))
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    widgets::icon(ui, icon, color);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if named(
                            widgets::icon_button(ui, Icon::Close, "Dismiss"),
                            "Dismiss this message",
                        )
                        .clicked()
                        {
                            self.model.notice = None;
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&notice.text).color(theme::TEXT),
                                )
                                .wrap(),
                            );
                        });
                    });
                });
            });
        ui.add_space(8.0);
    }

    /// The latest job: one line that says how it stands, and its output when that is open.
    fn output(&mut self, ui: &mut egui::Ui) {
        let Some(tracked) = self.model.latest_job() else {
            return;
        };
        let (id, state, title, count) = (
            tracked.id,
            tracked.job.state(),
            tracked.job.title.clone(),
            tracked.job.line_count(),
        );
        let (color, word) = match state {
            JobState::Running => (theme::BUILD, "running"),
            JobState::Finished { success: true } => (theme::OK, "finished"),
            JobState::Finished { success: false } => (theme::ERROR, "failed"),
            JobState::Cancelled => (theme::WARNING, "stopped"),
        };
        ui.horizontal(|ui| {
            ui.set_height(theme::STRIP);
            let arrow = if self.output_open {
                Icon::Down
            } else {
                Icon::Right
            };
            if named(
                widgets::icon_button(ui, arrow, "Show or hide the output"),
                "Show or hide the output",
            )
            .clicked()
            {
                self.output_open = !self.output_open;
            }
            if state == JobState::Running {
                ui.spinner();
            } else {
                widgets::dot(ui, color);
            }
            ui.label(egui::RichText::new(&title).color(theme::TEXT));
            caption(ui, format!("{word}, {count} lines"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if state == JobState::Running {
                    if widgets::button(ui, Some(Icon::Stop), "Stop", ButtonKind::Normal).clicked() {
                        self.model.cancel_job(id);
                    }
                } else if widgets::button(ui, None, "Clear", ButtonKind::Quiet).clicked() {
                    self.model.clear_finished_jobs();
                    self.output_open = false;
                }
                if widgets::button(ui, Some(Icon::Copy), "Copy", ButtonKind::Quiet).clicked()
                    && let Some(tracked) = self.model.job(id)
                {
                    ui.ctx().copy_text(tracked.job.text());
                }
            });
        });
        if !self.output_open {
            return;
        }
        let Some(tracked) = self.model.job(id) else {
            return;
        };
        let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
        egui::Frame::NONE
            .fill(theme::INSET)
            .inner_margin(6)
            .show(ui, |ui| {
                egui::ScrollArea::both()
                    .auto_shrink(false)
                    .stick_to_bottom(true)
                    .show_rows(ui, row_height, count, |ui, rows| {
                        for line in tracked.job.lines_in(rows) {
                            let color = match theme::Severity::of(&line.text) {
                                theme::Severity::Error => theme::ERROR,
                                theme::Severity::Warning => theme::WARNING,
                                _ if line.error => theme::TEXT_SECONDARY,
                                _ => theme::TEXT_TERTIARY,
                            };
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&line.text).monospace().color(color),
                                )
                                .extend(),
                            );
                        }
                    });
            });
    }

    fn show_picker(&mut self, context: &egui::Context) {
        let Some((mut picker, purpose)) = self.picker.take() else {
            return;
        };
        match picker.show(context) {
            Picked::Open => self.picker = Some((picker, purpose)),
            Picked::Cancelled => {}
            Picked::Chosen(dir) => match purpose {
                PickFor::AddProject => {
                    self.model.add_project(&dir);
                }
                PickFor::ScanFolder => self.model.scan_folder(&dir, 3),
                PickFor::AddEngine => {
                    if let Some(id) = self.model.add_engine(&dir, None, "") {
                        self.engines.selected = Some(id);
                    }
                }
                PickFor::NewProjectParent => {
                    self.new_project.parent = dir.to_string_lossy().into_owned();
                }
                PickFor::CopySample {
                    engine,
                    sample,
                    language,
                } => {
                    self.dialog = Some(Dialog::NameCopy {
                        folder: sample.clone(),
                        engine,
                        sample,
                        language,
                        parent: dir,
                    });
                }
            },
        }
    }

    fn show_dialog(&mut self, context: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        // What the dialog came to: `Some(true)` to go ahead, `Some(false)` to drop it.
        let mut answer: Option<bool> = None;
        egui::Modal::new(egui::Id::new("ackee_launcher_dialog")).show(context, |ui| {
            ui.set_width(440.0);
            let title = |ui: &mut egui::Ui, text: &str| {
                ui.label(
                    egui::RichText::new(text)
                        .font(theme::semibold(15.0))
                        .color(theme::TEXT),
                );
                ui.add_space(6.0);
            };
            let go = match &mut dialog {
                Dialog::NewerEngine {
                    title: project,
                    saved_by,
                    engine,
                    ..
                } => {
                    title(ui, "Saved by a newer engine");
                    ui.label(format!(
                        "{project} was last saved by engine {saved_by}. The engine that would \
                         open it is {engine}, which is older and may not read everything in it."
                    ));
                    "Open anyway"
                }
                Dialog::RemoveEngine { title: engine, .. } => {
                    title(ui, "Remove this engine from the list?");
                    ui.label(format!(
                        "{engine} is taken off the launcher's list. Its files are not touched, \
                         and projects that build against it keep doing so."
                    ));
                    "Remove"
                }
                Dialog::Fetch { what, .. } => {
                    let (name, about) = match what.as_str() {
                        "dxc" => (
                            "the DirectX Shader Compiler libraries",
                            "Microsoft's dxcompiler.dll and dxil.dll, from its NuGet package",
                        ),
                        _ => (
                            "the Agility SDK runtime",
                            "Microsoft's D3D12Core.dll, from its NuGet package",
                        ),
                    };
                    title(ui, &format!("Fetch {name}?"));
                    ui.label(format!(
                        "This runs the engine's own script, which downloads {about} and puts \
                         it beside the engine's programs with Microsoft's licence. The licence \
                         has terms for shipping it with a game: read it before you do."
                    ));
                    "Fetch"
                }
                Dialog::NameCopy {
                    sample,
                    parent,
                    folder,
                    ..
                } => {
                    title(ui, &format!("Copy {sample}"));
                    ui.label(format!(
                        "Into {}, in a new folder called:",
                        parent.display()
                    ));
                    ui.add_space(4.0);
                    ui.add(egui::TextEdit::singleline(folder).desired_width(f32::INFINITY));
                    if parent.join(&*folder).exists() {
                        ui.label(
                            egui::RichText::new("That folder is already there.")
                                .color(theme::WARNING),
                        );
                    }
                    "Copy"
                }
            };
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::button(ui, None, go, ButtonKind::Accent).clicked() {
                    answer = Some(true);
                }
                if widgets::button(ui, None, "Cancel", ButtonKind::Quiet).clicked() {
                    answer = Some(false);
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                answer = Some(false);
            }
        });
        match answer {
            None => self.dialog = Some(dialog),
            Some(false) => {}
            Some(true) => match dialog {
                Dialog::NewerEngine { path, .. } => self.open_now(&path),
                Dialog::RemoveEngine { id, .. } => {
                    self.model.remove_engine(&id);
                    self.engines.selected = None;
                }
                Dialog::Fetch { id, what } => {
                    let fetched = self.model.fetch_optional(&id, &what);
                    self.output_open = true;
                    self.started(fetched);
                }
                Dialog::NameCopy {
                    engine,
                    sample,
                    language,
                    parent,
                    folder,
                } => {
                    let copied = self
                        .model
                        .copy_sample(&engine, &sample, &language, &parent, &folder);
                    self.started(copied);
                }
            },
        }
    }
}

impl ShellApp for LauncherApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut ShellFrame) {
        let context = ui.ctx().clone();
        self.model.poll();
        self.thumbs.poll(&context);
        // Coming back to the window: `ackee new` in a terminal, or an editor opening or
        // closing, may have changed what is on disk.
        let focused = context.input(|i| i.focused);
        if focused && !self.focused && frame.index() > 0 {
            self.model.reload();
            self.thumbs.forget_stale();
        }
        self.focused = focused;
        self.watch_opening(frame);

        egui::Panel::left("ackee_launcher_sidebar")
            .exact_size(196.0)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(theme::WINDOW))
            .show(ui, |ui| self.sidebar(ui));
        if self.model.latest_job().is_some() {
            let height = if self.output_open {
                220.0
            } else {
                theme::STRIP + 8.0
            };
            egui::Panel::bottom("ackee_launcher_output")
                .exact_size(height)
                .resizable(false)
                .frame(
                    egui::Frame::NONE
                        .fill(theme::HEADER)
                        .inner_margin(egui::Margin::symmetric(10, 4)),
                )
                .show(ui, |ui| self.output(ui));
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(theme::PANEL)
                    .inner_margin(egui::Margin::symmetric(22, 16)),
            )
            .show(ui, |ui| {
                self.notice(ui);
                match self.page {
                    Page::Projects => self.projects_page(ui),
                    Page::NewProject => self.new_project_page(ui),
                    Page::Engines => self.engines_page(ui),
                    Page::Samples => self.samples_page(ui),
                    Page::Learn => self.learn_page(ui),
                }
            });
        self.show_picker(&context);
        self.show_dialog(&context);
    }
}
