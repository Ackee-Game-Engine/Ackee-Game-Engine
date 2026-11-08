//! Source control (Phase 84b, ADR 0113): Git with LFS, and Perforce, through their command
//! lines.
//!
//! The editor never links a version-control library. It runs `git` or `p4` as a person
//! would, in the workspace, and reads their machine-readable output: `git status
//! --porcelain -z`, `git check-attr`, `git lfs locks --json`, `p4 -ztag fstat`. That keeps
//! the files exactly as the team's own tools see them, credentials and hooks included.
//!
//! What the editor does with it:
//!
//! - **Status** for the content browser ([`SourceControl::status`]): modified, added,
//!   deleted, untracked, conflicted, opened for edit, out of date, and who holds a lock.
//! - **Locks** for binary assets: Git LFS's `lockable` files and Perforce's exclusive
//!   (`+l`) files ([`SourceControl::lock`], [`SourceControl::unlock`],
//!   [`SourceControl::locks`]).
//! - **Checking out on edit** ([`SourceControl::check_out`]): before the editor writes a
//!   file, a lockable Git LFS file is locked and a Perforce file is opened for edit (or
//!   marked for add when it is new). It is off unless `ackee.toml` asks for it
//!   (`[source_control] checkout_on_edit = true`), since a lock reaches the team's server.
//!
//! Every call names the program it runs ([`SourceControlSection`]'s `git` and `p4`), so a
//! test puts a script there that records its arguments and answers from a file, and no
//! test reaches a real server.

pub mod git;
pub mod perforce;

use std::path::{Path, PathBuf};
use std::process::Command;

use ackee_project::SourceControlSection;
use serde::Serialize;

/// What a file is to source control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileState {
    /// Tracked and the same as the last commit (Git) or the revision held (Perforce).
    Unchanged,
    /// Changed in the working tree, not yet committed (Git).
    Modified,
    /// New, and staged (Git) or opened for add (Perforce).
    Added,
    /// Deleted in the working tree, or opened for delete.
    Deleted,
    /// Renamed or moved, staged as such (Git) or opened for move (Perforce).
    Renamed,
    /// Not under source control yet.
    Untracked,
    /// Ignored by the workspace's rules.
    Ignored,
    /// Both sides of a merge changed it.
    Conflicted,
    /// Opened for edit in this workspace (Perforce).
    CheckedOut,
    /// A newer revision is on the server than the one held (Perforce).
    OutOfDate,
}

impl FileState {
    pub fn name(self) -> &'static str {
        match self {
            FileState::Unchanged => "unchanged",
            FileState::Modified => "modified",
            FileState::Added => "added",
            FileState::Deleted => "deleted",
            FileState::Renamed => "renamed",
            FileState::Untracked => "untracked",
            FileState::Ignored => "ignored",
            FileState::Conflicted => "conflicted",
            FileState::CheckedOut => "checked_out",
            FileState::OutOfDate => "out_of_date",
        }
    }

    /// One letter for a badge in the content browser, as `git status -s` and P4V show them.
    pub fn letter(self) -> &'static str {
        match self {
            FileState::Unchanged => "",
            FileState::Modified => "M",
            FileState::Added => "A",
            FileState::Deleted => "D",
            FileState::Renamed => "R",
            FileState::Untracked => "?",
            FileState::Ignored => "!",
            FileState::Conflicted => "U",
            FileState::CheckedOut => "E",
            FileState::OutOfDate => "↓",
        }
    }
}

/// A lock on a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Lock {
    /// The path relative to the workspace root, with forward slashes.
    pub path: String,
    /// Who holds it: the LFS server's owner name, or Perforce's `user@workspace`.
    pub owner: String,
    /// Whether this workspace holds it.
    pub mine: bool,
    /// The server's id for it (Git LFS); empty for Perforce.
    pub id: String,
}

/// One file's status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileStatus {
    /// The path relative to the workspace root, with forward slashes.
    pub path: String,
    pub state: FileState,
    /// Whether the file takes a lock before it is changed: Git LFS's `lockable` attribute,
    /// Perforce's exclusive `+l` file type.
    pub lockable: bool,
    pub lock: Option<Lock>,
}

