//! Help in the editor (Phase 91c): every panel's tab links to the book page that explains it, a
//! **Getting Started** panel walks through making, changing and packaging a first game, and a
//! **Templates & Samples** panel makes a project from a starter template or opens a sample.
//!
//! Links go to the book by stable anchors: a page and the id mdBook gives one of its headings.
//! `tests::every_link_lands_on_a_heading` reads the book and fails when a heading a link names is
//! renamed, so a tooltip cannot quietly point at nothing. A link opens the built book
//! (`docs/book/book`, from `mdbook build docs/book`) when there is one beside the engine, and
//! the page's source on GitHub otherwise.

use std::path::{Path, PathBuf};

use ackee_editor_core::Editor;
use ackee_project::Language;
use ackee_project::starter::Template;
use egui::RichText;

use crate::app::{Tab, UiState};
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, ButtonKind};

/// Where the book's sources are read online when it has not been built here.
pub const BOOK_ONLINE: &str =
    "https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/book/src/";

/// A place in the book: a page under `docs/book/src`, and a heading's anchor on it (empty for
/// the top of the page).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BookLink {
    pub page: &'static str,
    pub anchor: &'static str,
}

const fn link(page: &'static str, anchor: &'static str) -> BookLink {
    BookLink { page, anchor }
}

/// What a panel is for, and where the book explains it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Topic {
    pub summary: &'static str,
    pub link: BookLink,
}

const fn topic(summary: &'static str, page: &'static str, anchor: &'static str) -> Topic {
    Topic {
        summary,
        link: link(page, anchor),
    }
}

/// The topic of a docked panel.
pub fn tab_topic(tab: Tab) -> Option<Topic> {
    Some(match tab {
        Tab::Viewport => topic(
            "The scene: select, move, place and fly round it",
            "editor.md",
            "working-in-the-scene",
        ),
        Tab::Hierarchy => topic("The scene as a tree of entities", "editor.md", "panels"),
        Tab::Inspector => topic(
            "The selected entity's sections and components",
            "editor.md",
            "panels",
        ),
        Tab::Content => topic(
            "The project's assets, to open, place and import",
            "editor.md",
            "importing-assets",
        ),
        Tab::Console => topic("The log, and commands typed to the game", "console.md", ""),
        Tab::Scene => topic(
            "The scene's environment: sky, light, fog and the rest",
            "editor.md",
            "panels",
        ),
        Tab::Profiler => topic("Where each frame's time goes", "profiling.md", ""),
        Tab::FrameDebugger => topic(
            "The last frame's passes and their textures",
            "gpu-tools.md",
            "",
        ),
        Tab::Timeline => topic("A trace's frames on a timeline", "profiling.md", ""),
        Tab::Network => topic("Networked play settings and stats", "networking.md", ""),
        Tab::Audio => topic(
            "Voices, buses, meters and why a sound is silent",
            "audio.md",
            "the-mix-desk-seeing-the-mix-phase-83a",
        ),
        Tab::Terrain => topic("Terrain creation, brushes and heightmaps", "terrain.md", ""),
        Tab::Tiles => topic("A tilemap's palette and tile tools", "two-d.md", ""),
        Tab::Place => topic(
            "Presets to click or drag into the scene",
            "editor.md",
            "panels",
        ),
        Tab::Material => topic("A material file with a preview", "rendering.md", ""),
        Tab::Particles => topic(
            "An emitter's settings with a live preview",
            "particles.md",
            "",
        ),
        Tab::Sequencer => topic("A sequence's tracks on a timeline", "sequences.md", ""),
        Tab::Preview => topic(
            "The selected asset on its own",
            "editor.md",
            "the-asset-inspector",
        ),
        Tab::Character => topic("The character creator", "character-creator.md", ""),
        Tab::History => topic(
            "The scene's undo steps",
            "editor.md",
            "undo-saving-and-building",
        ),
        Tab::Debugger => topic(
            "Graph breakpoints, variables and stepping",
            "visual-scripting.md",
            "",
        ),
        Tab::Problems => topic(
            "Compile problems in the graphs, and errors in the log",
            "visual-scripting.md",
            "",
        ),
        Tab::Systems => topic(
            "The modules' systems: what each reads and writes, and where it runs",
            "data-and-systems.md",
            "",
        ),
        Tab::Library => topic(
            "The starter pack, Poly Haven and ambientCG",
            "editor.md",
            "the-asset-library",
        ),
        Tab::Pipeline => topic("Batch actions and scripts", "pipeline.md", ""),
        Tab::SourceControl => topic(
            "Status, locks and check-outs",
            "pipeline.md",
            "source-control",
        ),
        Tab::Animation => topic(
            "Clips, retargeting, motion matching and keying",
            "animators-desk.md",
            "",
        ),
        Tab::FindInGraphs => topic(
            "Every graph of the project searched",
            "visual-scripting.md",
            "",
        ),
        Tab::LevelDesign => topic(
            "Blockouts, splines, vertex paint and placing",
            "level-design.md",
            "",
        ),
        Tab::UiDesigner => topic(
            "UI layouts laid out as the game draws them",
            "ui.md",
            "layouts-and-the-ui-designer",
        ),
        Tab::Procedural => topic(
            "Point graphs: volumes that scatter and build",
            "point-graphs.md",
            "in-the-editor",
        ),
        Tab::World => topic(
            "Streaming cells, loading regions, data layers and the foliage brush",
            "far-field.md",
            "the-world-panel",
        ),
        Tab::GettingStarted => topic(
            "Make, change and package a first game",
            "first-game/index.md",
            "",
        ),
        Tab::Samples => topic(
            "Start from a template, or open a sample",
            "first-game/index.md",
            "make-a-game-from-a-template",
        ),
        Tab::Client(_) | Tab::Graph(_) | Tab::Extension(_) => return None,
    })
}

