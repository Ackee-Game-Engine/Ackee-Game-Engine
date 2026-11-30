//! The editor's side of the Ackee Launcher (Phase 93h).
//!
//! - **Starting.** With no project to open, `ackee_editor` starts the launcher and exits
//!   ([`decide`]); `--no-project` keeps the empty scene it used to open.
//! - **While a project is open** in a window, the editor holds the project's lock, so the
//!   launcher can say it is open, and answers the launcher's request to come forward
//!   ([`ProjectSession`]). Opening a project also puts it on the launcher's list
//!   ([`record_project`]).
//! - **Other projects.** File > Recent Projects ([`recent_projects`]), Open Project
//!   ([`project_dir`]) and Templates & Samples ([`new_project`]) all go through the `ackee`
//!   beside the editor ([`edit`]): another project opens in an editor of its own, built first,
//!   as it would from a terminal or from the launcher.
//!
//! The lists and the lock are `ackee_launcher_core`'s; nothing here links the launcher.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ackee_launcher_core::editor_lock::{EditorLock, FocusWatch};
use ackee_launcher_core::{ProjectState, Registry, inspect, same_path, stored_path};
use ackee_project::{Language, MANIFEST_FILE};

/// The variable that names the launcher to start, instead of the one beside the editor.
pub const LAUNCHER_ENV: &str = "ACKEE_LAUNCHER";

/// How often an open project's editor looks for the launcher's request to come forward.
pub const FOCUS_POLL: Duration = Duration::from_secs(1);

/// How many projects File > Recent Projects lists.
pub const RECENT_PROJECTS: usize = 10;

/// How long `ackee new` may take before the panel gives up on it. A template copies a few
/// hundred files; this is for a disk that has stopped answering.
const NEW_PROJECT_TIMEOUT: Duration = Duration::from_secs(300);

// ----- Starting ---------------------------------------------------------------------------

/// What the command line asked for, as far as starting goes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StartArgs {
    /// `--project` named one.
    pub project: bool,
    /// `--scene` named a scene to open, with or without a project.
    pub scene: bool,
    /// `--screenshot`: a tool's run with no window.
    pub screenshot: bool,
    /// `--no-project`: the empty scene, whatever else is true.
    pub no_project: bool,
}

/// What `ackee_editor` does when it starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    /// Open the editor, on whatever the command line named.
    Editor,
    /// Nothing to open: start this launcher, and exit.
    Launcher(PathBuf),
    /// Nothing to open and no launcher to start: open the editor on an empty scene, as it
    /// always did, and say that the launcher was not found.
    EditorWithoutLauncher,
}

/// Decides how to start. The launcher takes the place of the empty scene, and of nothing
/// else: a project, a scene, a screenshot or `--no-project` all open the editor.
pub fn decide(args: StartArgs, launcher: Option<PathBuf>) -> Start {
    if args.project || args.scene || args.screenshot || args.no_project {
        return Start::Editor;
    }
    match launcher {
        Some(launcher) => Start::Launcher(launcher),
        None => Start::EditorWithoutLauncher,
    }
}

/// The launcher this editor would start: [`LAUNCHER_ENV`] where it is set, else
/// `ackee_launcher` beside this program. `None` where that file is not there.
pub fn launcher_program() -> Option<PathBuf> {
    launcher_from(
        std::env::var_os(LAUNCHER_ENV),
        std::env::current_exe().ok().as_deref(),
    )
}

fn launcher_from(named: Option<OsString>, editor: Option<&Path>) -> Option<PathBuf> {
    let program = match named.filter(|name| !name.is_empty()) {
        Some(named) => PathBuf::from(named),
        None => sibling(editor?, "ackee_launcher"),
    };
    program.is_file().then_some(program)
}

/// One of the engine's programs beside `program`.
fn sibling(program: &Path, name: &str) -> PathBuf {
    program.with_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

/// Starts the launcher and does not wait for it.
pub fn start_launcher(launcher: &Path) -> Result<(), String> {
    Command::new(launcher)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| format!("cannot start `{}`: {e}", launcher.display()))
}

/// Starts the launcher from a running editor (File > Project Launcher), which stays open.
pub fn open_launcher() -> Result<(), String> {
    let launcher = launcher_program().ok_or_else(|| {
        format!(
            "the launcher is not beside the editor; build it with `cargo build -p \
             ackee_launcher`, or name one with {LAUNCHER_ENV}"
        )
    })?;
    start_launcher(&launcher)
}

