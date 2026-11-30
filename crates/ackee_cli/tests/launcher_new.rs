//! Phase 93e: a project made from the Ackee Launcher is the project `ackee new` makes, file for
//! file, for every template in every language.
//!
//! The launcher links no engine: New Project runs the chosen engine's `ackee new`. This drives
//! the launcher's model against the real `ackee` built beside these tests and compares what it
//! made with what the command line made.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ackee_launcher::model::{Model, NewProject};
use ackee_launcher_core::{Registry, stored_path};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ackee_cli_launcher_new_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    ackee_project::normalize(&dir).unwrap()
}

/// Every file under `dir`, by its path from `dir` with forward slashes.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let name = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(name, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// A project's files as they are compared: without the one line every new project gets a
/// fresh value on, its DLSS project id.
fn comparable(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut all = files(dir);
    if let Some(manifest) = all.get_mut("ackee.toml") {
        let text = String::from_utf8_lossy(manifest);
        let kept: Vec<&str> = text
            .lines()
            .filter(|line| !line.starts_with("dlss_project_id = "))
            .collect();
        *manifest = kept.join("\n").into_bytes();
    }
    all
}

#[test]
fn a_project_made_from_the_launcher_is_the_one_ackee_new_makes() {
    let dir = scratch("equal");
    let ackee = Path::new(env!("CARGO_BIN_EXE_ackee"));
    let checkout =
        ackee_project::normalize(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap();

    // The launcher's lists, with this engine on them.
    let registry = Registry::at(dir.join("launcher_user"));
    let engine = registry
        .update_engines(|list| {
            list.add(
                &stored_path(&checkout),
                &stored_path(ackee.parent().unwrap()),
                "",
            )
        })
        .unwrap();
    let mut model = Model::load(registry, Arc::new(|| {}));

    let mut compared = 0;
    for template in ["", "fps", "third_person", "top_down", "survival"] {
        for language in ["cpp", "rust", "graph"] {
            let name = format!(
                "{}_{language}",
                if template.is_empty() {
                    "blank"
                } else {
                    template
                }
            );

            // By the command line.
            let by_hand = dir.join("by_hand");
            let mut command = Command::new(ackee);
            command
                .args(["new", &name, "--lang", language, "--dir"])
                .arg(&by_hand)
                .env("ACKEE_USER_DIR", dir.join("by_hand_user"));
            if !template.is_empty() {
                command.args(["--template", template]);
            }
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "ackee new {name}: {}",
                String::from_utf8_lossy(&output.stderr)
            );

            // By the launcher.
            let by_launcher = dir.join("by_launcher");
            let job = model
                .create_project(NewProject {
                    engine: engine.clone(),
                    template: template.to_owned(),
                    language: language.to_owned(),
                    name: name.clone(),
                    title: name.clone(),
                    parent: by_launcher.clone(),
                    open_after: false,
                    graphics: String::new(),
                })
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(120);
            while model.busy() {
                assert!(Instant::now() < deadline, "`{name}` was not made in time");
                std::thread::sleep(Duration::from_millis(5));
            }
            model.poll();
            let tracked = model.job(job).unwrap();
            assert!(
                !tracked.job.is_running() && tracked.job.text().contains("created"),
                "{name}: {}",
                tracked.job.text()
            );

            let (hand, launcher) = (
                comparable(&by_hand.join(&name)),
                comparable(&by_launcher.join(&name)),
            );
            assert!(hand.contains_key("ackee.toml"), "{name}: {:?}", hand.keys());
            assert_eq!(
                hand.keys().collect::<Vec<_>>(),
                launcher.keys().collect::<Vec<_>>(),
                "{name}: the same files"
            );
            for (file, bytes) in &hand {
                assert!(
                    launcher[file] == *bytes,
                    "{name}: `{file}` differs between `ackee new` and the launcher"
                );
            }
            // And it is on the launcher's list, ready to open with the engine that made it.
            let card = model
                .card(&stored_path(&by_launcher.join(&name)))
                .unwrap_or_else(|| panic!("{name} is on the list"));
            assert_eq!(card.info.name, name);
            assert_eq!(card.info.language, language);
            compared += 1;
        }
    }
    assert_eq!(compared, 15, "five templates in three languages");

    // The graphics chosen in the launcher are in the project the engine makes: a preset, and
    // one switch changed over it.
    let lit = dir.join("lit");
    model
        .create_project(NewProject {
            engine: engine.clone(),
            template: String::new(),
            language: "rust".into(),
            name: "lit_game".into(),
            title: "lit_game".into(),
            parent: lit.clone(),
            open_after: false,
            graphics: "balanced,dynamic_gi=on".into(),
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    while model.busy() {
        assert!(Instant::now() < deadline, "`lit_game` was not made in time");
        std::thread::sleep(Duration::from_millis(5));
    }
    let manifest = std::fs::read_to_string(lit.join("lit_game/ackee.toml")).unwrap();
    let graphics = ackee_project::Manifest::parse(&manifest).unwrap().graphics;
    assert_eq!(graphics.get("anti_aliasing"), Some(2.0), "{manifest}");
    assert_eq!(graphics.get("ambient_occlusion"), Some(1.0), "{manifest}");
    assert_eq!(graphics.get("dynamic_gi"), Some(1.0), "{manifest}");
    assert_eq!(
        graphics.get("ray_traced_reflections"),
        Some(0.0),
        "{manifest}"
    );

    // 93e's other two tests, against the real engine: a bad name is refused with the CLI's own
    // message, and an existing folder is never written over.
    let bad = NewProject {
        engine: engine.clone(),
        template: String::new(),
        language: "rust".into(),
        name: "not-a-name".into(),
        title: String::new(),
        parent: dir.join("by_launcher"),
        open_after: false,
        graphics: String::new(),
    };
    let launcher_says = bad.problem().unwrap();
    let cli = Command::new(ackee)
        .args(["new", "not-a-name", "--lang", "rust", "--dir"])
        .arg(dir.join("refused"))
        .env("ACKEE_USER_DIR", dir.join("by_hand_user"))
        .output()
        .unwrap();
    let cli_says = String::from_utf8_lossy(&cli.stderr);
    assert!(!cli.status.success());
    assert!(
        cli_says.contains(&launcher_says),
        "the launcher says `{launcher_says}` and the CLI says `{cli_says}`"
    );

    let taken = NewProject {
        name: "blank_rust".into(),
        ..bad
    };
    let before = files(&dir.join("by_launcher/blank_rust"));
    assert!(taken.problem().unwrap().contains("already exists"));
    assert!(model.create_project(taken).is_err());
    assert!(before == files(&dir.join("by_launcher/blank_rust")));
    let _ = std::fs::remove_dir_all(dir);
}
