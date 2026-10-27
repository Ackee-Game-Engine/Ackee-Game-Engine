//! Perforce through the `p4` command line (Phase 84b).
//!
//! Every command runs as `p4 -ztag <command> ...`, whose tagged output (`... field value`
//! lines, a blank line between records) is stable across server versions. The workspace
//! comes from `p4 -ztag info` (`clientRoot`, `userName`, `clientName`); P4PORT, P4USER,
//! P4CLIENT and P4CONFIG are read by `p4` itself, as for any other tool.
//!
//! Status is `fstat`: `action` for a file opened in this workspace, `haveRev` against
//! `headRev` for one out of date, `headType`'s `+l` for an exclusive (lockable) file, and
//! `ourLock` / `otherLock0` for locks. Checking out is `p4 edit` (or `p4 add` for a new
//! file); locks are `p4 lock` and `p4 unlock`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::{Cli, FileState, FileStatus, Lock, absolute, relative};

/// One record of `-ztag` output: its fields by name.
pub type Record = BTreeMap<String, String>;

/// Reads `-ztag` output into records.
pub fn parse_ztag(output: &str) -> Vec<Record> {
    let mut records = Vec::new();
    let mut record = Record::new();
    for line in output.lines() {
        let line = line.trim_end_matches('\r');
        let Some(mut rest) = line.strip_prefix("... ") else {
            if line.trim().is_empty() && !record.is_empty() {
                records.push(std::mem::take(&mut record));
            }
            continue;
        };
        // Nested fields (`... ... otherOpen0`) belong to the same record.
        while let Some(inner) = rest.strip_prefix("... ") {
            rest = inner;
        }
        let (key, value) = rest.split_once(' ').unwrap_or((rest, ""));
        record.insert(key.to_owned(), value.to_owned());
    }
    if !record.is_empty() {
        records.push(record);
    }
    records
}

/// A Perforce workspace.
#[derive(Debug, Clone)]
pub struct Perforce {
    pub cli: Cli,
    /// `userName`, and the workspace's `clientName`, for telling our locks from others'.
    pub user: String,
    pub client: String,
}

impl Perforce {
    /// The workspace `p4 info` reports from `dir`.
    pub fn open(dir: &Path, program: &str) -> Result<Self, String> {
        let program = if program.is_empty() { "p4" } else { program };
        let probe = Cli {
            program: program.into(),
            dir: dir.to_path_buf(),
        };
        let info = parse_ztag(&probe.run(&["-ztag", "info"])?);
        let info = info.first().cloned().unwrap_or_default();
        let field = |name: &str| info.get(name).cloned().unwrap_or_default();
        let root = field("clientRoot");
        if root.is_empty() || root == "*unknown*" {
            return Err(format!(
                "`{}` is not in a Perforce workspace (set P4CLIENT, or a P4CONFIG file)",
                dir.display()
            ));
        }
        Ok(Self {
            cli: Cli {
                program: program.into(),
                dir: absolute(Path::new(&root)),
            },
            user: field("userName"),
            client: field("clientName"),
        })
    }

    fn me(&self) -> String {
        format!("{}@{}", self.user, self.client)
    }

    /// A path as `p4` takes it: a folder's files with `/...`, the whole workspace as `...`.
    fn spec(&self, path: &str) -> String {
        let full = self.cli.dir.join(path);
        if path.is_empty() {
            "...".into()
        } else if full.is_dir() {
            format!("{}/...", path.trim_end_matches('/'))
        } else {
            path.to_owned()
        }
    }

    /// `p4 -ztag fstat` of `paths`, with each record's path relative to the workspace.
    fn fstat(&self, paths: &[String]) -> Result<Vec<(String, Record)>, String> {
        let specs: Vec<String> = if paths.is_empty() {
            vec!["...".into()]
        } else {
            paths.iter().map(|path| self.spec(path)).collect()
        };
        let mut args = vec!["-ztag", "fstat"];
        args.extend(specs.iter().map(String::as_str));
        let (stdout, stderr, ok) = self.cli.run_lenient(&args)?;
        // A file that is not in the depot is reported on stderr, and the rest still answer;
        // anything else on stderr with no answer at all is a real failure.
        let records = parse_ztag(&stdout);
        if !ok && records.is_empty() && !stderr.contains("no such file") {
            return Err(format!("`p4 fstat` failed: {}", stderr.trim()));
        }
        Ok(records
            .into_iter()
            .filter_map(|record| {
                let local = record.get("clientFile")?;
                let path = relative(&self.cli.dir, Path::new(local))?;
                Some((path, record))
            })
            .collect())
    }

    fn status_of(&self, path: String, record: &Record) -> FileStatus {
        let get = |name: &str| record.get(name).map(String::as_str);
        let state = match get("action") {
            Some("edit") => FileState::CheckedOut,
            Some("add") | Some("branch") => FileState::Added,
            Some("delete") | Some("move/delete") => FileState::Deleted,
            Some("move/add") => FileState::Renamed,
            Some("integrate") => FileState::Modified,
            _ => {
                let head: u64 = get("headRev").and_then(|r| r.parse().ok()).unwrap_or(0);
                let have: u64 = get("haveRev").and_then(|r| r.parse().ok()).unwrap_or(0);
                if have < head && get("headAction") != Some("delete") {
                    FileState::OutOfDate
                } else {
                    FileState::Unchanged
                }
            }
        };
        let file_type = get("type").or(get("headType")).unwrap_or("");
        let lockable = file_type
            .split_once('+')
            .is_some_and(|(_, modifiers)| modifiers.contains('l'));
        let lock = if record.contains_key("ourLock") {
            Some(Lock {
                path: path.clone(),
                owner: self.me(),
                mine: true,
                id: String::new(),
            })
        } else {
            record
                .iter()
                .find(|(key, _)| key.starts_with("otherLock") && key.len() > "otherLock".len())
                .map(|(_, owner)| Lock {
                    path: path.clone(),
                    owner: owner.clone(),
                    mine: *owner == self.me(),
                    id: String::new(),
                })
        };
        FileStatus {
            path,
            state,
            lockable,
            lock,
        }
    }