impl FileStatus {
    pub fn unchanged(path: String) -> Self {
        Self {
            path,
            state: FileState::Unchanged,
            lockable: false,
            lock: None,
        }
    }

    /// Whether someone else holds the file's lock, so this workspace should not change it.
    pub fn locked_by_other(&self) -> bool {
        self.lock.as_ref().is_some_and(|lock| !lock.mine)
    }
}

/// Which program the workspace is under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Git,
    Perforce,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Git => "git",
            Kind::Perforce => "perforce",
        }
    }
}

/// Runs a version-control program in the workspace and reads its output.
#[derive(Debug, Clone)]
pub struct Cli {
    /// The program: `git`, `p4`, or a path to one (a test's script, a team's wrapper).
    pub program: PathBuf,
    /// Where it runs: the workspace root.
    pub dir: PathBuf,
}

impl Cli {
    /// Runs `program args...` in the workspace; its standard output, or why it failed.
    pub fn run(&self, args: &[&str]) -> Result<String, String> {
        let output = Command::new(&self.program)
            .args(args)
            .current_dir(&self.dir)
            // Git must never stop to ask for a password or an editor: the editor has no
            // terminal to answer in.
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EDITOR", "true")
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|error| format!("cannot run `{}`: {error}", self.program.display()))?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        if output.status.success() {
            Ok(stdout)
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let message = stderr.trim();
            let message = if message.is_empty() {
                stdout.trim()
            } else {
                message
            };
            Err(format!(
                "`{} {}` failed: {message}",
                self.program
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                args.first().copied().unwrap_or_default()
            ))
        }
    }

    /// Runs it with `input` on its standard input (`git check-attr --stdin`).
    pub fn run_with_input(&self, args: &[&str], input: &str) -> Result<String, String> {
        use std::io::Write;
        let mut child = Command::new(&self.program)
            .args(args)
            .current_dir(&self.dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|error| format!("cannot run `{}`: {error}", self.program.display()))?;
        if let Some(mut stdin) = child.stdin.take() {
            // Written on a thread of its own: a long list fills the pipe before the program
            // has answered, and both would wait for each other.
            let input = input.to_owned();
            std::thread::spawn(move || {
                let _ = stdin.write_all(input.as_bytes());
            });
        }
        let output = child
            .wait_with_output()
            .map_err(|error| format!("`{}` failed: {error}", self.program.display()))?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            Err(format!(
                "`{} {}` failed: {}",
                self.program.display(),
                args.first().copied().unwrap_or_default(),
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    }

    /// Runs it and returns both outputs and whether it succeeded, for commands such as
    /// `p4 fstat` that report a missing file on stderr and still answer for the rest.
    pub fn run_lenient(&self, args: &[&str]) -> Result<(String, String, bool), String> {
        let output = Command::new(&self.program)
            .args(args)
            .current_dir(&self.dir)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|error| format!("cannot run `{}`: {error}", self.program.display()))?;
        Ok((
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
            output.status.success(),
        ))
    }
}

/// A workspace under Git or Perforce.
#[derive(Debug, Clone)]
pub enum SourceControl {
    Git(git::Git),
    Perforce(perforce::Perforce),
}

/// A path as the workspace names it: absolute, with `\\?\` and `..` gone, even for a file
/// that does not exist yet (its folder is resolved instead).
pub fn absolute(path: &Path) -> PathBuf {
    if let Ok(full) = ackee_project::normalize(path) {
        return full;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => absolute(parent).join(name),
        _ => path.to_path_buf(),
    }
}

/// `path` relative to `root`, with forward slashes, when it is inside it.
pub fn relative(root: &Path, path: &Path) -> Option<String> {
    let full = absolute(path);
    let relative = full.strip_prefix(root).ok()?;
    Some(relative.to_string_lossy().replace('\\', "/"))
}