/// The steps of the Getting Started panel: a title, what to do, and the book's page for it.
pub const STEPS: [(&str, &str, BookLink); 4] = [
    (
        "Make a game from a template",
        "Pick a shooter, a third-person game, a top-down arena or a co-op survival game, in C++, \
         Rust or graphs. It comes with the starter pack and plays from the first minute.",
        link("first-game/index.md", "make-a-game-from-a-template"),
    ),
    (
        "Play it",
        "Press Play in the toolbar. Esc gives the mouse back; Stop returns the scene to how it \
         was.",
        link("first-game/index.md", "play-it"),
    ),
    (
        "Change it",
        "Make it yours: a number in the inspector, the level, a sound, the HUD, a new enemy. \
         Each system has a lesson that changes the template.",
        link("first-game/index.md", "change-it"),
    ),
    (
        "Package it",
        "`ackee package` makes a folder with the game in it that runs on a machine without \
         Ackee.",
        link("first-game/index.md", "package-it"),
    ),
];

/// The lessons, one a system, each on the template games.
pub const LESSONS: [(&str, BookLink); 8] = [
    ("Gameplay", link("first-game/gameplay.md", "")),
    ("Level design", link("first-game/level-design.md", "")),
    ("Animation", link("first-game/animation.md", "")),
    ("UI", link("first-game/ui.md", "")),
    ("Audio", link("first-game/audio.md", "")),
    ("Procedural", link("first-game/procedural.md", "")),
    ("Materials", link("first-game/materials.md", "")),
    ("Effects", link("first-game/effects.md", "")),
];

