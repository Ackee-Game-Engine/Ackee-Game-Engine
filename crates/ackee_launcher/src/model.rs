//! What the launcher's window shows and what its buttons do, with no window in it.
//!
//! The pages draw a [`Model`] and call its methods. Everything slow happens off the window's
//! thread: an engine is asked about itself on a thread of its own and answers through a
//! channel, and anything that builds or runs is a [`Job`] whose output arrives line by line.
//! Either way the model's waker is called, which is what makes a window that repaints only on
//! events repaint.
//!
//! The model never links an engine. What it does to a project or with an engine, it does by
//! running that engine's own `ackee` (Phase 93's rule), with `ACKEE_USER_DIR` set so the
//! engine's `ackee new` and `ackee edit` write the same lists this launcher reads.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender};

use ackee_launcher_core::editor_lock::{editor_is_open, request_focus};
use ackee_launcher_core::engines::{self, EngineEntry, EngineState};
use ackee_launcher_core::job::{Job, JobState, Waker};
use ackee_launcher_core::probe::version_at_least;
use ackee_launcher_core::{
    DoctorReport, EngineInfo, LauncherSettings, ProjectEntry, ProjectInfo, ProjectState, Registry,
    SampleList, TemplateList, actions, inspect, same_path, scan, stored_path,
};

/// Something asked of an engine on another thread.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Loadable<T> {
    /// Nobody has asked yet.
    #[default]
    NotAsked,
    Loading,
    Ready(T),
    /// The engine could not answer; the text says why.
    Failed(String),
}

impl<T> Loadable<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            Self::Ready(value) => Some(value),
            _ => None,
        }
    }

    pub fn is_loading(&self) -> bool {
        matches!(self, Self::Loading)
    }
}

/// One engine on the Engines page.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineRow {
    pub entry: EngineEntry,
    /// What its folders say, without running it.
    pub state: EngineState,
    /// What it says about itself. Only a built engine can be asked.
    pub info: Loadable<EngineInfo>,
    /// Whether new projects use it.
    pub is_default: bool,
}

impl EngineRow {
    /// The version to show: what the engine said, or nothing yet.
    pub fn version(&self) -> Option<&str> {
        self.info.ready().map(|info| info.version.as_str())
    }
}

/// What stands between a project and opening it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardState {
    /// Nothing: Open opens it.
    Ready,
    /// Its folder, or the `ackee.toml` in it, is gone.
    Missing,
    /// Its `ackee.toml` cannot be understood.
    Unreadable(String),
    /// It builds against a checkout that is there and is not on the engines list.
    EngineUnregistered { root: String },
    /// It builds against a checkout that is not there any more: the engine moved, or the
    /// project came from another machine.
    EngineMissing { root: String },
    /// Its engine is listed and has not been built.
    EngineNotBuilt { engine: String },
    /// There are no engines at all.
    NoEngine,
}

/// One project on the Projects page.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectCard {
    pub entry: ProjectEntry,
    pub info: ProjectInfo,
    pub state: CardState,
    /// The id of the engine that opens it, where one does.
    pub engine: Option<String>,
    /// Whether an editor has it open now.
    pub open: bool,
    /// The job opening or running it, while there is one.
    pub job: Option<JobId>,
}

/// How the Projects page orders its cards.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SortBy {
    /// Pinned first, then the most recently opened.
    #[default]
    Recent,
    /// Pinned first, then by title.
    Title,
}

pub type JobId = u64;

/// Why a job was started, and so what follows when it ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    /// `ackee edit`: builds the project's module, then the editor runs until it is closed.
    Open { project: String },
    /// `ackee run`.
    Run { project: String },
    /// `ackee new`. When it succeeds the project is given its title and, if asked, opened.
    Create(NewProject),
    /// `ackee samples copy`.
    CopySample { sample: String },
    /// `cargo build` of an engine's programs.
    BuildEngine {
        engine: String,
        /// Where the build puts the programs: the engine is listed there once it succeeds.
        bin: String,
    },
    /// A script that fetches an optional library for an engine.
    Fetch { engine: String, what: String },
}

/// A job the launcher started, and why.
#[derive(Debug)]
pub struct TrackedJob {
    pub id: JobId,
    pub purpose: Purpose,
    pub job: Job,
    /// Whether what follows its end has been done.
    settled: bool,
}