    pub fn status(&self, paths: &[String]) -> Result<Vec<FileStatus>, String> {
        let records = self.fstat(paths)?;
        let known: BTreeSet<String> = records.iter().map(|(path, _)| path.clone()).collect();
        let named: BTreeSet<&str> = paths
            .iter()
            .filter(|path| self.cli.dir.join(path).is_file())
            .map(String::as_str)
            .collect();
        let mut files: BTreeMap<String, FileStatus> = BTreeMap::new();
        for (path, record) in &records {
            let status = self.status_of(path.clone(), record);
            let interesting = status.state != FileState::Unchanged
                || status.lockable
                || status.lock.is_some()
                || named.contains(path.as_str());
            if interesting {
                files.insert(path.clone(), status);
            }
        }
        // Files on disk the depot has never seen.
        let mut local = Vec::new();
        for path in if paths.is_empty() {
            vec![String::new()]
        } else {
            paths.to_vec()
        } {
            collect_files(&self.cli.dir, &self.cli.dir.join(&path), &mut local);
        }
        for path in local {
            if !known.contains(&path) {
                files.insert(
                    path.clone(),
                    FileStatus {
                        state: FileState::Untracked,
                        ..FileStatus::unchanged(path)
                    },
                );
            }
        }
        Ok(files.into_values().collect())
    }

    pub fn locks(&self, paths: &[String]) -> Result<Vec<Lock>, String> {
        Ok(self
            .fstat(paths)?
            .into_iter()
            .filter_map(|(path, record)| self.status_of(path, &record).lock)
            .collect())
    }

    /// Opens the file for edit if it is not open yet, then locks it.
    pub fn lock(&self, path: &str) -> Result<Lock, String> {
        let record = self
            .fstat(&[path.to_owned()])?
            .into_iter()
            .find(|(found, _)| found == path);
        if let Some((_, record)) = &record {
            let status = self.status_of(path.to_owned(), record);
            if let Some(lock) = status.lock.filter(|lock| !lock.mine) {
                return Err(format!("`{path}` is locked by {}", lock.owner));
            }
            if !record.contains_key("action") {
                self.cli.run(&["-ztag", "edit", path])?;
            }
        } else {
            return Err(format!("`{path}` is not in the depot; add it first"));
        }
        self.cli.run(&["-ztag", "lock", path])?;
        Ok(Lock {
            path: path.to_owned(),
            owner: self.me(),
            mine: true,
            id: String::new(),
        })
    }

    pub fn unlock(&self, path: &str, force: bool) -> Result<(), String> {
        let mut args = vec!["-ztag", "unlock"];
        if force {
            args.push("-f");
        }
        args.push(path);
        self.cli.run(&args).map(drop)
    }

    /// Opens a depot file for edit, or marks a new file on disk for add. A file someone else
    /// has locked is refused.
    pub fn check_out(&self, path: &str, exists: bool) -> Result<Option<String>, String> {
        let record = self
            .fstat(&[path.to_owned()])?
            .into_iter()
            .find(|(found, _)| found == path);
        match record {
            None if exists => {
                self.cli.run(&["-ztag", "add", path])?;
                Ok(Some(format!("marked `{path}` for add")))
            }
            // A file that is not written yet is added once it is.
            None => Ok(None),
            Some((_, record)) => {
                let status = self.status_of(path.to_owned(), &record);
                if let Some(lock) = status.lock.filter(|lock| !lock.mine) {
                    return Err(format!("`{path}` is locked by {}", lock.owner));
                }
                if record.contains_key("action") {
                    return Ok(None);
                }
                self.cli.run(&["-ztag", "edit", path])?;
                Ok(Some(format!("opened `{path}` for edit")))
            }
        }
    }
}

/// Every file under `path` (or `path` itself), relative to `root`, skipping hidden folders.
fn collect_files(root: &Path, path: &Path, out: &mut Vec<String>) {
    if path.is_file() {
        if let Some(relative) = relative(root, path) {
            out.push(relative);
        }
        return;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let hidden = entry.file_name().to_string_lossy().starts_with('.');
        if !hidden {
            collect_files(root, &entry.path(), out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tagged_output_is_read_into_records() {
        let output = "... depotFile //depot/a.png\n... clientFile C:\\ws\\a.png\n\
                      ... headType binary+l\n... headRev 3\n... haveRev 2\n\
                      ... ... otherLock0 bo@other\n... otherLock \n\n\
                      ... depotFile //depot/b.ron\r\n... action edit\r\n";
        let records = parse_ztag(output);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0]["headType"], "binary+l");
        assert_eq!(records[0]["otherLock0"], "bo@other");
        assert_eq!(records[0]["otherLock"], "");
        assert_eq!(records[1]["action"], "edit");
    }
}