/// The engine checkout: `ACKEE_ENGINE_ROOT`, or the tree this editor was built from.
pub fn engine_root() -> PathBuf {
    std::env::var_os("ACKEE_ENGINE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
}

/// Where a link goes: the built book's page when there is one under `root`, else its source
/// online.
pub fn book_url(root: &Path, link: BookLink) -> String {
    let built = root
        .join("docs/book/book")
        .join(link.page.replace(".md", ".html"));
    let base = if built.is_file() {
        format!(
            "file:///{}",
            built
                .to_string_lossy()
                .replace('\\', "/")
                .trim_start_matches('/')
        )
    } else {
        format!("{BOOK_ONLINE}{}", link.page)
    };
    match link.anchor {
        "" => base,
        anchor => format!("{base}#{anchor}"),
    }
}

/// Opens a book link in the browser.
pub fn open(ctx: &egui::Context, link: BookLink) {
    ctx.open_url(egui::OpenUrl::new_tab(book_url(&engine_root(), link)));
}

/// The id mdBook gives a heading: lower case, letters, digits, `-` and `_` kept, spaces made
/// `-`, everything else dropped.
#[cfg(test)]
fn slug(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

/// The hover text of a tab's title.
pub fn tab_hover(tab: Tab) -> Option<String> {
    tab_topic(tab).map(|topic| {
        let place = match topic.link.anchor {
            "" => topic.link.page.to_owned(),
            anchor => format!("{}#{anchor}", topic.link.page),
        };
        format!(
            "{}.\nRight-click: open \"{place}\" in the book.",
            topic.summary
        )
    })
}

/// A small "?" that opens a book link, with the summary as its tooltip.
pub fn help_button(ui: &mut egui::Ui, summary: &str, link: BookLink) {
    if widgets::icon_button(ui, Icon::Info, &format!("{summary}. Opens the book.")).clicked() {
        open(ui.ctx(), link);
    }
}

/// The Templates & Samples panel's state.
#[derive(Debug)]
pub struct HelpPanel {
    pub template: Template,
    pub language: Language,
    pub name: String,
    /// The folder the new project goes in.
    pub folder: String,
    /// What happened last, and whether it went wrong.
    pub status: Option<(String, bool)>,
    /// The project made last, to open.
    pub made: Option<PathBuf>,
}

impl Default for HelpPanel {
    fn default() -> Self {
        Self {
            template: Template::Fps,
            language: Language::Rust,
            name: "my_game".to_owned(),
            folder: String::new(),
            status: None,
            made: None,
        }
    }
}

/// The Getting Started panel.
pub fn getting_started(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    ui.add_space(6.0);
    ui.label(
        RichText::new("Your first game")
            .font(theme::semibold(16.0))
            .color(theme::TEXT),
    );
    ui.label(
        RichText::new(
            "Four steps, each with its chapter in the book. Following the book alone takes you \
             from nothing to a packaged game.",
        )
        .size(12.0)
        .color(theme::TEXT_SECONDARY),
    );
    ui.add_space(4.0);
    let starter = editor.project().is_some_and(|p| {
        editor.asset_root().join("pack.ron").is_file() || p.dir.join("assets/pack.ron").is_file()
    });
    match editor.project() {
        Some(project) => {
            let what = if starter {
                "a starter template game"
            } else {
                "a project"
            };
            ui.label(
                RichText::new(format!("Open: {} ({what})", project.manifest.project.name))
                    .size(11.5)
                    .color(theme::TEXT_TERTIARY),
            );
        }
        None => {
            ui.label(
                RichText::new("No project is open.")
                    .size(11.5)
                    .color(theme::TEXT_TERTIARY),
            );
        }
    }
    ui.add_space(6.0);
    for (index, (title, detail, link)) in STEPS.iter().enumerate() {
        let done = index == 0 && starter;
        widgets::card(
            ui,
            ("getting_started", index),
            if done { Icon::Check } else { Icon::Bookmark },
            if done { theme::OK } else { theme::ACCENT },
            &format!("{}. {title}", index + 1),
            None,
            |ui| {
                if widgets::icon_button(ui, Icon::Info, "Open this step in the book").clicked() {
                    open(ui.ctx(), *link);
                }
            },
            |ui| {
                ui.label(
                    RichText::new(*detail)
                        .size(12.0)
                        .color(theme::TEXT_SECONDARY),
                );
                ui.horizontal_wrapped(|ui| {
                    if widgets::button(
                        ui,
                        Some(Icon::Bookmark),
                        "Read in the book",
                        ButtonKind::Quiet,
                    )
                    .clicked()
                    {
                        open(ui.ctx(), *link);
                    }
                    match index {
                        0 => {
                            if widgets::button(
                                ui,
                                Some(Icon::Plus),
                                "Templates & Samples",
                                ButtonKind::Accent,
                            )
                            .clicked()
                            {
                                state.pending =
                                    Some(crate::app::PendingAction::ShowTab(Tab::Samples));
                            }
                        }
                        2 => {
                            for (name, lesson) in LESSONS {
                                if widgets::chip(ui, false, name).clicked() {
                                    open(ui.ctx(), lesson);
                                }
                            }
                        }
                        3 => {
                            if let Some(project) = editor.project() {
                                let command =
                                    format!("ackee package {} --out dist", project.dir.display());
                                if widgets::button(
                                    ui,
                                    Some(Icon::Copy),
                                    "Copy the command",
                                    ButtonKind::Quiet,
                                )
                                .on_hover_text(&command)
                                .clicked()
                                {
                                    ui.ctx().copy_text(command);
                                }
                            }
                        }
                        _ => {}
                    }
                });
            },
        );
        ui.add_space(4.0);
    }
    ui.add_space(4.0);
    if widgets::button(
        ui,
        Some(Icon::Bookmark),
        "The whole book",
        ButtonKind::Quiet,
    )
    .clicked()
    {
        open(ui.ctx(), link("introduction.md", ""));
    }
}

/// The samples of the engine at `root`: each sample's name and the languages it is in, sorted.
/// Templates (`starter_*`) and asset folders are left out.
pub fn samples(root: &Path) -> Vec<(String, Vec<Language>)> {
    let mut out: Vec<(String, Vec<Language>)> = Vec::new();
    let Ok(entries) = std::fs::read_dir(root.join("samples")) else {
        return out;
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().join("ackee.toml").is_file())
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .collect();
    names.sort();
    for name in names {
        let (base, language) = match name.rsplit_once('_') {
            Some((base, "rust")) => (base, Language::Rust),
            Some((base, "cpp")) => (base, Language::Cpp),
            Some((base, "graph")) => (base, Language::Graph),
            _ => continue,
        };
        if base.starts_with("starter_") {
            continue;
        }
        match out.iter_mut().find(|(b, _)| b == base) {
            Some((_, languages)) => languages.push(language),
            None => out.push((base.to_owned(), vec![language])),
        }
    }
    out
}

fn suffix(language: Language) -> &'static str {
    match language {
        Language::Rust => "rust",
        Language::Cpp => "cpp",
        Language::Graph => "graph",
    }
}

/// Opens a project in a new editor, through `ackee edit` (which builds its module first).
fn edit(project: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let ackee = exe.with_file_name(format!("ackee{}", std::env::consts::EXE_SUFFIX));
    if !ackee.is_file() {
        return Err(format!(
            "`ackee` is not beside the editor; run `ackee edit {}`",
            project.display()
        ));
    }
    std::process::Command::new(ackee)
        .arg("edit")
        .arg(project)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("cannot start `ackee edit`: {e}"))
}