// ----- Other projects ---------------------------------------------------------------------

/// The `ackee` beside the editor, which builds and opens projects and makes new ones.
fn ackee_program() -> Result<PathBuf, String> {
    let editor = std::env::current_exe().map_err(|e| e.to_string())?;
    let ackee = sibling(&editor, "ackee");
    if ackee.is_file() {
        Ok(ackee)
    } else {
        Err(format!(
            "`ackee` is not beside the editor (`{}`); build it with `cargo build -p ackee_cli`",
            ackee.display()
        ))
    }
}

/// Opens a project in a new editor, through `ackee edit` (which builds its module first and
/// puts it on the launcher's list). The project open in this window stays as it is.
pub fn edit(project: &Path) -> Result<(), String> {
    let ackee =
        ackee_program().map_err(|e| format!("{e}, or run `ackee edit {}`", project.display()))?;
    Command::new(ackee)
        .arg("edit")
        .arg(project)
        .spawn()
        .map(drop)
        .map_err(|e| format!("cannot start `ackee edit`: {e}"))
}

/// The folder typed into Open Project, if it is a project: a folder with an `ackee.toml`. A
/// path to the `ackee.toml` itself is taken as its folder.
pub fn project_dir(typed: &str) -> Result<PathBuf, String> {
    let typed = typed.trim().trim_matches('"');
    if typed.is_empty() {
        return Err("Type the project's folder: the one with `ackee.toml` in it.".to_owned());
    }
    let mut dir = PathBuf::from(typed);
    if dir.file_name().is_some_and(|name| name == MANIFEST_FILE) && dir.is_file() {
        dir.pop();
    }
    if !dir.is_dir() {
        return Err(format!("`{}` is not a folder.", dir.display()));
    }
    if !dir.join(MANIFEST_FILE).is_file() {
        return Err(format!(
            "`{}` is not an Ackee project: it has no `{MANIFEST_FILE}`.",
            dir.display()
        ));
    }
    Ok(dir)
}

/// A row of File > Recent Projects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentProject {
    pub title: String,
    pub dir: PathBuf,
}

/// The projects File > Recent Projects offers: the launcher's list in its own order (pinned
/// first, then the most recently opened), without the project open here and without those
/// whose folder is gone, and no more than [`RECENT_PROJECTS`] of them.
pub fn recent_projects(registry: &Registry, current: Option<&Path>) -> Vec<RecentProject> {
    let Ok(list) = registry.projects() else {
        return Vec::new();
    };
    let current = current.map(stored_path);
    list.sorted()
        .into_iter()
        .filter(|entry| {
            current
                .as_deref()
                .is_none_or(|current| !same_path(current, &entry.path))
        })
        .map(|entry| inspect(Path::new(&entry.path)))
        .filter(|info| info.state != ProjectState::Missing)
        .take(RECENT_PROJECTS)
        .map(|info| RecentProject {
            title: info.title,
            dir: info.dir,
        })
        .collect()
}

/// [`recent_projects`] from the developer's own list. No list, or one that cannot be read, is
/// an empty menu.
pub fn recent_projects_now(current: Option<&Path>) -> Vec<RecentProject> {
    Registry::open()
        .map(|registry| recent_projects(&registry, current))
        .unwrap_or_default()
}

/// What `ackee new` made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub dir: PathBuf,
    /// What `ackee` said it did, in its own words.
    pub message: String,
}

/// The arguments of the `ackee new` that makes `name` in `parent`: the same ones the
/// launcher's New Project gives it.
pub fn new_project_args(
    parent: &Path,
    name: &str,
    language: Language,
    template: &str,
) -> Vec<String> {
    let language = match language {
        Language::Cpp => "cpp",
        Language::Rust => "rust",
        Language::Graph => "graph",
    };
    let mut args = vec![
        "new".to_owned(),
        name.to_owned(),
        "--lang".to_owned(),
        language.to_owned(),
        "--dir".to_owned(),
        parent.to_string_lossy().into_owned(),
    ];
    if !template.is_empty() {
        args.extend(["--template".to_owned(), template.to_owned()]);
    }
    args
}

/// Makes a project from a template, as the launcher's New Project does: through `ackee new`,
/// which also puts it on the launcher's list. An error is `ackee`'s own text.
pub fn new_project(
    parent: &Path,
    name: &str,
    language: Language,
    template: &str,
) -> Result<Made, String> {
    new_project_with(&ackee_program()?, parent, name, language, template)
}