/// What New Project asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewProject {
    /// The id of the engine that makes it.
    pub engine: String,
    /// What `--template` takes; empty for the blank project.
    pub template: String,
    /// What `--lang` takes: `cpp`, `rust` or `graph`.
    pub language: String,
    /// The module's name, and the folder's.
    pub name: String,
    /// What the launcher lists it as.
    pub title: String,
    /// The folder the project's folder is made in.
    pub parent: PathBuf,
    /// Whether to open it in the editor once it is made.
    pub open_after: bool,
    /// What `--graphics` takes: the project's graphics switches. Empty leaves each scene as
    /// the template set it up, and asks the engine for nothing it may not know.
    pub graphics: String,
}

impl NewProject {
    /// Where the project will be.
    pub fn dir(&self) -> PathBuf {
        self.parent.join(&self.name)
    }

    /// Why this cannot be made, before any engine is asked: `None` when it can be tried.
    pub fn problem(&self) -> Option<String> {
        if let Some(problem) = actions::name_problem(&self.name) {
            return Some(problem);
        }
        if self.parent.as_os_str().is_empty() {
            return Some("choose the folder to make it in".to_owned());
        }
        if self.dir().exists() {
            return Some(format!("`{}` already exists", self.dir().display()));
        }
        None
    }
}

/// What a button's work came to, for the page to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub error: bool,
}

/// What opening a project did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    /// It was open already; its editor was asked to come forward.
    Focused,
    /// The job that is building it and will run its editor.
    Started(JobId),
}

enum Update {
    // Boxed: it is several times the size of the others.
    Engine(String, Result<Box<EngineInfo>, String>),
    Templates(String, Result<TemplateList, String>),
    Samples(String, Result<SampleList, String>),
    Doctor(String, Result<DoctorReport, String>),
    /// The engine beside the launcher said where its checkout is: `(root, programs)`.
    Adopt(PathBuf, PathBuf),
}

fn engine_answer(id: String, result: Result<EngineInfo, String>) -> Update {
    Update::Engine(id, result.map(Box::new))
}

/// Everything the launcher knows, and the work it has in hand.
pub struct Model {
    registry: Registry,
    pub projects: Vec<ProjectCard>,
    pub engines: Vec<EngineRow>,
    pub settings: LauncherSettings,
    pub templates: BTreeMap<String, Loadable<TemplateList>>,
    pub samples: BTreeMap<String, Loadable<SampleList>>,
    pub doctor: BTreeMap<String, Loadable<DoctorReport>>,
    pub jobs: Vec<TrackedJob>,
    /// What the last action came to, until the page clears it.
    pub notice: Option<Notice>,
    next_job: JobId,
    updates: Receiver<Update>,
    sender: Sender<Update>,
    waker: Waker,
}

impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("projects", &self.projects.len())
            .field("engines", &self.engines.len())
            .field("jobs", &self.jobs.len())
            .finish_non_exhaustive()
    }
}

impl Model {
    /// Reads the lists in `registry` and starts asking each built engine about itself.
    /// `waker` is called, from other threads, whenever there is something new to draw.
    pub fn load(registry: Registry, waker: Waker) -> Self {
        let (sender, updates) = std::sync::mpsc::channel();
        let mut model = Self {
            registry,
            projects: Vec::new(),
            engines: Vec::new(),
            settings: LauncherSettings::default(),
            templates: BTreeMap::new(),
            samples: BTreeMap::new(),
            doctor: BTreeMap::new(),
            jobs: Vec::new(),
            notice: None,
            next_job: 1,
            updates,
            sender,
            waker,
        };
        model.reload();
        model
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    fn say(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice {
            text: text.into(),
            error: false,
        });
    }