impl SourceControl {
    /// The provider `ackee.toml` names for the project in `dir`, or the one `auto` finds:
    /// Git when a `.git` is in `dir` or a folder above it, Perforce when a `P4CONFIG` file
    /// is (or `P4CLIENT` is set). `None` when there is neither, or `provider = "none"`.
    pub fn open(dir: &Path, config: &SourceControlSection) -> Result<Option<Self>, String> {
        let dir = absolute(dir);
        let git = || git::Git::open(&dir, &config.git).map(SourceControl::Git);
        let p4 = || perforce::Perforce::open(&dir, &config.p4).map(SourceControl::Perforce);
        match config.provider.as_str() {
            "none" | "" => Ok(None),
            "git" => git().map(Some),
            "perforce" | "p4" => p4().map(Some),
            "auto" => {
                if find_upwards(&dir, ".git").is_some() {
                    return git().map(Some);
                }
                let p4config = std::env::var("P4CONFIG").unwrap_or_else(|_| ".p4config".into());
                if find_upwards(&dir, &p4config).is_some() || std::env::var_os("P4CLIENT").is_some()
                {
                    return p4().map(Some);
                }
                Ok(None)
            }
            other => Err(format!(
                "`[source_control] provider = \"{other}\"` is not one of auto, git, perforce, none"
            )),
        }
    }

    pub fn kind(&self) -> Kind {
        match self {
            SourceControl::Git(_) => Kind::Git,
            SourceControl::Perforce(_) => Kind::Perforce,
        }
    }

    /// The workspace root every path in an answer is relative to.
    pub fn root(&self) -> &Path {
        match self {
            SourceControl::Git(git) => &git.cli.dir,
            SourceControl::Perforce(p4) => &p4.cli.dir,
        }
    }

    /// `path` as the workspace names it.
    pub fn relative(&self, path: &Path) -> Result<String, String> {
        relative(self.root(), path).ok_or_else(|| {
            format!(
                "`{}` is outside the workspace at `{}`",
                path.display(),
                self.root().display()
            )
        })
    }

    /// The status of every file under `paths` (files or folders) that is not unchanged, and
    /// of every file named directly, unchanged or not. Locks are the ones this workspace
    /// knows of without asking the server (Git LFS's cache of its own, Perforce's fstat).
    pub fn status(&self, paths: &[PathBuf]) -> Result<Vec<FileStatus>, String> {
        let relative: Vec<String> = paths
            .iter()
            .map(|path| self.relative(path))
            .collect::<Result<_, _>>()?;
        match self {
            SourceControl::Git(git) => git.status(&relative),
            SourceControl::Perforce(p4) => p4.status(&relative),
        }
    }

    /// Every lock on the server under `paths` (all of them when empty).
    pub fn locks(&self, paths: &[PathBuf]) -> Result<Vec<Lock>, String> {
        let relative: Vec<String> = paths
            .iter()
            .map(|path| self.relative(path))
            .collect::<Result<_, _>>()?;
        match self {
            SourceControl::Git(git) => git.locks(&relative),
            SourceControl::Perforce(p4) => p4.locks(&relative),
        }
    }

    /// Locks files so no one else changes them.
    pub fn lock(&self, paths: &[PathBuf]) -> Result<Vec<Lock>, String> {
        let mut locks = Vec::new();
        for path in paths {
            let relative = self.relative(path)?;
            locks.push(match self {
                SourceControl::Git(git) => git.lock(&relative)?,
                SourceControl::Perforce(p4) => p4.lock(&relative)?,
            });
        }
        Ok(locks)
    }

    /// Gives locks back; `force` takes someone else's (Git LFS's `--force`, an admin's
    /// `p4 unlock -f`).
    pub fn unlock(&self, paths: &[PathBuf], force: bool) -> Result<(), String> {
        for path in paths {
            let relative = self.relative(path)?;
            match self {
                SourceControl::Git(git) => git.unlock(&relative, force)?,
                SourceControl::Perforce(p4) => p4.unlock(&relative, force)?,
            }
        }
        Ok(())
    }