fn new_project_with(
    ackee: &Path,
    parent: &Path,
    name: &str,
    language: Language,
    template: &str,
) -> Result<Made, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("The game needs a name.".to_owned());
    }
    let args = new_project_args(parent, name, language, template);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let ran = ackee_launcher_core::probe::run(ackee, &args, NEW_PROJECT_TIMEOUT)?;
    if !ran.success {
        return Err(said(&ran.stderr, &ran.stdout));
    }
    let dir = parent.join(name);
    if !dir.join(MANIFEST_FILE).is_file() {
        return Err(format!(
            "`ackee new` finished, but `{}` has no `{MANIFEST_FILE}`",
            dir.display()
        ));
    }
    let message = ran
        .stdout
        .lines()
        .find(|line| !line.trim().is_empty())
        .map_or_else(
            || format!("created {}", dir.display()),
            |line| line.trim().to_owned(),
        );
    Ok(Made { dir, message })
}

/// What a failed `ackee` said: its error output without the `error: ` it starts with, or
/// whatever it printed where it said nothing there.
fn said(stderr: &str, stdout: &str) -> String {
    let text = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    let text = text.trim();
    let text = text.strip_prefix("error: ").unwrap_or(text);
    if text.is_empty() {
        "`ackee new` failed without saying why".to_owned()
    } else {
        text.to_owned()
    }
}

// ----- While a project is open ----------------------------------------------------------

/// Puts the project in `dir` on the launcher's list as opened now. A failure is only logged:
/// the list is a convenience, and no editor fails to open for want of it.
pub fn record_project(dir: &Path) {
    let recorded = Registry::open().and_then(|registry| record_project_in(&registry, dir));
    if let Err(error) = recorded {
        ackee_engine::core::log::warn!(%error, "the launcher's project list was not updated");
    }
}

fn record_project_in(registry: &Registry, dir: &Path) -> Result<(), String> {
    registry
        .update_projects(|list| list.record(&stored_path(dir), ackee_launcher_core::now()))
        .map(drop)
}

/// A windowed editor's hold on its project: the lock that tells the launcher it is open, and
/// the watch for the launcher's request to come forward. Dropping it lets the project go.
#[derive(Debug)]
pub struct ProjectSession {
    dir: PathBuf,
    /// `None` where another editor already has the project: this one carries on without it.
    lock: Option<EditorLock>,
    focus: FocusWatch,
    asked: Instant,
}

impl ProjectSession {
    /// Takes the project in `dir` for this editor. Never fails: an editor that cannot have
    /// the lock still opens, and says why in the log.
    pub fn open(dir: &Path) -> Self {
        let lock = match EditorLock::acquire(dir) {
            Ok(Some(lock)) => Some(lock),
            Ok(None) => {
                ackee_engine::core::log::warn!(
                    project = %dir.display(),
                    "this project is already open in another editor; the launcher will show \
                     that one"
                );
                None
            }
            Err(error) => {
                ackee_engine::core::log::warn!(%error, "the project's editor lock was not taken");
                None
            }
        };
        Self {
            dir: dir.to_path_buf(),
            lock,
            focus: FocusWatch::new(dir),
            asked: Instant::now(),
        }
    }

    /// The project's folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Whether this editor is the one the launcher shows as having the project open.
    pub fn holds_lock(&self) -> bool {
        self.lock.is_some()
    }

    /// Whether the launcher has asked this editor to come forward. Looks at most once every
    /// [`FOCUS_POLL`], however often it is asked: the window loop calls it every turn.
    pub fn focus_requested(&mut self, now: Instant) -> bool {
        if now.saturating_duration_since(self.asked) < FOCUS_POLL {
            return false;
        }
        self.asked = now;
        // Only the editor the launcher shows as open answers: a second editor on the same
        // project would otherwise come forward with it.
        self.lock.is_some() && self.focus.requested()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_launcher_core::editor_lock::{LOCK_FILE, editor_is_open, request_focus};

    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/ackee-test-scratch/editor-launcher")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn project(dir: &Path, title: &str) {
        std::fs::create_dir_all(dir).unwrap();
        let name = dir.file_name().unwrap().to_string_lossy();
        std::fs::write(
            dir.join(MANIFEST_FILE),
            format!("[project]\nname = \"{name}\"\ntitle = \"{title}\"\nlanguage = \"rust\"\n"),
        )
        .unwrap();
    }

