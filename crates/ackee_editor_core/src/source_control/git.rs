//! Git with LFS through the `git` command line (Phase 84b).
//!
//! Status is `git status --porcelain=v1 -z`, which is stable across versions and quotes
//! nothing; tracked files come from `git ls-files -z`; which files take a lock is the
//! `lockable` attribute (`git check-attr`), as `git lfs track --lockable` writes it. Locks
//! are `git lfs lock`, `unlock` and `locks`, with `--json`: `locks --local` reads the
//! workspace's cache of its own locks without the server, and `locks --verify` asks the
//! server whose they are.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::Value;

use super::{Cli, FileState, FileStatus, Lock, absolute, fields};

/// A Git working tree.
#[derive(Debug, Clone)]
pub struct Git {
    pub cli: Cli,
}

impl Git {
    /// The working tree `dir` is in, worked on through `program`.
    pub fn open(dir: &Path, program: &str) -> Result<Self, String> {
        let program = if program.is_empty() { "git" } else { program };
        let probe = Cli {
            program: program.into(),
            dir: dir.to_path_buf(),
        };
        let top = probe.run(&["rev-parse", "--show-toplevel"])?;
        let top = top.trim();
        if top.is_empty() {
            return Err(format!("`{}` is not in a Git working tree", dir.display()));
        }
        Ok(Self {
            cli: Cli {
                program: program.into(),
                dir: absolute(Path::new(top)),
            },
        })
    }

    /// `paths` as pathspecs: the whole tree when there are none.
    fn specs(paths: &[String]) -> Vec<&str> {
        if paths.is_empty() {
            vec!["."]
        } else {
            paths
                .iter()
                .map(|path| if path.is_empty() { "." } else { path.as_str() })
                .collect()
        }
    }

    pub fn status(&self, paths: &[String]) -> Result<Vec<FileStatus>, String> {
        let specs = Self::specs(paths);
        let mut args = vec![
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--",
        ];
        args.extend(&specs);
        let porcelain = self.cli.run(&args)?;
        let mut files: BTreeMap<String, FileStatus> = BTreeMap::new();
        for (path, state) in parse_porcelain(&porcelain) {
            files.insert(
                path.clone(),
                FileStatus {
                    state,
                    ..FileStatus::unchanged(path)
                },
            );
        }

        // Tracked files that are lockable, locked or named are worth an answer even when
        // they are unchanged.
        let mut args = vec!["ls-files", "-z", "--"];
        args.extend(&specs);
        let tracked: Vec<String> = fields(&self.cli.run(&args)?).map(str::to_owned).collect();
        let lockable = self.lockable(tracked.iter().chain(files.keys()))?;
        let locks = self.local_locks();
        let named: BTreeSet<&str> = paths
            .iter()
            .filter(|path| self.cli.dir.join(path).is_file())
            .map(String::as_str)
            .collect();
        for path in &tracked {
            let interesting = lockable.contains(path)
                || locks.contains_key(path)
                || named.contains(path.as_str());
            if interesting && !files.contains_key(path) {
                files.insert(path.clone(), FileStatus::unchanged(path.clone()));
            }
        }
        for path in named {
            files
                .entry(path.to_owned())
                .or_insert_with(|| FileStatus::unchanged(path.to_owned()));
        }
        for (path, status) in &mut files {
            status.lockable = lockable.contains(path);
            status.lock = locks.get(path).cloned();
        }
        Ok(files.into_values().collect())
    }

    /// Which of `paths` have the `lockable` attribute set.
    pub fn lockable<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a String>,
    ) -> Result<BTreeSet<String>, String> {
        let mut input = String::new();
        for path in paths {
            input.push_str(path);
            input.push('\0');
        }
        if input.is_empty() {
            return Ok(BTreeSet::new());
        }
        let output = self
            .cli
            .run_with_input(&["check-attr", "-z", "--stdin", "lockable"], &input)?;
        // `path NUL attribute NUL value NUL`, three fields a file.
        let parts: Vec<&str> = output.split('\0').collect();
        Ok(parts
            .chunks(3)
            .filter(|chunk| chunk.len() == 3 && chunk[2] == "set")
            .map(|chunk| chunk[0].to_owned())
            .collect())
    }

    /// The locks this workspace holds, from Git LFS's own cache (no server). Empty when Git
    /// LFS is not installed or has never locked anything here.
    fn local_locks(&self) -> BTreeMap<String, Lock> {
        let Ok(output) = self.cli.run(&["lfs", "locks", "--local", "--json"]) else {
            return BTreeMap::new();
        };
        parse_locks(&output, Some(true))
            .into_iter()
            .map(|lock| (lock.path.clone(), lock))
            .collect()
    }

    /// Every lock on the server under `paths`, with whose it is.
    pub fn locks(&self, paths: &[String]) -> Result<Vec<Lock>, String> {
        let output = self.cli.run(&["lfs", "locks", "--verify", "--json"])?;
        let mut locks = parse_locks(&output, None);
        if !paths.is_empty() {
            locks.retain(|lock| {
                paths.iter().any(|path| {
                    path.is_empty()
                        || lock.path == *path
                        || lock
                            .path
                            .starts_with(&format!("{}/", path.trim_end_matches('/')))
                })
            });
        }
        Ok(locks)
    }

    pub fn lock(&self, path: &str) -> Result<Lock, String> {
        let output = self.cli.run(&["lfs", "lock", "--json", path])?;
        let value: Value = serde_json::from_str(output.trim())
            .map_err(|error| format!("`git lfs lock` answered something else: {error}"))?;
        lock_of(&value, Some(true))
            .ok_or_else(|| format!("`git lfs lock` did not say it locked `{path}`"))
    }

    pub fn unlock(&self, path: &str, force: bool) -> Result<(), String> {
        let mut args = vec!["lfs", "unlock", "--json"];
        if force {
            args.push("--force");
        }
        args.push(path);
        self.cli.run(&args).map(drop)
    }

    /// Locks a lockable file this workspace does not hold yet. Someone else's lock is
    /// refused by the server, whose message names them.
    pub fn check_out(&self, path: &str) -> Result<Option<String>, String> {
        let candidates = [path.to_owned()];
        if !self.lockable(&candidates)?.contains(path) {
            return Ok(None);
        }
        if self.local_locks().contains_key(path) {
            return Ok(None);
        }
        self.lock(path)?;
        Ok(Some(format!("locked `{path}`")))
    }
}