    fn fail(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice {
            text: text.into(),
            error: true,
        });
    }

    /// Does `work`, and says what went wrong if it did. Returns whether it went right.
    fn attempt(&mut self, work: Result<(), String>) -> bool {
        match work {
            Ok(()) => true,
            Err(e) => {
                self.fail(e);
                false
            }
        }
    }

    // ---- reading the lists -------------------------------------------------------------

    /// Reads the lists again, as they are on disk now: `ackee new` in a terminal, or the
    /// editor, may have changed them.
    pub fn reload(&mut self) {
        match self.registry.settings() {
            Ok(settings) => self.settings = settings,
            Err(e) => self.fail(e),
        }
        self.reload_engines();
        self.reload_projects();
    }

    fn reload_engines(&mut self) {
        let list = match self.registry.engines() {
            Ok(list) => list,
            Err(e) => {
                self.fail(e);
                return;
            }
        };
        let default = list.default_engine().map(|engine| engine.id.clone());
        let mut rows = Vec::new();
        for entry in &list.engines {
            let state = entry.state();
            // What an engine said stays said while its row is unchanged; a rebuilt engine is
            // asked again by `ask_engine`.
            let known = self
                .engines
                .iter()
                .find(|row| row.entry == *entry && row.state == state)
                .map(|row| row.info.clone());
            let info = match known {
                Some(info) if !matches!(info, Loadable::NotAsked) => info,
                _ if state == EngineState::Ready => {
                    self.ask(entry, engine_answer, EngineInfo::ask);
                    Loadable::Loading
                }
                _ => Loadable::NotAsked,
            };
            rows.push(EngineRow {
                is_default: Some(&entry.id) == default.as_ref(),
                entry: entry.clone(),
                state,
                info,
            });
        }
        self.engines = rows;
    }

    fn reload_projects(&mut self) {
        let list = match self.registry.projects() {
            Ok(list) => list,
            Err(e) => {
                self.fail(e);
                return;
            }
        };
        let cards = list
            .sorted()
            .into_iter()
            .map(|entry| {
                let info = inspect(Path::new(&entry.path));
                let (state, engine) = self.card_state(&info);
                let job = self
                    .projects
                    .iter()
                    .find(|card| same_path(&card.entry.path, &entry.path))
                    .and_then(|card| card.job);
                ProjectCard {
                    open: info.state == ProjectState::Ok && editor_is_open(&info.dir),
                    entry: entry.clone(),
                    info,
                    state,
                    engine,
                    job,
                }
            })
            .collect();
        self.projects = cards;
    }

    /// What stands between a project and opening it, and the engine that opens it.
    fn card_state(&self, info: &ProjectInfo) -> (CardState, Option<String>) {
        match &info.state {
            ProjectState::Ok => {}
            ProjectState::Missing => return (CardState::Missing, None),
            ProjectState::Unreadable(why) => return (CardState::Unreadable(why.clone()), None),
        }
        let Some(root) = info.engine_root.as_deref() else {
            // A graph project names no engine: any will do, so the default does.
            return match self.default_engine() {
                Some(row) => self.with_engine(row),
                None => (CardState::NoEngine, None),
            };
        };
        let root_text = stored_path(root);
        // One checkout may be listed twice, built two ways: the ready one, the default first.
        let mut candidates: Vec<&EngineRow> = self
            .engines
            .iter()
            .filter(|row| same_path(&row.entry.root, &root_text))
            .collect();
        candidates.sort_by_key(|row| (row.state != EngineState::Ready, !row.is_default));
        match candidates.first() {
            Some(row) => self.with_engine(row),
            None if engines::is_engine_checkout(root) => {
                (CardState::EngineUnregistered { root: root_text }, None)
            }
            None => (CardState::EngineMissing { root: root_text }, None),
        }
    }

    fn with_engine(&self, row: &EngineRow) -> (CardState, Option<String>) {
        let id = row.entry.id.clone();
        match row.state {
            EngineState::Ready => (CardState::Ready, Some(id)),
            _ => (CardState::EngineNotBuilt { engine: id.clone() }, Some(id)),
        }
    }

    pub fn engine(&self, id: &str) -> Option<&EngineRow> {
        self.engines.iter().find(|row| row.entry.id == id)
    }

    /// The engine new projects use.
    pub fn default_engine(&self) -> Option<&EngineRow> {
        self.engines
            .iter()
            .find(|row| row.is_default)
            .or_else(|| self.engines.first())
    }

    pub fn card(&self, path: &str) -> Option<&ProjectCard> {
        self.projects
            .iter()
            .find(|card| same_path(&card.entry.path, path))
    }

    /// The versions to warn about before opening `card`: the project was last saved by an
    /// engine newer than the one that would open it. `(project's, engine's)`.
    pub fn newer_than_its_engine(&self, card: &ProjectCard) -> Option<(String, String)> {
        let saved_by = card.info.engine_version.as_deref()?;
        let engine = self.engine(card.engine.as_deref()?)?.version()?;
        (!version_at_least(engine, saved_by)).then(|| (saved_by.to_owned(), engine.to_owned()))
    }

    /// The cards to show, in order: those whose title, name or folder holds every word of
    /// `query`, sorted as asked. The result indexes [`Model::projects`].
    pub fn visible(&self, query: &str, sort: SortBy) -> Vec<usize> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut shown: Vec<usize> = self
            .projects
            .iter()
            .enumerate()
            .filter(|(_, card)| {
                let text = format!("{} {} {}", card.info.title, card.info.name, card.entry.path)
                    .to_lowercase();
                words.iter().all(|word| text.contains(word))
            })
            .map(|(index, _)| index)
            .collect();
        if sort == SortBy::Title {
            // The list arrives pinned first, then recent; a stable sort keeps the pinned first.
            shown.sort_by_key(|&index| {
                let card = &self.projects[index];
                (!card.entry.pinned, card.info.title.to_lowercase())
            });
        }
        shown
    }

    /// On a machine with no engines listed, lists the one whose programs are in `dir`: the
    /// launcher's own folder, where the engine it was built with is. The engine is asked
    /// where its checkout is, on a thread; it is on the list when it has answered.
    pub fn adopt_engine_beside(&mut self, dir: &Path) {
        let ackee = dir.join(engines::program_name("ackee"));
        if !self.engines.is_empty() || !ackee.is_file() {
            return;
        }
        let (sender, waker, bin) = (self.sender.clone(), self.waker.clone(), dir.to_path_buf());
        std::thread::spawn(move || {
            if let Ok(info) = EngineInfo::ask(&ackee)
                && let Some(root) = info.engine_root
                && sender.send(Update::Adopt(PathBuf::from(root), bin)).is_ok()
            {
                waker();
            }
        });
    }

    // ---- asking engines ----------------------------------------------------------------

    /// Asks `engine` a question on a thread of its own; the answer arrives in [`Model::poll`].
    fn ask<T: Send + 'static>(
        &self,
        engine: &EngineEntry,
        wrap: fn(String, Result<T, String>) -> Update,
        question: fn(&Path) -> Result<T, String>,
    ) {
        let (id, ackee) = (engine.id.clone(), engine.program("ackee"));
        let (sender, waker) = (self.sender.clone(), self.waker.clone());
        std::thread::spawn(move || {
            // A launcher that has closed no longer wants the answer.
            if sender.send(wrap(id, question(&ackee))).is_ok() {
                waker();
            }
        });
    }

    fn ready_engine(&self, id: &str) -> Result<EngineEntry, String> {
        let row = self
            .engine(id)
            .ok_or_else(|| format!("no engine `{id}` on the list"))?;
        match row.state {
            EngineState::Ready => Ok(row.entry.clone()),
            EngineState::NotBuilt => Err(format!(
                "engine `{}` is not built yet: build it on the Engines page",
                row.entry.title()
            )),
            EngineState::Missing => Err(format!(
                "engine `{}` is not at {} any more",
                row.entry.title(),
                row.entry.root
            )),
        }
    }

    /// Asks an engine what it is again: after it was rebuilt, say.
    pub fn ask_engine(&mut self, id: &str) {
        if let Ok(entry) = self.ready_engine(id) {
            self.ask(&entry, engine_answer, EngineInfo::ask);
            if let Some(row) = self.engines.iter_mut().find(|row| row.entry.id == id) {
                row.info = Loadable::Loading;
            }
        }
    }

    /// Asks an engine what `ackee new` can make, once.
    pub fn want_templates(&mut self, id: &str) {
        if matches!(self.templates.get(id), None | Some(Loadable::NotAsked))
            && let Ok(entry) = self.ready_engine(id)
        {
            self.ask(&entry, Update::Templates, TemplateList::ask);
            self.templates.insert(id.to_owned(), Loadable::Loading);
        }
    }

    /// Asks an engine which samples it comes with, once.
    pub fn want_samples(&mut self, id: &str) {
        if matches!(self.samples.get(id), None | Some(Loadable::NotAsked))
            && let Ok(entry) = self.ready_engine(id)
        {
            self.ask(&entry, Update::Samples, SampleList::ask);
            self.samples.insert(id.to_owned(), Loadable::Loading);
        }
    }

    /// Has an engine's doctor look at this machine. Asking again looks again.
    pub fn run_doctor(&mut self, id: &str) {
        match self.ready_engine(id) {
            Ok(entry) => {
                self.ask(&entry, Update::Doctor, DoctorReport::ask);
                self.doctor.insert(id.to_owned(), Loadable::Loading);
            }
            Err(e) => {
                self.doctor.insert(id.to_owned(), Loadable::Failed(e));
            }
        }
    }

    // ---- the window's turn -------------------------------------------------------------

    /// Takes in what arrived since the last frame: engines' answers, and jobs that ended.
    /// Returns whether anything changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(update) = self.updates.try_recv() {
            changed = true;
            fn loaded<T>(result: Result<T, String>) -> Loadable<T> {
                match result {
                    Ok(value) => Loadable::Ready(value),
                    Err(e) => Loadable::Failed(e),
                }
            }
            match update {
                Update::Engine(id, result) => {
                    if let Some(row) = self.engines.iter_mut().find(|row| row.entry.id == id) {
                        row.info = loaded(result.map(|info| *info));
                    }
                }
                Update::Templates(id, result) => {
                    self.templates.insert(id, loaded(result));
                }
                Update::Samples(id, result) => {
                    self.samples.insert(id, loaded(result));
                }
                Update::Doctor(id, result) => {
                    self.doctor.insert(id, loaded(result));
                }
                Update::Adopt(root, bin) => {
                    if self.engines.is_empty() {
                        self.add_engine(&root, Some(&bin), "");
                    }
                }
            }
        }
        let ended: Vec<(JobId, Purpose, bool)> = self
            .jobs
            .iter_mut()
            .filter(|tracked| !tracked.settled && !tracked.job.is_running())
            .map(|tracked| {
                tracked.settled = true;
                let success = tracked.job.state() == JobState::Finished { success: true };
                (tracked.id, tracked.purpose.clone(), success)
            })
            .collect();
        for (id, purpose, success) in ended {
            changed = true;
            self.settle(id, purpose, success);
        }
        changed
    }

    /// What follows a job's end.
    fn settle(&mut self, id: JobId, purpose: Purpose, success: bool) {
        for card in &mut self.projects {
            if card.job == Some(id) {
                card.job = None;
            }
        }
        match purpose {
            // The editor closed, or the build failed: either way the card is as the disk says.
            Purpose::Open { .. } | Purpose::Run { .. } => self.reload_projects(),
            Purpose::Create(new) => {
                if success {
                    let dir = new.dir();
                    if !new.title.is_empty() && new.title != new.name {
                        let titled = actions::set_project_title(&dir, &new.title);
                        self.attempt(titled);
                    }
                    self.remember_new_project(&new);
                    self.reload_projects();
                    if new.open_after {
                        let opened = self.open_project(&stored_path(&dir)).map(drop);
                        self.attempt(opened);
                    }
                } else {
                    self.fail(format!("`{}` was not made: see the output", new.name));
                }
            }
            Purpose::CopySample { sample } => {
                if success {
                    self.reload_projects();
                    self.say(format!("copied `{sample}`: it is on the Projects page"));
                } else {
                    self.fail(format!("`{sample}` was not copied: see the output"));
                }
            }
            Purpose::BuildEngine { engine, bin } => {
                // A debug engine rebuilt as release, or the other way, is listed where it now
                // is. Only when it built: a build that failed or was stopped leaves the
                // engine's entry as it was.
                if success {
                    let moved = self.registry.update_engines(|list| {
                        if let Some(entry) = list.engines.iter_mut().find(|e| e.id == engine) {
                            entry.bin.clone_from(&bin);
                        }
                    });
                    self.attempt(moved);
                }
                // Its folders have changed, and so may what it says about itself.
                self.reload_engines();
                self.ask_engine(&engine);
                self.templates.remove(&engine);
                self.samples.remove(&engine);
                self.reload_projects();
                if !success {
                    self.fail("the engine did not build: see the output");
                }
            }
            Purpose::Fetch { engine, what } => {
                if success {
                    self.run_doctor(&engine);
                } else {
                    self.fail(format!("{what} was not fetched: see the output"));
                }
            }
        }
    }

    /// Sees which projects are open in an editor now. The window calls this when it comes to
    /// the front: an editor started from a terminal is not a job of the launcher's.
    pub fn refresh_open(&mut self) -> bool {
        let mut changed = false;
        for card in &mut self.projects {
            let open = card.info.state == ProjectState::Ok && editor_is_open(&card.info.dir);
            changed |= open != card.open;
            card.open = open;
        }
        changed
    }

    pub fn job(&self, id: JobId) -> Option<&TrackedJob> {
        self.jobs.iter().find(|tracked| tracked.id == id)
    }

    /// The job that last started, which is the one a page shows the output of.
    pub fn latest_job(&self) -> Option<&TrackedJob> {
        self.jobs.last()
    }

    pub fn cancel_job(&mut self, id: JobId) {
        if let Some(tracked) = self.job(id) {
            tracked.job.cancel();
        }
    }

    /// Forgets the jobs that have ended, and their output.
    pub fn clear_finished_jobs(&mut self) {
        self.jobs.retain(|tracked| tracked.job.is_running());
    }

    fn start(&mut self, title: &str, purpose: Purpose, command: Command) -> Result<JobId, String> {
        let job = Job::start(title, command, self.waker.clone())?;
        let id = self.next_job;
        self.next_job += 1;
        self.jobs.push(TrackedJob {
            id,
            purpose,
            job,
            settled: false,
        });
        Ok(id)
    }

    /// An engine's `ackee` with `args`, writing the lists this launcher reads.
    fn ackee(&self, engine: &EngineEntry, args: &[&str]) -> Command {
        let mut command = Command::new(engine.program("ackee"));
        command
            .args(args)
            .env(ackee_project::user_dirs::USER_DIR_ENV, self.registry.dir());
        // Started from the Finder, the launcher has no `~/.cargo/bin` on its `PATH`.
        if let Some(path) = ackee_launcher_core::tool_path::tool_path() {
            command.env("PATH", path);
        }
        command
    }

    // ---- projects ----------------------------------------------------------------------

    /// Opens the project at `path` in its engine's editor, or brings forward the editor that
    /// already has it.
    pub fn open_project(&mut self, path: &str) -> Result<Opened, String> {
        let card = self
            .card(path)
            .ok_or_else(|| format!("`{path}` is not on the list"))?
            .clone();
        if card.open {
            request_focus(&card.info.dir)?;
            return Ok(Opened::Focused);
        }
        let engine = self.engine_that_opens(&card)?;
        let command = self.ackee(&engine, &["edit", path]);
        let id = self.start(
            &format!("Opening {}", card.info.title),
            Purpose::Open {
                project: path.to_owned(),
            },
            command,
        )?;
        self.attach(path, id);
        Ok(Opened::Started(id))
    }

    /// Runs the project at `path` in its engine's player.
    pub fn run_project(&mut self, path: &str) -> Result<JobId, String> {
        let card = self
            .card(path)
            .ok_or_else(|| format!("`{path}` is not on the list"))?
            .clone();
        let engine = self.engine_that_opens(&card)?;
        let command = self.ackee(&engine, &["run", path]);
        let id = self.start(
            &format!("Running {}", card.info.title),
            Purpose::Run {
                project: path.to_owned(),
            },
            command,
        )?;
        self.attach(path, id);
        Ok(id)
    }

    fn attach(&mut self, path: &str, id: JobId) {
        if let Some(card) = self
            .projects
            .iter_mut()
            .find(|card| same_path(&card.entry.path, path))
        {
            card.job = Some(id);
        }
    }

    fn engine_that_opens(&self, card: &ProjectCard) -> Result<EngineEntry, String> {
        match &card.state {
            CardState::Ready => self.ready_engine(card.engine.as_deref().unwrap_or_default()),
            CardState::Missing => Err(format!("`{}` is not there any more", card.entry.path)),
            CardState::Unreadable(why) => Err(why.clone()),
            CardState::EngineUnregistered { root } => Err(format!(
                "the engine at {root} is not on the Engines page: add it first"
            )),
            CardState::EngineMissing { root } => Err(format!(
                "the engine this project builds against ({root}) is gone: point it at another"
            )),
            // Says that it is not built; or opens with it, if it has been built since.
            CardState::EngineNotBuilt { engine } => self.ready_engine(engine),
            CardState::NoEngine => {
                Err("there are no engines yet: add one on the Engines page".to_owned())
            }
        }
    }

    /// Puts the project in `dir` on the list.
    pub fn add_project(&mut self, dir: &Path) -> bool {
        let info = inspect(dir);
        let added = match &info.state {
            ProjectState::Ok => {
                let path = stored_path(dir);
                self.registry
                    .update_projects(|list| list.add(&path))
                    .map(drop)
            }
            ProjectState::Missing => Err(format!(
                "`{}` has no `ackee.toml`: it is not an Ackee project",
                dir.display()
            )),
            ProjectState::Unreadable(why) => Err(why.clone()),
        };
        let done = self.attempt(added);
        self.reload_projects();
        done
    }

    /// Puts every project under `dir` on the list, and says how many.
    pub fn scan_folder(&mut self, dir: &Path, depth: usize) {
        if !dir.is_dir() {
            self.fail(format!("`{}` is not a folder", dir.display()));
            return;
        }
        let found: Vec<String> = scan(dir, depth)
            .iter()
            .map(|path| stored_path(path))
            .collect();
        let added = self
            .registry
            .update_projects(|list| found.iter().filter(|path| list.add(path)).count());
        match added {
            Ok(new) => self.say(format!("{} project(s) found, {new} new", found.len())),
            Err(e) => self.fail(e),
        }
        self.reload_projects();
    }

    /// Takes the project at `path` off the list. Its files are not touched.
    pub fn remove_project(&mut self, path: &str) {
        let removed = self
            .registry
            .update_projects(|list| list.remove(path))
            .map(drop);
        self.attempt(removed);
        self.reload_projects();
    }

    pub fn pin_project(&mut self, path: &str, pinned: bool) {
        let done = self
            .registry
            .update_projects(|list| list.pin(path, pinned))
            .map(drop);
        self.attempt(done);
        self.reload_projects();
    }

    /// Shows the project's folder in the system's file manager.
    pub fn reveal_project(&mut self, path: &str) {
        let shown = actions::reveal(Path::new(path));
        self.attempt(shown);
    }

    /// Points the project at `path` at the engine `id`: the one path in its build file and
    /// `[project] engine` are rewritten, and nothing else.
    pub fn retarget_project(&mut self, path: &str, id: &str) {
        let Some(row) = self.engine(id) else {
            self.fail(format!("no engine `{id}` on the list"));
            return;
        };
        let (root, title) = (PathBuf::from(&row.entry.root), row.entry.title().to_owned());
        let version = row.version().map(str::to_owned);
        match ackee_launcher_core::retarget::retarget(Path::new(path), &root, version.as_deref()) {
            Ok(done) if done.changed.is_empty() => self.say(format!("already on {title}")),
            Ok(done) => self.say(format!(
                "now on {title} (rewrote {})",
                done.changed.join(", ")
            )),
            Err(e) => self.fail(e),
        }
        self.reload_projects();
    }

    // ---- new projects ------------------------------------------------------------------

    /// Starts making a project. It is on the Projects page when the job ends.
    pub fn create_project(&mut self, new: NewProject) -> Result<JobId, String> {
        if let Some(problem) = new.problem() {
            return Err(problem);
        }
        let engine = self.ready_engine(&new.engine)?;
        std::fs::create_dir_all(&new.parent)
            .map_err(|e| format!("cannot create `{}`: {e}", new.parent.display()))?;
        let parent = new.parent.to_string_lossy().into_owned();
        let mut args = vec!["new", &new.name, "--lang", &new.language, "--dir", &parent];
        if !new.template.is_empty() {
            args.extend(["--template", &new.template]);
        }
        if !new.graphics.is_empty() {
            args.extend(["--graphics", &new.graphics]);
        }
        let command = self.ackee(&engine, &args);
        let title = format!(
            "Making {}",
            if new.title.is_empty() {
                &new.name
            } else {
                &new.title
            }
        );
        self.start(&title, Purpose::Create(new), command)
    }

    /// New Project starts next time where this one was made, in the language it chose.
    fn remember_new_project(&mut self, new: &NewProject) {
        let (dir, language) = (stored_path(&new.parent), new.language.clone());
        let saved = self.registry.update_settings(|settings| {
            settings.projects_dir = Some(dir);
            settings.language = Some(language);
        });
        if self.attempt(saved)
            && let Ok(settings) = self.registry.settings()
        {
            self.settings = settings;
        }
    }

    /// Sets what the launcher does once a project's editor has opened, and keeps it.
    pub fn set_after_open(&mut self, after_open: ackee_launcher_core::AfterOpen) {
        let saved = self
            .registry
            .update_settings(|settings| settings.after_open = after_open);
        if self.attempt(saved) {
            self.settings.after_open = after_open;
        }
    }

    /// The folder New Project starts in.
    pub fn projects_dir(&self) -> PathBuf {
        self.settings
            .projects_dir
            .as_deref()
            .map(PathBuf::from)
            .or_else(actions::default_projects_dir)
            .unwrap_or_default()
    }

    // ---- engines -----------------------------------------------------------------------

    /// Puts the engine checkout at `root` on the list, with its programs in `bin`, or where
    /// they are found, or where a debug build will put them.
    pub fn add_engine(&mut self, root: &Path, bin: Option<&Path>, label: &str) -> Option<String> {
        if !engines::is_engine_checkout(root) {
            self.fail(format!(
                "`{}` is not an Ackee engine checkout (it has no `sdk/rust/ackee` and `sdk/cpp`)",
                root.display()
            ));
            return None;
        }
        let bin = bin
            .map(Path::to_path_buf)
            .or_else(|| engines::find_bin(root))
            .unwrap_or_else(|| root.join("target/debug"));
        let (root, bin) = (stored_path(root), stored_path(&bin));
        let added = self
            .registry
            .update_engines(|list| list.add(&root, &bin, label));
        let id = match added {
            Ok(id) => Some(id),
            Err(e) => {
                self.fail(e);
                None
            }
        };
        self.reload_engines();
        self.reload_projects();
        id
    }

    /// Takes an engine off the list. Its files are not touched.
    pub fn remove_engine(&mut self, id: &str) {
        let removed = self
            .registry
            .update_engines(|list| list.remove(id))
            .map(drop);
        self.attempt(removed);
        self.reload_engines();
        self.reload_projects();
    }

    pub fn set_default_engine(&mut self, id: &str) {
        let set = self
            .registry
            .update_engines(|list| list.set_default(id))
            .and_then(|result| result);
        self.attempt(set);
        self.reload_engines();
        self.reload_projects();
    }

    /// Builds an engine's programs into the folder it is listed with.
    pub fn build_engine(&mut self, id: &str, release: bool) -> Result<JobId, String> {
        let row = self
            .engine(id)
            .ok_or_else(|| format!("no engine `{id}` on the list"))?;
        if row.state == EngineState::Missing {
            return Err(format!("the checkout at {} is not there", row.entry.root));
        }
        let (root, bin) = (
            PathBuf::from(&row.entry.root),
            PathBuf::from(&row.entry.bin),
        );
        let title = format!("Building {}", row.entry.title());
        // The programs go to `<target>/debug` or `<target>/release`: the listed folder says
        // which target directory that is.
        let target_dir = bin
            .parent()
            .filter(|target| *target != root.join("target"))
            .map(Path::to_path_buf);
        let command = actions::build_command(&root, release, target_dir.as_deref());
        let built = stored_path(&actions::built_bin_dir(
            &root,
            release,
            target_dir.as_deref(),
        ));
        self.start(
            &title,
            Purpose::BuildEngine {
                engine: id.to_owned(),
                bin: built,
            },
            command,
        )
    }

    /// Runs one of the engine's own scripts that fetches an optional library (`dxc`,
    /// `agility`) into the engine's program folder. The scripts are Microsoft's packages'
    /// own downloaders and save each licence beside what they fetch; the page shows that
    /// before this is called.
    pub fn fetch_optional(&mut self, id: &str, what: &str) -> Result<JobId, String> {
        let row = self
            .engine(id)
            .ok_or_else(|| format!("no engine `{id}` on the list"))?;
        let script = match what {
            "dxc" => "scripts/fetch-dxc.ps1",
            "agility" => "scripts/fetch-agility.ps1",
            other => return Err(format!("nothing fetches `{other}`")),
        };
        let script = Path::new(&row.entry.root).join(script);
        if !script.is_file() {
            return Err(format!("this engine has no `{}`", script.display()));
        }
        let mut command = Command::new("powershell");
        command
            .args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(&script)
            .arg("-Destination")
            .arg(&row.entry.bin);
        let title = format!("Fetching {what} for {}", row.entry.title());
        self.start(
            &title,
            Purpose::Fetch {
                engine: id.to_owned(),
                what: what.to_owned(),
            },
            command,
        )
    }

    // ---- samples -----------------------------------------------------------------------

    /// Plays a sample in the engine's player.
    pub fn play_sample(&mut self, id: &str, dir: &str, title: &str) -> Result<JobId, String> {
        let engine = self.ready_engine(id)?;
        let command = self.ackee(&engine, &["run", dir]);
        self.start(
            &format!("Playing {title}"),
            Purpose::Run {
                project: dir.to_owned(),
            },
            command,
        )
    }

    /// Opens a sample in the engine's editor, where it is: inside the engine.
    pub fn open_sample(&mut self, id: &str, dir: &str, title: &str) -> Result<JobId, String> {
        let engine = self.ready_engine(id)?;
        let command = self.ackee(&engine, &["edit", dir]);
        self.start(
            &format!("Opening {title}"),
            Purpose::Open {
                project: dir.to_owned(),
            },
            command,
        )
    }

    /// Copies a sample out of the engine into `parent/folder`, as a project of the
    /// developer's own.
    pub fn copy_sample(
        &mut self,
        id: &str,
        sample: &str,
        language: &str,
        parent: &Path,
        folder: &str,
    ) -> Result<JobId, String> {
        let engine = self.ready_engine(id)?;
        let parent_text = parent.to_string_lossy().into_owned();
        let command = self.ackee(
            &engine,
            &[
                "samples",
                "copy",
                sample,
                "--lang",
                language,
                "--dir",
                &parent_text,
                "--as",
                folder,
            ],
        );
        self.start(
            &format!("Copying {sample}"),
            Purpose::CopySample {
                sample: sample.to_owned(),
            },
            command,
        )
    }

    /// Whether an engine has been asked something and has not answered yet.
    pub fn is_loading(&self) -> bool {
        self.engines.iter().any(|row| row.info.is_loading())
            || self.templates.values().any(Loadable::is_loading)
            || self.samples.values().any(Loadable::is_loading)
            || self.doctor.values().any(Loadable::is_loading)
    }

    /// Whether any job is still running: the window says so before it closes.
    pub fn busy(&self) -> bool {
        self.jobs.iter().any(|tracked| tracked.job.is_running())
    }
}
