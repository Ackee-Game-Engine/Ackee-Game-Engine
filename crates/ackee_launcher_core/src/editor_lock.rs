//! Knowing that a project is open in an editor, and asking that editor to come forward
//! (Phase 93h).
//!
//! While an editor has a project open it holds `.ackee/editor.lock` in the project, locked
//! through the operating system. The launcher asks whether the file is locked. The system
//! releases the lock when the editor ends, however it ends, so a lock left by an editor that
//! crashed is never mistaken for one that is running: there is no process id to check and
//! nothing to clean up.
//!
//! The launcher cannot raise another program's window. It asks instead: it writes
//! `.ackee/editor.focus`, and the editor, which looks at that file about once a second
//! ([`FocusWatch`]), brings its own window forward.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The file an editor holds locked while it has the project open, relative to the project.
pub const LOCK_FILE: &str = ".ackee/editor.lock";
/// The file the launcher writes to ask the open editor to come forward.
pub const FOCUS_FILE: &str = ".ackee/editor.focus";

/// An editor's hold on a project. The project counts as open until this is dropped, or the
/// program holding it ends.
#[derive(Debug)]
pub struct EditorLock {
    file: File,
    path: PathBuf,
}

impl EditorLock {
    /// Takes the project in `dir` for this editor. `Ok(None)` means another editor has it open.
    pub fn acquire(dir: &Path) -> Result<Option<Self>, String> {
        let path = dir.join(LOCK_FILE);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
        }
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| format!("cannot open `{}`: {e}", path.display()))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { file, path })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(format!("cannot lock `{}`: {e}", path.display())),
        }
    }
}

impl Drop for EditorLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
        // Tidiness only: a file left behind is not a lock.
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Whether an editor has the project in `dir` open now.
pub fn editor_is_open(dir: &Path) -> bool {
    let Ok(file) = File::options().write(true).open(dir.join(LOCK_FILE)) else {
        // No file, or no project: nothing has it open.
        return false;
    };
    match file.try_lock() {
        // Nobody held it: a file an editor left behind. Let go of it at once.
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(TryLockError::WouldBlock) => true,
        Err(TryLockError::Error(_)) => false,
    }
}

/// Asks the editor that has the project in `dir` open to bring its window forward.
pub fn request_focus(dir: &Path) -> Result<(), String> {
    let path = dir.join(FOCUS_FILE);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
    }
    // The time is written so that two requests in one second still change the file.
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    std::fs::write(&path, now.to_string())
        .map_err(|e| format!("cannot write `{}`: {e}", path.display()))
}

/// The editor's side of [`request_focus`]: it keeps one of these and asks it now and then.
#[derive(Debug)]
pub struct FocusWatch {
    path: PathBuf,
    seen: Option<String>,
}

impl FocusWatch {
    /// Watches the project in `dir`. A request made before this is not answered: it was for an
    /// editor that is gone.
    pub fn new(dir: &Path) -> Self {
        let path = dir.join(FOCUS_FILE);
        let seen = std::fs::read_to_string(&path).ok();
        Self { path, seen }
    }

    /// Whether the launcher has asked for the window since this was last called.
    pub fn requested(&mut self) -> bool {
        let now = std::fs::read_to_string(&self.path).ok();
        if now.is_some() && now != self.seen {
            self.seen = now;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::temp_dir;

    #[test]
    fn a_project_is_open_while_its_lock_is_held() {
        let dir = temp_dir("editor_lock");
        assert!(!editor_is_open(&dir), "no lock file");
        assert!(!editor_is_open(&dir.join("no_such_project")));

        let lock = EditorLock::acquire(&dir).unwrap().expect("nobody has it");
        assert!(dir.join(LOCK_FILE).is_file());
        assert!(editor_is_open(&dir));
        assert!(
            EditorLock::acquire(&dir).unwrap().is_none(),
            "a second editor is told it is open"
        );
        assert!(editor_is_open(&dir), "asking did not let go of it");

        drop(lock);
        assert!(!editor_is_open(&dir));
        assert!(!dir.join(LOCK_FILE).exists(), "removed on exit");

        // 93h's test: a lock file left behind does not stop a project opening.
        std::fs::write(dir.join(LOCK_FILE), "12345").unwrap();
        assert!(!editor_is_open(&dir), "a file nobody holds is not a lock");
        let again = EditorLock::acquire(&dir).unwrap();
        assert!(again.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_focus_request_is_seen_once_and_only_if_new() {
        let dir = temp_dir("editor_focus");
        request_focus(&dir).unwrap();
        // The editor starts after that request: it was not for this editor.
        let mut watch = FocusWatch::new(&dir);
        assert!(!watch.requested());

        request_focus(&dir).unwrap();
        assert!(watch.requested());
        assert!(!watch.requested(), "answered once");
        request_focus(&dir).unwrap();
        request_focus(&dir).unwrap();
        assert!(watch.requested());
        assert!(!watch.requested());

        // A project nobody has asked about.
        let quiet = temp_dir("editor_focus_quiet");
        let mut watch = FocusWatch::new(&quiet);
        assert!(!watch.requested());
        request_focus(&quiet).unwrap();
        assert!(watch.requested());
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(quiet);
    }
}