    #[test]
    fn the_launcher_takes_the_place_of_the_empty_scene_and_nothing_else() {
        let launcher = || Some(PathBuf::from("ackee_launcher"));
        let args = StartArgs::default;
        // No arguments: the launcher, and the editor exits.
        assert_eq!(
            decide(args(), launcher()),
            Start::Launcher("ackee_launcher".into())
        );
        // Anything to open, or a tool's run, opens the editor.
        for asked in [
            StartArgs {
                project: true,
                ..args()
            },
            StartArgs {
                scene: true,
                ..args()
            },
            StartArgs {
                screenshot: true,
                ..args()
            },
            StartArgs {
                no_project: true,
                ..args()
            },
        ] {
            assert_eq!(decide(asked, launcher()), Start::Editor, "{asked:?}");
            assert_eq!(decide(asked, None), Start::Editor, "{asked:?}");
        }
        // No launcher built: the empty scene, as before, with a line saying so.
        assert_eq!(decide(args(), None), Start::EditorWithoutLauncher);
    }

    #[test]
    fn the_launcher_is_the_one_named_or_the_one_beside_the_editor() {
        let dir = scratch("programs");
        let editor = sibling(&dir.join("x"), "ackee_editor");
        let beside = sibling(&editor, "ackee_launcher");
        let named = dir.join("my_launcher");
        // Neither is there.
        assert_eq!(launcher_from(None, Some(&editor)), None);
        assert_eq!(
            launcher_from(Some(named.clone().into()), Some(&editor)),
            None
        );

        std::fs::write(&beside, "").unwrap();
        assert_eq!(launcher_from(None, Some(&editor)), Some(beside.clone()));
        // An empty variable is no name.
        assert_eq!(
            launcher_from(Some(OsString::new()), Some(&editor)),
            Some(beside.clone())
        );
        // A name that is not there does not fall back: the developer asked for that one.
        assert_eq!(
            launcher_from(Some(named.clone().into()), Some(&editor)),
            None
        );
        std::fs::write(&named, "").unwrap();
        assert_eq!(
            launcher_from(Some(named.clone().into()), Some(&editor)),
            Some(named)
        );
        assert_eq!(launcher_from(None, None), None);
    }

    /// 93h's test: the lock is removed on exit, and a stale one does not stop a project
    /// opening.
    #[test]
    fn a_session_holds_the_lock_until_it_ends_and_a_stale_lock_is_no_lock() {
        let dir = scratch("lock");
        assert!(!editor_is_open(&dir));

        let session = ProjectSession::open(&dir);
        assert!(session.holds_lock());
        assert_eq!(session.dir(), dir);
        assert!(editor_is_open(&dir), "the launcher sees it open");

        // A second editor on the same project opens, without the lock.
        let second = ProjectSession::open(&dir);
        assert!(!second.holds_lock());
        drop(second);
        assert!(
            editor_is_open(&dir),
            "the second leaving does not let go of the first's"
        );

        drop(session);
        assert!(!editor_is_open(&dir));
        assert!(!dir.join(LOCK_FILE).exists(), "removed on exit");

        // A file left by an editor that was killed is not a lock.
        std::fs::write(dir.join(LOCK_FILE), "4242").unwrap();
        assert!(!editor_is_open(&dir));
        let after_a_crash = ProjectSession::open(&dir);
        assert!(after_a_crash.holds_lock());
        assert!(editor_is_open(&dir));
    }

    #[test]
    fn a_session_answers_the_launcher_once_and_no_more_than_once_a_second() {
        let dir = scratch("focus");
        // A request from before this editor opened was for one that is gone.
        request_focus(&dir).unwrap();
        let mut session = ProjectSession::open(&dir);
        let start = Instant::now();
        let later = |seconds: f32| start + Duration::from_secs_f32(seconds + 1.0);
        assert!(!session.focus_requested(later(0.0)));

        request_focus(&dir).unwrap();
        // Asked again too soon: it does not even look.
        assert!(!session.focus_requested(later(0.5)));
        assert!(session.focus_requested(later(1.0)));
        assert!(!session.focus_requested(later(2.0)), "answered once");

        // An editor without the lock is not the one the launcher means.
        let mut second = ProjectSession::open(&dir);
        request_focus(&dir).unwrap();
        assert!(!second.focus_requested(later(10.0)));
        assert!(session.focus_requested(later(10.0)));
    }

