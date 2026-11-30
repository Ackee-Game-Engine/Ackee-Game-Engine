//! Phase 93a: two processes adding projects at once lose neither's row.
//!
//! The launcher, the `ackee` command-line tool and the editor all write `projects.toml`. This
//! starts the test program again as three more processes, each adding its own rows while this
//! one adds a fourth set, and then counts them.

use std::path::PathBuf;
use std::process::Command;

use ackee_launcher_core::Registry;

/// Set for a child: `<its name>|<the registry's folder>`.
const CHILD: &str = "ACKEE_LAUNCHER_CORE_TEST_CHILD";
const ROWS: usize = 40;
const CHILDREN: [&str; 3] = ["one", "two", "three"];

fn add_rows(registry: &Registry, name: &str) {
    for row in 0..ROWS {
        registry
            .update_projects(|list| list.record(&format!("D:/games/{name}_{row}"), row as u64 + 1))
            .unwrap();
    }
}

/// What a child process runs. In the parent this is a test that does nothing.
#[test]
fn child_adds_its_rows() {
    let Some(spec) = std::env::var_os(CHILD) else {
        return;
    };
    let spec = spec.into_string().unwrap();
    let (name, dir) = spec.split_once('|').unwrap();
    add_rows(&Registry::at(dir), name);
}

#[test]
fn processes_adding_at_once_lose_no_rows() {
    if std::env::var_os(CHILD).is_some() {
        return;
    }
    let dir: PathBuf = std::env::temp_dir().join(format!(
        "ackee_launcher_core_two_processes_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let registry = Registry::at(&dir);

    let children: Vec<_> = CHILDREN
        .iter()
        .map(|name| {
            Command::new(std::env::current_exe().unwrap())
                .args(["child_adds_its_rows", "--exact", "--nocapture"])
                .env(CHILD, format!("{name}|{}", dir.display()))
                .spawn()
                .unwrap()
        })
        .collect();
    add_rows(&registry, "parent");
    for mut child in children {
        assert!(child.wait().unwrap().success(), "a child failed");
    }

    let list = registry.projects().unwrap();
    assert_eq!(list.projects.len(), (CHILDREN.len() + 1) * ROWS);
    for name in CHILDREN.iter().chain(&["parent"]) {
        for row in 0..ROWS {
            let entry = list
                .find(&format!("D:/games/{name}_{row}"))
                .unwrap_or_else(|| panic!("{name}'s row {row} was lost"));
            assert_eq!(entry.last_opened, row as u64 + 1);
        }
    }
    let leftovers: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "temporary files left: {leftovers:?}");
    let _ = std::fs::remove_dir_all(dir);
}