    /// Readies files for a change: locks a lockable Git LFS file this workspace does not
    /// hold, opens a Perforce file for edit, or marks a new one for add. A file someone else
    /// has locked is refused, naming them. Returns what was done to each, one line a file;
    /// nothing for a file that needed nothing.
    pub fn check_out(&self, paths: &[PathBuf]) -> Result<Vec<String>, String> {
        let mut done = Vec::new();
        for path in paths {
            let relative = self.relative(path)?;
            let did = match self {
                SourceControl::Git(git) => git.check_out(&relative)?,
                SourceControl::Perforce(p4) => p4.check_out(&relative, path.exists())?,
            };
            if let Some(did) = did {
                done.push(did);
            }
        }
        Ok(done)
    }
}

/// `name` in `dir` or the nearest folder above it that has one.
fn find_upwards(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut here = Some(dir);
    while let Some(folder) = here {
        let candidate = folder.join(name);
        if candidate.exists() {
            return Some(candidate);
        }
        here = folder.parent();
    }
    None
}

/// The provider an editor works through, opened on first use from the project's
/// `ackee.toml`, and the status the content browser last read.
#[derive(Debug, Default)]
pub struct Workspace {
    /// `None` until first asked; `Some(None)` when the project has no source control.
    pub(crate) provider: Option<Option<SourceControl>>,
    /// Whether the editor checks files out before it writes them; `None` until set, when
    /// `ackee.toml` says.
    pub(crate) checkout_on_edit: Option<bool>,
    /// Why the provider could not be opened, said once.
    pub(crate) error: Option<String>,
    /// The content browser's last status, refreshed on a thread of its own.
    pub(crate) cache: StatusCache,
    /// The Source Control tab's status of the whole asset folder, kept apart from the content
    /// browser's so the two never take turns reading.
    pub(crate) overview: StatusCache,
    /// Everyone's locks as the server last said, read only when asked.
    pub(crate) server_locks: ServerLocks,
    /// A lock, unlock or check-out running on a worker thread.
    pub(crate) task: Option<RunningTask>,
}

/// What a background source control task does to its files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskKind {
    Lock,
    Unlock { force: bool },
    CheckOut,
}

impl TaskKind {
    /// The verb for a message: "Locked 3 files".
    pub fn done(self) -> &'static str {
        match self {
            TaskKind::Lock => "Locked",
            TaskKind::Unlock { .. } => "Unlocked",
            TaskKind::CheckOut => "Checked out",
        }
    }
}

/// A finished background task: what it was, how many files, and what came of it (each
/// file's line on success, the provider's refusal otherwise).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskOutcome {
    pub kind: TaskKind,
    pub files: usize,
    pub result: Result<Vec<String>, String>,
}

#[derive(Debug)]
pub(crate) struct RunningTask {
    kind: TaskKind,
    files: usize,
    receive: std::sync::mpsc::Receiver<Result<Vec<String>, String>>,
}

/// Every lock the server holds under the asset folder, read on a worker thread.
#[derive(Debug, Default)]
pub struct ServerLocks {
    pub locks: Vec<Lock>,
    /// Why the last read failed.
    pub error: Option<String>,
    /// When the last read finished; `None` before the first.
    pub read_at: Option<std::time::Instant>,
    pending: Option<std::sync::mpsc::Receiver<Result<Vec<Lock>, String>>>,
}

impl ServerLocks {
    /// Whether a read is on its way.
    pub fn reading(&self) -> bool {
        self.pending.is_some()
    }

