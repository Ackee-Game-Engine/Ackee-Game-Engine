//! The Python package (Phase 84a) against the `ackee` this crate builds: its unit tests, its
//! headless tests through `ackee mcp --stdio`, and a script whose saved scene is the one the
//! editor core writes for the same edits.
//!
//! They run the system Python in isolated mode (`python -I`), with nothing installed: the
//! package is standard library only. Where no Python is found the tests say so and pass, so
//! a machine without one still runs the rest of the suite.

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// `python3` or `python`, whichever runs.
fn python() -> Option<&'static str> {
    ["python3", "python"].into_iter().find(|program| {
        Command::new(program)
            .args(["-I", "-c", "import sys; assert sys.version_info >= (3, 9)"])
            .output()
            .is_ok_and(|output| output.status.success())
    })
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            if entry.file_name() != "saves" {
                copy_dir(&entry.path(), &target);
            }
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn demo_project(name: &str) -> PathBuf {
    let dir = root().join("target/ackee-test-scratch/python").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&root().join("samples/demo_assets"), &dir.join("assets"));
    std::fs::write(
        dir.join("ackee.toml"),
        "[project]\nname = \"python_demo\"\nlanguage = \"rust\"\n\n[game]\nscene = \
         \"assets/level.ron\"\ninput = \"assets/input.ron\"\n",
    )
    .unwrap();
    dir
}

#[test]
fn the_python_packages_tests_pass_against_a_headless_server() {
    let Some(python) = python() else {
        eprintln!("no Python 3.9 or newer found; the package's tests did not run");
        return;
    };
    let output = Command::new(python)
        .args(["-I", "-m", "unittest", "discover", "-v", "-s"])
        .arg(root().join("tools/python/tests"))
        .env("ACKEE_EXE", env!("CARGO_BIN_EXE_ackee"))
        .current_dir(root())
        .output()
        .expect("python runs");
    let report = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "the Python tests failed:\n{report}"
    );
    assert!(
        !report.contains("skipped 'needs the ackee program"),
        "the headless tests found no ackee:\n{report}"
    );
    eprintln!("{report}");
}

#[test]
fn a_scripts_scene_is_the_one_the_editor_writes_for_the_same_edits() {
    let Some(python) = python() else {
        eprintln!("no Python 3.9 or newer found; the script did not run");
        return;
    };
    // The script, through `ackee mcp --stdio`.
    let scripted = demo_project("tidy_script");
    let output = Command::new(python)
        .arg("-I")
        .arg(root().join("tools/python/examples/tidy_crates.py"))
        .arg(&scripted)
        .env("ACKEE_EXE", env!("CARGO_BIN_EXE_ackee"))
        .output()
        .expect("python runs");
    assert!(
        output.status.success(),
        "the script failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let said: serde_json::Value = serde_json::from_slice(&output.stdout).expect("it says JSON");
    assert!(said["crates"].as_u64().unwrap_or(0) >= 4, "{said}");
    assert_eq!(
        said["undo"], "Tidy the crates",
        "one step, under the script's name"
    );
    assert_eq!(
        said["stack"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|label| *label == "Tidy the crates")
            .count(),
        1,
        "{said}"
    );

    // The same edits made in the editor core, as the window makes them.
    let edited = demo_project("tidy_editor");
    let session = ackee_mcp::Session::open(ackee_mcp::SessionOptions {
        project: edited.clone(),
        ..Default::default()
    })
    .expect("the demo opens");
    let shared = session.shared();
    {
        let mut session = shared.borrow_mut();
        let editor = session.editor_mut();
        // By scene id, as a script names them: an edit can give an entity a new handle.
        let mut crates: Vec<(String, u64)> = editor
            .hierarchy()
            .iter()
            .filter(|row| row.label.to_lowercase().contains("crate"))
            .filter_map(|row| Some((row.label.clone(), editor.scene_id(row.entity)?)))
            .collect();
        crates.sort();
        assert_eq!(
            said["crates"],
            crates.len(),
            "the script and the editor found the same crates"
        );
        for (index, (_, id)) in crates.iter().enumerate() {
            let entity = editor.entity_with_scene_id(*id).unwrap();
            editor
                .rename(entity, &format!("crate_{:02}", index + 1))
                .unwrap();
            let entity = editor.entity_with_scene_id(*id).unwrap();
            let mut transform = editor.transform(entity).unwrap();
            transform.translation =
                ackee_engine::core::math::Vec3::new(2.0 * index as f32, 0.5, 8.0);
            editor.set_transform(entity, transform, None).unwrap();
            editor.end_interaction();
        }
        editor.save().unwrap();
    }
    let read = |dir: &Path| std::fs::read_to_string(dir.join("assets/level.ron")).unwrap();
    assert_eq!(
        read(&scripted),
        read(&edited),
        "the script's scene and the editor's are the same file"
    );
    assert_ne!(
        read(&scripted),
        std::fs::read_to_string(root().join("samples/demo_assets/level.ron")).unwrap(),
        "the script changed the scene"
    );
}