    #[test]
    fn opening_a_project_puts_it_on_the_list() {
        let dir = scratch("record");
        let registry = Registry::at(dir.join("user"));
        let game = dir.join("my_game");
        project(&game, "My Game");
        record_project_in(&registry, &game).unwrap();
        record_project_in(&registry, &game).unwrap();
        let list = registry.projects().unwrap();
        assert_eq!(list.projects.len(), 1, "once, however often it is opened");
        assert!(same_path(&list.projects[0].path, &stored_path(&game)));
        assert!(list.projects[0].last_opened > 0);
    }

    #[test]
    fn recent_projects_are_the_launchers_list_without_this_one_or_the_missing() {
        let dir = scratch("recent");
        let registry = Registry::at(dir.join("user"));
        let games: Vec<PathBuf> = (0..13).map(|i| dir.join(format!("game_{i:02}"))).collect();
        for (index, game) in games.iter().enumerate() {
            project(game, &format!("Game {index}"));
        }
        let gone = dir.join("gone");
        registry
            .update_projects(|list| {
                for (index, game) in games.iter().enumerate() {
                    list.record(&stored_path(game), 1000 + index as u64);
                }
                list.record(&stored_path(&gone), 5000);
                list.pin(&stored_path(&games[0]), true);
            })
            .unwrap();

        // The newest is open here.
        let recent = recent_projects(&registry, Some(&games[12]));
        let titles: Vec<&str> = recent.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Game 0", "Game 11", "Game 10", "Game 9", "Game 8", "Game 7", "Game 6", "Game 5",
                "Game 4", "Game 3"
            ],
            "pinned first, then newest first, ten of them, without the open one or the missing"
        );
        assert_eq!(recent[1].dir, PathBuf::from(stored_path(&games[11])));

        // With nothing open, the newest is offered too.
        let all = recent_projects(&registry, None);
        assert_eq!(all[1].title, "Game 12");
        // No list at all is an empty menu, not an error.
        assert!(recent_projects(&Registry::at(dir.join("nobody")), None).is_empty());
    }

    #[test]
    fn open_project_takes_a_folder_with_a_manifest() {
        let dir = scratch("open");
        let game = dir.join("my_game");
        project(&game, "My Game");
        assert_eq!(project_dir(&game.to_string_lossy()), Ok(game.clone()));
        // Pasted with quotes and spaces, as Explorer's "Copy as path" gives it.
        assert_eq!(
            project_dir(&format!("  \"{}\" ", game.display())),
            Ok(game.clone())
        );
        // The manifest itself names its folder.
        assert_eq!(
            project_dir(&game.join(MANIFEST_FILE).to_string_lossy()),
            Ok(game)
        );
        let problem = project_dir(&dir.to_string_lossy()).unwrap_err();
        assert!(problem.contains("not an Ackee project"), "{problem}");
        let problem = project_dir(&dir.join("nowhere").to_string_lossy()).unwrap_err();
        assert!(problem.contains("not a folder"), "{problem}");
        assert!(project_dir("   ").is_err());
    }

    #[test]
    fn a_new_project_is_asked_of_ackee_as_the_launcher_asks() {
        let args = new_project_args(Path::new("D:/games"), "my_game", Language::Rust, "fps");
        assert_eq!(
            args,
            [
                "new",
                "my_game",
                "--lang",
                "rust",
                "--dir",
                "D:/games",
                "--template",
                "fps"
            ]
        );
        let blank = new_project_args(Path::new("games"), "g", Language::Cpp, "");
        assert_eq!(blank, ["new", "g", "--lang", "cpp", "--dir", "games"]);
        assert_eq!(
            new_project_args(Path::new("."), "g", Language::Graph, "")[3],
            "graph"
        );
    }

    #[test]
    fn a_failed_ackee_is_quoted_without_its_prefix() {
        assert_eq!(
            said("error: `my game` is not a valid project name\n", ""),
            "`my game` is not a valid project name"
        );
        assert_eq!(said("  \n", "it went wrong\n"), "it went wrong");
        assert_eq!(said("", ""), "`ackee new` failed without saying why");
        // No `ackee` at all is said plainly, and nothing is made.
        let missing = Path::new("no/such/ackee");
        let error = new_project_with(missing, Path::new("."), "g", Language::Rust, "fps");
        assert!(error.unwrap_err().contains("cannot start"));
        let unnamed = new_project_with(missing, Path::new("."), "  ", Language::Rust, "fps");
        assert_eq!(unnamed.unwrap_err(), "The game needs a name.");
    }
}
