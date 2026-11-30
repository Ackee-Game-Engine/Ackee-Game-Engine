//! `projects.toml`: the projects this developer has made or opened.

use std::cmp::Reverse;

use serde::{Deserialize, Serialize};

use crate::same_path;

/// The list of known projects. It says where each one is and nothing about what is in it;
/// [`mod@crate::inspect`] reads that from the project itself, so the list cannot go stale.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectList {
    #[serde(default = "crate::file_version")]
    pub version: u32,
    #[serde(default, rename = "project", skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<ProjectEntry>,
    /// Keys a newer launcher wrote, kept for it.
    #[serde(flatten)]
    pub other: toml::Table,
}

impl Default for ProjectList {
    fn default() -> Self {
        Self {
            version: crate::FILE_VERSION,
            projects: Vec::new(),
            other: toml::Table::new(),
        }
    }
}

/// One project: its folder, and what the developer did with it here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectEntry {
    /// The project's folder, as [`crate::stored_path`] writes one.
    pub path: String,
    /// When it was last made or opened, in seconds since 1970; 0 for one only ever added.
    #[serde(default, skip_serializing_if = "crate::is_zero")]
    pub last_opened: u64,
    /// Pinned projects list first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// Keys a newer launcher wrote, kept for it.
    #[serde(flatten)]
    pub other: toml::Table,
}

impl ProjectList {
    pub fn find(&self, path: &str) -> Option<&ProjectEntry> {
        self.projects
            .iter()
            .find(|entry| same_path(&entry.path, path))
    }

    fn find_mut(&mut self, path: &str) -> Option<&mut ProjectEntry> {
        self.projects
            .iter_mut()
            .find(|entry| same_path(&entry.path, path))
    }

    /// Adds `path` where the list does not have it, without saying it was opened. Returns
    /// whether it was added.
    pub fn add(&mut self, path: &str) -> bool {
        if self.find(path).is_some() {
            return false;
        }
        self.projects.push(ProjectEntry {
            path: path.to_owned(),
            last_opened: 0,
            pinned: false,
            other: toml::Table::new(),
        });
        true
    }

    /// Notes that `path` was made or opened at `now`, adding it where the list does not have
    /// it. Returns whether it was added.
    pub fn record(&mut self, path: &str, now: u64) -> bool {
        let added = self.add(path);
        if let Some(entry) = self.find_mut(path) {
            // Two programs' clocks are one clock, but a list copied from another machine may
            // hold a later time: it never goes backwards.
            entry.last_opened = entry.last_opened.max(now);
        }
        added
    }

    /// Takes `path` off the list. The project's files are not touched. Returns whether it was
    /// on the list.
    pub fn remove(&mut self, path: &str) -> bool {
        let before = self.projects.len();
        self.projects.retain(|entry| !same_path(&entry.path, path));
        self.projects.len() != before
    }

    /// Pins or unpins `path`. Returns whether it is on the list.
    pub fn pin(&mut self, path: &str, pinned: bool) -> bool {
        match self.find_mut(path) {
            Some(entry) => {
                entry.pinned = pinned;
                true
            }
            None => false,
        }
    }

    /// The projects in the order a list shows them: pinned first, then the most recently
    /// opened, then by path so the order never depends on the file's.
    pub fn sorted(&self) -> Vec<&ProjectEntry> {
        let mut entries: Vec<_> = self.projects.iter().collect();
        entries.sort_by(|a, b| {
            (Reverse(a.pinned), Reverse(a.last_opened), &a.path).cmp(&(
                Reverse(b.pinned),
                Reverse(b.last_opened),
                &b.path,
            ))
        });
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_adds_once_and_moves_the_time_forward() {
        let mut list = ProjectList::default();
        assert!(list.record("D:/games/one", 100));
        assert!(!list.record("D:\\games\\one\\", 300), "one folder, one row");
        assert!(!list.record("D:/games/one", 200));
        assert_eq!(list.projects.len(), 1);
        assert_eq!(list.projects[0].last_opened, 300, "never backwards");
        assert_eq!(list.projects[0].path, "D:/games/one", "as first written");

        assert!(list.add("D:/games/two"));
        assert!(!list.add("D:/games/two"));
        assert_eq!(list.find("D:/games/two").unwrap().last_opened, 0);
    }

    #[test]
    fn the_order_is_pinned_then_recent_then_path() {
        let mut list = ProjectList::default();
        list.record("D:/games/old", 100);
        list.record("D:/games/new", 300);
        list.record("D:/games/pinned", 50);
        list.add("D:/games/b_never");
        list.add("D:/games/a_never");
        assert!(list.pin("D:/games/pinned", true));
        assert!(!list.pin("D:/games/nowhere", true));
        let order: Vec<_> = list
            .sorted()
            .into_iter()
            .map(|entry| entry.path.rsplit('/').next().unwrap())
            .collect();
        assert_eq!(order, ["pinned", "new", "old", "a_never", "b_never"]);
    }

    #[test]
    fn removing_takes_the_row_and_nothing_else() {
        let mut list = ProjectList::default();
        list.record("D:/games/one", 100);
        list.record("D:/games/two", 200);
        assert!(list.remove("D:/games/one/"));
        assert!(!list.remove("D:/games/one"));
        assert_eq!(list.projects.len(), 1);
        assert_eq!(list.projects[0].path, "D:/games/two");
    }

    #[test]
    fn the_file_leaves_out_what_is_default() {
        let mut list = ProjectList::default();
        list.add("D:/games/one");
        let text = toml::to_string_pretty(&list).unwrap();
        assert!(
            !text.contains("last_opened") && !text.contains("pinned"),
            "{text}"
        );
        assert_eq!(toml::from_str::<ProjectList>(&text).unwrap(), list);

        // A file from before any project was added, or written by hand with no version.
        let empty: ProjectList = toml::from_str("").unwrap();
        assert_eq!(empty, ProjectList::default());
    }
}