/// The Templates & Samples panel.
pub fn templates_and_samples(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let root = engine_root();
    let panel = &mut state.help;
    if panel.folder.is_empty() {
        panel.folder = editor
            .project()
            .and_then(|p| p.dir.parent().map(|d| d.display().to_string()))
            .unwrap_or_else(|| ".".to_owned());
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Start a new game")
                .font(theme::semibold(15.0))
                .color(theme::TEXT),
        );
        help_button(
            ui,
            "Making a game from a template",
            link("first-game/index.md", "make-a-game-from-a-template"),
        );
    });
    ui.add_space(2.0);
    for template in Template::ALL {
        let selected = panel.template == template;
        if ui
            .selectable_label(selected, RichText::new(template.title()).size(13.0))
            .clicked()
        {
            panel.template = template;
        }
        if selected {
            ui.label(
                RichText::new(template.description())
                    .size(11.5)
                    .color(theme::TEXT_SECONDARY),
            );
        }
    }
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        widgets::segmented(
            ui,
            &mut panel.language,
            &[
                (Language::Cpp, "C++"),
                (Language::Rust, "Rust"),
                (Language::Graph, "Graphs"),
            ],
        );
    });
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Name")
                .size(12.0)
                .color(theme::TEXT_SECONDARY),
        );
        ui.add(egui::TextEdit::singleline(&mut panel.name).desired_width(160.0));
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new("In").size(12.0).color(theme::TEXT_SECONDARY));
        ui.add(
            egui::TextEdit::singleline(&mut panel.folder).desired_width(ui.available_width() - 8.0),
        );
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if widgets::button(ui, Some(Icon::Plus), "Make the Game", ButtonKind::Accent).clicked() {
            let made = ackee_project::starter::create(
                Path::new(&panel.folder),
                panel.name.trim(),
                panel.language,
                panel.template,
                &root,
            );
            match made {
                Ok(created) => {
                    panel.status = Some((
                        format!(
                            "Made {} ({} files). Open it to play.",
                            created.dir.display(),
                            created.files.len()
                        ),
                        false,
                    ));
                    panel.made = Some(created.dir);
                }
                Err(error) => {
                    panel.status = Some((error, true));
                    panel.made = None;
                }
            }
        }
        if let Some(made) = panel.made.clone()
            && widgets::button(ui, Some(Icon::Folder), "Open It", ButtonKind::Normal)
                .on_hover_text("Opens the new game in an editor of its own (`ackee edit`)")
                .clicked()
            && let Err(error) = edit(&made)
        {
            panel.status = Some((error, true));
        }
    });
    if let Some((message, error)) = &panel.status {
        let color = if *error { theme::ERROR } else { theme::OK };
        ui.label(RichText::new(message).size(11.5).color(color));
    }

    ui.add_space(10.0);
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Samples")
                .font(theme::semibold(15.0))
                .color(theme::TEXT),
        );
        help_button(ui, "What each sample shows", link("samples.md", ""));
    });
    ui.label(
        RichText::new(
            "The engine's own games and showcases, each in the languages it was written in.",
        )
        .size(11.5)
        .color(theme::TEXT_SECONDARY),
    );
    let mut failed = None;
    for (name, languages) in samples(&root) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(&name).size(12.5).color(theme::TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for language in languages.iter().rev() {
                    let dir = root
                        .join("samples")
                        .join(format!("{name}_{}", suffix(*language)));
                    if widgets::chip(ui, false, language.display_name())
                        .on_hover_text(format!("Open {} in an editor of its own", dir.display()))
                        .clicked()
                        && let Err(error) = edit(&dir)
                    {
                        failed = Some(error);
                    }
                }
            });
        });
    }
    if let Some(error) = failed {
        state.help.status = Some((error, true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headings(page: &str) -> Vec<String> {
        let path = engine_root().join("docs/book/src").join(page);
        let text =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut in_code = false;
        text.lines()
            .filter(|line| {
                if line.starts_with("```") {
                    in_code = !in_code;
                }
                !in_code && line.starts_with('#')
            })
            .map(|line| slug(line.trim_start_matches('#')))
            .collect()
    }

    fn check(link: BookLink, what: &str) {
        let anchors = headings(link.page);
        assert!(
            link.anchor.is_empty() || anchors.iter().any(|a| a == link.anchor),
            "{what}: {}#{} is not a heading there ({anchors:?})",
            link.page,
            link.anchor
        );
    }

    #[test]
    fn slugs_are_mdbooks() {
        assert_eq!(slug(" Working in the scene"), "working-in-the-scene");
        assert_eq!(
            slug("The Mix Desk: seeing the mix (Phase 83a)"),
            "the-mix-desk-seeing-the-mix-phase-83a"
        );
        assert_eq!(
            slug("Undo, saving and building"),
            "undo-saving-and-building"
        );
    }

    #[test]
    fn every_link_lands_on_a_heading() {
        for tab in Tab::ALL {
            if let Some(topic) = tab_topic(tab) {
                check(topic.link, tab.title());
            }
        }
        for (title, _, link) in STEPS {
            check(link, title);
        }
        for (title, link) in LESSONS {
            check(link, title);
        }
        for template in Template::ALL {
            check(link_to(template.book_page()), template.title());
        }
    }

    fn link_to(page: &str) -> BookLink {
        BookLink {
            page: Box::leak(page.to_owned().into_boxed_str()),
            anchor: "",
        }
    }

    #[test]
    fn links_go_online_without_a_built_book() {
        let root = Path::new("/nowhere");
        assert_eq!(
            book_url(root, link("editor.md", "panels")),
            format!("{BOOK_ONLINE}editor.md#panels")
        );
        assert_eq!(
            book_url(root, link("console.md", "")),
            format!("{BOOK_ONLINE}console.md")
        );
    }

    #[test]
    fn the_samples_list_groups_languages_and_leaves_out_templates() {
        let samples = samples(&engine_root());
        let demo = samples
            .iter()
            .find(|(name, _)| name == "demo")
            .expect("demo");
        assert_eq!(demo.1, [Language::Cpp, Language::Graph, Language::Rust]);
        assert!(!samples.iter().any(|(name, _)| name.starts_with("starter")));
    }
}