    fn poll(&mut self, provider: &SourceControl, folders: &[PathBuf], refresh: bool) {
        if let Some(pending) = &self.pending {
            match pending.try_recv() {
                Ok(result) => {
                    self.pending = None;
                    self.read_at = Some(std::time::Instant::now());
                    match result {
                        Ok(mut locks) => {
                            locks.sort_by(|a, b| a.path.cmp(&b.path));
                            self.locks = locks;
                            self.error = None;
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.pending = None,
            }
        }
        if !refresh {
            return;
        }
        let (send, receive) = std::sync::mpsc::channel();
        let provider = provider.clone();
        let folders = folders.to_vec();
        let started = std::thread::Builder::new()
            .name("ackee-source-control-locks".into())
            .spawn(move || {
                let _ = send.send(provider.locks(&folders));
            });
        if started.is_ok() {
            self.pending = Some(receive);
        }
    }
}

/// Status read on a worker thread, so the content browser never waits for `git status`.
#[derive(Debug, Default)]
pub struct StatusCache {
    /// By path relative to the workspace root.
    pub files: std::collections::HashMap<String, FileStatus>,
    /// The workspace root the paths are relative to.
    root: PathBuf,
    /// Folders as the workspace names them, so a tile's lookup costs no system call.
    folder_names: std::cell::RefCell<std::collections::HashMap<PathBuf, Option<String>>>,
    /// The folders asked for, and when they were last read.
    read_at: Option<std::time::Instant>,
    folders: Vec<PathBuf>,
    pending: Option<std::sync::mpsc::Receiver<Result<Vec<FileStatus>, String>>>,
    /// Whether a read has finished.
    finished: bool,
    /// Why the last read failed.
    pub error: Option<String>,
}

/// How long a status is shown before it is read again.
pub const STATUS_REFRESH: std::time::Duration = std::time::Duration::from_secs(3);

impl StatusCache {
    /// Takes a finished read, and starts another if `folders` changed or the last one is
    /// older than [`STATUS_REFRESH`] (or `force`).
    pub fn poll(&mut self, provider: &SourceControl, folders: &[PathBuf], force: bool) {
        if let Some(pending) = &self.pending {
            match pending.try_recv() {
                Ok(result) => {
                    self.pending = None;
                    self.finished = true;
                    match result {
                        Ok(files) => {
                            self.files = files
                                .into_iter()
                                .map(|status| (status.path.clone(), status))
                                .collect();
                            self.error = None;
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.pending = None,
            }
        }
        let stale = self.read_at.is_none_or(|at| at.elapsed() >= STATUS_REFRESH);
        if !(force || stale || self.folders != folders) {
            return;
        }
        if self.root != provider.root() {
            self.root = provider.root().to_path_buf();
            self.folder_names.borrow_mut().clear();
        }
        self.folders = folders.to_vec();
        self.read_at = Some(std::time::Instant::now());
        let (send, receive) = std::sync::mpsc::channel();
        let provider = provider.clone();
        let folders = folders.to_vec();
        let started = std::thread::Builder::new()
            .name("ackee-source-control".into())
            .spawn(move || {
                let _ = send.send(provider.status(&folders));
            });
        if started.is_ok() {
            self.pending = Some(receive);
        }
    }

    /// Whether a read is on its way.
    pub fn reading(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether any read has finished yet.
    pub fn has_read(&self) -> bool {
        self.finished
    }

    /// Makes the next poll read again.
    fn stale(&mut self) {
        self.read_at = None;
    }

    /// The status of one file, by absolute path; `None` when unchanged or not read yet.
    pub fn of(&self, path: &Path) -> Option<&FileStatus> {
        if self.files.is_empty() {
            return None;
        }
        let (folder, name) = (path.parent()?, path.file_name()?.to_str()?);
        let mut names = self.folder_names.borrow_mut();
        let folder = names
            .entry(folder.to_path_buf())
            .or_insert_with(|| relative(&self.root, folder))
            .as_deref()?;
        let key = match folder {
            "" => name.to_owned(),
            folder => format!("{folder}/{name}"),
        };
        self.files.get(&key)
    }
}

impl SourceControl {
    /// What to do once the editor has written a file that did not exist: Perforce marks it
    /// for add; Git needs nothing until the person commits.
    pub fn after_create(&self, path: &Path) -> Result<Option<String>, String> {
        match self {
            SourceControl::Git(_) => Ok(None),
            SourceControl::Perforce(p4) => p4.check_out(&self.relative(path)?, true),
        }
    }
}

impl crate::Editor {
    /// The project's source control, opened from `ackee.toml`'s `[source_control]` the first
    /// time it is asked for. `None` for a project under neither Git nor Perforce, or one that
    /// says `provider = "none"`; [`Self::source_control_error`] says why it could not open.
    pub fn source_control(&mut self) -> Option<&SourceControl> {
        if self.source_control.provider.is_none() {
            let found = self
                .project()
                .map(|project| (project.dir.clone(), project.manifest.source_control.clone()));
            let opened = match found {
                Some((dir, config)) => SourceControl::open(&dir, &config),
                None => Ok(None),
            };
            let provider = match opened {
                Ok(provider) => provider,
                Err(error) => {
                    ackee_engine::core::log::warn!(%error, "source control is off");
                    self.source_control.error = Some(error);
                    None
                }
            };
            self.source_control.provider = Some(provider);
        }
        self.source_control
            .provider
            .as_ref()
            .and_then(Option::as_ref)
    }

    /// Why the project's source control could not be opened.
    pub fn source_control_error(&self) -> Option<&str> {
        self.source_control.error.as_deref()
    }

    /// Puts a provider in place of the one `ackee.toml` names (a test's, or `None` to turn
    /// it off), with whether files are checked out before they are written.
    pub fn set_source_control(&mut self, provider: Option<SourceControl>, checkout_on_edit: bool) {
        self.source_control.provider = Some(provider);
        self.source_control.checkout_on_edit = Some(checkout_on_edit);
        self.source_control.error = None;
        self.source_control.cache = StatusCache::default();
        self.source_control.overview = StatusCache::default();
        self.source_control.server_locks = ServerLocks::default();
        self.source_control.task = None;
    }

    /// Whether the editor checks files out before it writes them: what
    /// [`Self::set_checkout_on_edit`] said, or `ackee.toml`'s `checkout_on_edit`.
    pub fn checkout_on_edit(&self) -> bool {
        self.source_control.checkout_on_edit.unwrap_or_else(|| {
            self.project()
                .is_some_and(|project| project.manifest.source_control.checkout_on_edit)
        })
    }

    pub fn set_checkout_on_edit(&mut self, on: bool) {
        self.source_control.checkout_on_edit = Some(on);
    }

    /// The content browser's status for `folders`, read on a worker thread: what the last
    /// finished read said, with another started when it is [`STATUS_REFRESH`] old, the
    /// folders changed, or `force`.
    pub fn source_status(&mut self, folders: &[PathBuf], force: bool) -> &StatusCache {
        if let Some(provider) = self.source_control().cloned() {
            self.source_control.cache.poll(&provider, folders, force);
        }
        &self.source_control.cache
    }

    /// The Source Control tab's status of the whole asset folder, read on a worker thread as
    /// [`Self::source_status`] reads a folder's, but kept apart from the content browser's.
    pub fn source_overview(&mut self, force: bool) -> &StatusCache {
        if let Some(provider) = self.source_control().cloned() {
            let root = vec![self.asset_root().to_path_buf()];
            self.source_control.overview.poll(&provider, &root, force);
        }
        &self.source_control.overview
    }

    /// Everyone's locks under the asset folder as the server last said; `refresh` asks it
    /// again on a worker thread (the server is never asked unless something asks).
    pub fn server_locks(&mut self, refresh: bool) -> &ServerLocks {
        if let Some(provider) = self.source_control().cloned() {
            let root = vec![self.asset_root().to_path_buf()];
            self.source_control
                .server_locks
                .poll(&provider, &root, refresh);
        }
        &self.source_control.server_locks
    }

    /// Makes the content browser's and the Source Control tab's status read again, after
    /// something changed what source control says (a lock, an unlock, a check-out).
    pub fn refresh_source_status(&mut self) {
        self.source_control.cache.stale();
        self.source_control.overview.stale();
    }

    /// Starts locking, unlocking or checking out `paths` on a worker thread, so the editor
    /// does not wait for the server. One task runs at a time; [`Self::poll_source_task`]
    /// hands back what came of it.
    pub fn start_source_task(&mut self, kind: TaskKind, paths: Vec<PathBuf>) -> Result<(), String> {
        if self.source_control.task.is_some() {
            return Err("a source control task is still running".into());
        }
        if paths.is_empty() {
            return Err("no files are selected".into());
        }
        let Some(provider) = self.source_control().cloned() else {
            return Err("the project is under neither Git nor Perforce".into());
        };
        let files = paths.len();
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("ackee-source-control-task".into())
            .spawn(move || {
                let names = || {
                    paths
                        .iter()
                        .map(|path| provider.relative(path).unwrap_or_default())
                        .collect::<Vec<_>>()
                };
                let result = match kind {
                    TaskKind::Lock => provider
                        .lock(&paths)
                        .map(|locks| locks.into_iter().map(|lock| lock.path).collect()),
                    TaskKind::Unlock { force } => provider.unlock(&paths, force).map(|()| names()),
                    TaskKind::CheckOut => provider.check_out(&paths),
                };
                let _ = send.send(result);
            })
            .map_err(|error| format!("cannot start a thread: {error}"))?;
        self.source_control.task = Some(RunningTask {
            kind,
            files,
            receive,
        });
        Ok(())
    }

    /// Whether a lock, unlock or check-out is running.
    pub fn source_task_running(&self) -> bool {
        self.source_control.task.is_some()
    }

    /// What the running task came to, once it has finished; the status and the server's
    /// locks are read again then.
    pub fn poll_source_task(&mut self) -> Option<TaskOutcome> {
        let task = self.source_control.task.as_ref()?;
        let result = match task.receive.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("the source control task stopped without an answer".into())
            }
        };
        let task = self.source_control.task.take()?;
        self.refresh_source_status();
        if self.source_control.server_locks.read_at.is_some() {
            self.server_locks(true);
        }
        Some(TaskOutcome {
            kind: task.kind,
            files: task.files,
            result,
        })
    }

    /// Checks a file out before the editor writes it, when the project asks for that. A
    /// file someone else has locked stops the write, naming them.
    pub(crate) fn check_out_for_write(&mut self, path: &Path) -> Result<(), String> {
        if !self.checkout_on_edit() {
            return Ok(());
        }
        let Some(provider) = self.source_control() else {
            return Ok(());
        };
        for line in provider.check_out(&[path.to_path_buf()])? {
            ackee_engine::core::log::info!("source control: {line}");
        }
        Ok(())
    }

    /// Marks a file the editor created for add, when the project checks out on edit. A
    /// failure is logged, not fatal: the file is written and the person can add it.
    pub(crate) fn after_write(&mut self, path: &Path, existed: bool) {
        if existed || !self.checkout_on_edit() {
            return;
        }
        let Some(provider) = self.source_control() else {
            return;
        };
        match provider.after_create(path) {
            Ok(Some(line)) => ackee_engine::core::log::info!("source control: {line}"),
            Ok(None) => {}
            Err(error) => ackee_engine::core::log::warn!(%error, "source control"),
        }
    }
}

/// Splits `-z` output into its NUL-separated fields.
pub(crate) fn fields(text: &str) -> impl Iterator<Item = &str> {
    text.split('\0').filter(|field| !field.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_named_relative_to_the_workspace_even_before_it_exists() {
        let root = absolute(Path::new(env!("CARGO_MANIFEST_DIR")));
        assert_eq!(
            relative(&root, &root.join("src/lib.rs")).as_deref(),
            Some("src/lib.rs")
        );
        assert_eq!(
            relative(&root, &root.join("src/not_yet/new.png")).as_deref(),
            Some("src/not_yet/new.png")
        );
        assert_eq!(relative(&root.join("src"), &root.join("Cargo.toml")), None);
    }

    #[test]
    fn an_unknown_provider_is_refused_and_none_opens_nothing() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut config = SourceControlSection {
            provider: "svn".into(),
            ..SourceControlSection::default()
        };
        let error = SourceControl::open(dir, &config).expect_err("svn is not a provider");
        assert!(error.contains("auto, git, perforce, none"), "{error}");
        config.provider = "none".into();
        assert!(SourceControl::open(dir, &config).unwrap().is_none());
    }
}