/// `git status --porcelain=v1 -z`: `XY path`, a rename followed by its old path.
pub fn parse_porcelain(output: &str) -> Vec<(String, FileState)> {
    let mut out = Vec::new();
    let mut entries = output.split('\0');
    while let Some(entry) = entries.next() {
        if entry.len() < 4 {
            continue;
        }
        let (code, path) = entry.split_at(3);
        let mut code = code.chars();
        let (x, y) = (code.next().unwrap_or(' '), code.next().unwrap_or(' '));
        let state = match (x, y) {
            ('?', '?') => FileState::Untracked,
            ('!', '!') => FileState::Ignored,
            ('D', 'D') | ('A', 'A') | ('U', _) | (_, 'U') => FileState::Conflicted,
            ('R', _) | (_, 'R') => {
                // The old path follows as a field of its own.
                entries.next();
                FileState::Renamed
            }
            ('C', _) => {
                entries.next();
                FileState::Added
            }
            ('A', _) => FileState::Added,
            ('D', _) | (_, 'D') => FileState::Deleted,
            _ => FileState::Modified,
        };
        out.push((path.to_owned(), state));
    }
    out
}

fn lock_of(value: &Value, mine: Option<bool>) -> Option<Lock> {
    Some(Lock {
        path: value.get("path")?.as_str()?.to_owned(),
        owner: value
            .pointer("/owner/name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        mine: mine.unwrap_or(false),
        id: match value.get("id") {
            Some(Value::String(id)) => id.clone(),
            Some(other) => other.to_string(),
            None => String::new(),
        },
    })
}

/// `git lfs locks --json` (a list) or `--verify --json` (`ours` and `theirs`).
pub fn parse_locks(output: &str, mine: Option<bool>) -> Vec<Lock> {
    let Ok(value) = serde_json::from_str::<Value>(output.trim()) else {
        return Vec::new();
    };
    match &value {
        Value::Array(list) => list.iter().filter_map(|v| lock_of(v, mine)).collect(),
        Value::Object(object) => {
            let mut locks = Vec::new();
            for (key, ours) in [("ours", true), ("theirs", false)] {
                if let Some(Value::Array(list)) = object.get(key) {
                    locks.extend(list.iter().filter_map(|v| lock_of(v, Some(ours))));
                }
            }
            locks
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_states_are_read_with_renames_and_odd_names() {
        let output = " M assets/level.ron\0A  assets/new.png\0R  assets/b.ron\0assets/a.ron\0\
                      ?? assets/with space.png\0UU assets/both.ron\0 D assets/gone.wav\0";
        assert_eq!(
            parse_porcelain(output),
            [
                ("assets/level.ron".to_owned(), FileState::Modified),
                ("assets/new.png".to_owned(), FileState::Added),
                ("assets/b.ron".to_owned(), FileState::Renamed),
                ("assets/with space.png".to_owned(), FileState::Untracked),
                ("assets/both.ron".to_owned(), FileState::Conflicted),
                ("assets/gone.wav".to_owned(), FileState::Deleted),
            ]
        );
    }

    #[test]
    fn locks_are_read_from_both_of_git_lfs_answers() {
        let list = r#"[{"id":"7","path":"a.png","owner":{"name":"ada"},"locked_at":"x"}]"#;
        let locks = parse_locks(list, Some(true));
        assert_eq!(locks.len(), 1);
        assert_eq!(
            (
                locks[0].path.as_str(),
                locks[0].owner.as_str(),
                locks[0].id.as_str()
            ),
            ("a.png", "ada", "7")
        );
        assert!(locks[0].mine);
        let verify = r#"{"ours":[{"id":"1","path":"a.png","owner":{"name":"me"}}],
                         "theirs":[{"id":"2","path":"b.png","owner":{"name":"bo"}}]}"#;
        let locks = parse_locks(verify, None);
        assert_eq!(locks.len(), 2);
        assert!(locks[0].mine && !locks[1].mine);
        assert_eq!(locks[1].owner, "bo");
        assert!(parse_locks("not json", None).is_empty());
    }
}
