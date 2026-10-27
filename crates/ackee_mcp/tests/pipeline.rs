//! Phase 84's tools: `history.*` joining a script's calls into one undo step, the `batch.*`
//! actions, and `vcs.*` on a temporary Git repository through a fake `git lfs`.

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use ackee_mcp::desc::Permission;
use ackee_mcp::session::{Session, SessionOptions};
use ackee_mcp::testing::Harness;
use serde_json::{Value, json};
use support::{failed, harness, ok};

fn labels(harness: &mut Harness) -> Vec<String> {
    let rows = ok(&harness.call("scene.hierarchy", json!({ "limit": 2000 })))["rows"].clone();
    rows.as_array()
        .unwrap()
        .iter()
        .map(|row| row["label"].as_str().unwrap().to_owned())
        .collect()
}

fn id_of(harness: &mut Harness, label: &str) -> i64 {
    let found = ok(&harness.call("scene.find", json!({ "name_contains": label }))).clone();
    found["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["label"] == label)
        .unwrap_or_else(|| panic!("`{label}` in {found}"))["id"]
        .as_i64()
        .unwrap()
}

#[test]
fn a_group_of_calls_is_one_undo_step() {
    let (_dir, _session, mut harness) = harness("pipeline_group");
    let before = labels(&mut harness);
    let crate1 = id_of(&mut harness, "Crate1");
    let crate2 = id_of(&mut harness, "Crate2");

    let error = failed(&harness.call("history.end_group", json!({})));
    assert!(error.contains("no undo group is open"), "{error}");
    ok(&harness.call("history.begin_group", json!({})));
    let error = failed(&harness.call("history.begin_group", json!({})));
    assert!(error.contains("already open"), "{error}");
    ok(&harness.call(
        "scene.rename",
        json!({ "entity": crate1, "name": "CrateA" }),
    ));
    ok(&harness.call(
        "scene.rename",
        json!({ "entity": crate2, "name": "CrateB" }),
    ));
    ok(&harness.call(
        "scene.set_transform",
        json!({ "entity": crate1, "position": [0.0, 0.5, 9.0] }),
    ));
    let ended = ok(&harness.call("history.end_group", json!({ "label": "Script" }))).clone();
    assert_eq!(ended["steps"], 3, "{ended}");
    assert_eq!(ended["undo"], "Script");

    let history = ok(&harness.call("scene.history", json!({}))).clone();
    assert_eq!(history["stack"], json!(["Script"]), "{history}");
    ok(&harness.call("scene.undo", json!({})));
    assert_eq!(
        labels(&mut harness),
        before,
        "one undo takes the whole script back"
    );
    ok(&harness.call("scene.redo", json!({})));
    let after = labels(&mut harness);
    assert!(after.contains(&"CrateA".to_owned()) && after.contains(&"CrateB".to_owned()));

    // A group of one step is that step, renamed; an empty group changes nothing.
    ok(&harness.call("history.begin_group", json!({})));
    ok(&harness.call(
        "scene.rename",
        json!({ "entity": crate1, "name": "CrateC" }),
    ));
    let one = ok(&harness.call("history.end_group", json!({ "label": "One" }))).clone();
    assert_eq!(
        (one["steps"].clone(), one["undo"].clone()),
        (json!(1), json!("One"))
    );
    ok(&harness.call("history.begin_group", json!({})));
    let none = ok(&harness.call("history.end_group", json!({}))).clone();
    assert_eq!(none["steps"], 0);
    assert_eq!(none["undo"], "One");
}

#[test]
fn batch_rename_plans_checks_moves_and_undoes_in_one_step() {
    let (dir, _session, mut harness) = harness("pipeline_rename");
    let assets = dir.join("assets");

    let error = failed(&harness.call("batch.rename", json!({ "prefix": "x" })));
    assert!(error.contains("name the assets"), "{error}");
    let error = failed(&harness.call("batch.rename", json!({ "types": ["Sound"] })));
    assert!(error.contains("changes nothing"), "{error}");
    // Two assets given one name, and a name another file has, are refused before anything moves.
    let error = failed(&harness.call(
        "batch.rename",
        json!({ "types": ["Sound"], "find": "jump", "replace": "win" }),
    ));
    assert!(error.contains("already there"), "{error}");
    // `ab` and `aab` both lose their `a`s and would both be `b`.
    std::fs::copy(assets.join("sounds/jump.wav"), assets.join("sounds/ab.wav")).unwrap();
    std::fs::copy(
        assets.join("sounds/jump.wav"),
        assets.join("sounds/aab.wav"),
    )
    .unwrap();
    let error = failed(&harness.call(
        "batch.rename",
        json!({ "paths": ["sounds/ab.wav", "sounds/aab.wav"], "find": "a", "replace": "" }),
    ));
    assert!(error.contains("two assets"), "{error}");
    std::fs::remove_file(assets.join("sounds/ab.wav")).unwrap();
    std::fs::remove_file(assets.join("sounds/aab.wav")).unwrap();

    let plan = ok(&harness.call(
        "batch.rename",
        json!({ "types": ["Sound"], "prefix": "sfx_", "number_from": 1, "dry_run": true }),
    ))
    .clone();
    assert_eq!(plan["dryRun"], true);
    assert_eq!(
        plan["changes"],
        json!([
            { "path": "sounds/jump.wav", "to": "sounds/sfx_jump_01.wav" },
            { "path": "sounds/pickup.wav", "to": "sounds/sfx_pickup_02.wav" },
            { "path": "sounds/win.wav", "to": "sounds/sfx_win_03.wav" },
        ])
    );
    assert!(
        assets.join("sounds/jump.wav").exists(),
        "a dry run moves nothing"
    );

    let done = ok(&harness.call(
        "batch.rename",
        json!({ "types": ["Sound"], "prefix": "sfx_", "number_from": 1 }),
    ))
    .clone();
    assert_eq!(done["undo"], "Rename 3 Assets by Rule", "{done}");
    assert!(assets.join("sounds/sfx_win_03.wav").exists());
    let history = ok(&harness.call("scene.history", json!({}))).clone();
    assert_eq!(history["stack"], json!(["Rename 3 Assets by Rule"]));
    ok(&harness.call("scene.undo", json!({})));
    for name in ["jump", "pickup", "win"] {
        assert!(
            assets.join(format!("sounds/{name}.wav")).exists(),
            "{name} is back"
        );
    }

    // A material keeps `.material.ron`; snake case and a find run before the prefix.
    let plan = ok(&harness.call(
        "batch.rename",
        json!({ "text": "gold", "find": "gold", "replace": "BrightGold", "case": "snake", "prefix": "m_", "dry_run": true }),
    ))
    .clone();
    assert_eq!(
        plan["changes"],
        json!([{ "path": "materials/gold.material.ron", "to": "materials/m_bright_gold.material.ron" }])
    );
}

#[test]
fn batch_resize_writes_max_sizes_as_one_step_and_skips_what_is_not_a_texture() {
    let (dir, _session, mut harness) = harness("pipeline_resize");
    let sidecar = dir.join("assets/textures/grid.png.texture.ron");
    let sidecar = if sidecar.exists() {
        sidecar
    } else {
        dir.join("assets/textures/grid.texture.ron")
    };
    let had = sidecar.exists();

    let error = failed(&harness.call("batch.resize", json!({ "types": ["Texture"] })));
    assert!(error.contains("max_size"), "{error}");
    let error = failed(&harness.call(
        "batch.resize",
        json!({ "types": ["Texture"], "scale": 2.0 }),
    ));
    assert!(error.contains("scale"), "{error}");

    let plan = ok(&harness.call(
        "batch.resize",
        json!({ "paths": ["textures/grid.png", "level.ron"], "scale": 0.5, "dry_run": true }),
    ))
    .clone();
    assert_eq!(plan["skipped"], json!(["level.ron"]));
    assert_eq!(plan["changes"].as_array().unwrap().len(), 1, "{plan}");

    let done = ok(&harness.call(
        "batch.resize",
        json!({ "types": ["Texture"], "max_size": 64, "downlevel": 32 }),
    ))
    .clone();
    let count = done["changes"].as_array().unwrap().len();
    assert!(count >= 1, "{done}");
    assert_eq!(
        done["undo"],
        format!(
            "Resize {count} Texture{}",
            if count == 1 { "" } else { "s" }
        )
    );
    let settings = ok(&harness.call(
        "assets.settings_get",
        json!({ "path": "textures/grid.png" }),
    ))
    .clone();
    assert_eq!(settings["settings"]["max_size"]["full"], 64, "{settings}");
    assert_eq!(
        settings["settings"]["max_size"]["downlevel"], 32,
        "{settings}"
    );
    ok(&harness.call("scene.undo", json!({})));
    let settings = ok(&harness.call(
        "assets.settings_get",
        json!({ "path": "textures/grid.png" }),
    ))
    .clone();
    assert_ne!(settings["settings"]["max_size"]["full"], 64, "{settings}");
    assert_eq!(sidecar.exists(), had);
}

#[test]
fn batch_reimport_skips_what_was_never_imported() {
    let (_dir, _session, mut harness) = harness("pipeline_reimport");
    let done = ok(&harness.call(
        "batch.reimport",
        json!({ "paths": ["models/cube.gltf", "level.ron"], "dry_run": true }),
    ))
    .clone();
    assert_eq!(done["changes"], json!([]), "{done}");
    assert_eq!(done["skipped"], json!(["level.ron", "models/cube.gltf"]));
    let error = failed(&harness.call("batch.reimport", json!({ "paths": ["../outside.gltf"] })));
    assert!(!error.is_empty());
}

// ----- vcs.* -------------------------------------------------------------------------------

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=Ackee Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The demo as a project in a temporary Git repository (never inside this checkout), with a
/// fake `git` that answers `git lfs` from files and passes everything else to Git.
fn repository(name: &str) -> (PathBuf, PathBuf) {
    let base = std::env::temp_dir()
        .join("ackee-p84-mcp-vcs")
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("project");
    let source = support::project(&format!("vcs_{name}"));
    copy(&source, &project);
    let project = ackee_editor_core::source_control::absolute(&project);
    std::fs::write(project.join(".gitattributes"), "*.png lockable\n").unwrap();
    git(&project, &["init", "-q", "-b", "main"]);
    git(&project, &["add", "."]);
    git(&project, &["commit", "-q", "-m", "first"]);

    let tools = base.join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    let program = if cfg!(windows) {
        let path = tools.join("git.cmd");
        std::fs::write(
            &path,
            "@echo off\r\nif \"%1\"==\"lfs\" goto fake\r\ngit %*\r\nexit /b\r\n:fake\r\n\
             echo %*>>\"%~dp0args.log\"\r\n\
             if exist \"%~dp0lfs-%2%3.out\" type \"%~dp0lfs-%2%3.out\"\r\nexit /b 0\r\n",
        )
        .unwrap();
        path
    } else {
        let path = tools.join("git");
        std::fs::write(
            &path,
            "#!/bin/sh\nif [ \"$1\" != lfs ]; then exec git \"$@\"; fi\nhere=$(dirname \"$0\")\n\
             echo \"$*\" >> \"$here/args.log\"\n\
             [ -f \"$here/lfs-$2$3.out\" ] && cat \"$here/lfs-$2$3.out\"\nexit 0\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    };
    // The project names the fake, so the session's editor opens it as a person's would.
    let manifest = std::fs::read_to_string(project.join("ackee.toml")).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        format!(
            "{manifest}\n[source_control]\nprovider = \"git\"\ngit = '{}'\n",
            program.display()
        ),
    )
    .unwrap();
    (project, tools)
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn vcs_harness(project: &Path) -> Harness {
    let session = Session::open(SessionOptions {
        project: project.to_path_buf(),
        ..SessionOptions::default()
    })
    .unwrap_or_else(|error| panic!("{error}"))
    .shared();
    let mut harness = Harness::sets(
        |server| ackee_mcp::tools::add_all(server, session.clone(), None),
        Permission::ALL.to_vec(),
    );
    harness.initialize();
    harness
}

fn file<'a>(status: &'a Value, path: &str) -> &'a Value {
    status["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["path"] == path)
        .unwrap_or_else(|| panic!("`{path}` in {status}"))
}

#[test]
fn vcs_status_locks_and_checkout_go_through_the_projects_git() {
    let (project, tools) = repository("tools");
    std::fs::write(project.join("assets/level.ron"), "(entities: [])\n").unwrap();
    std::fs::write(project.join("assets/new.png"), b"new").unwrap();
    std::fs::write(
        tools.join("lfs-lock--json.out"),
        r#"{"id":"5","path":"assets/textures/grid.png","owner":{"name":"Ada"}}"#,
    )
    .unwrap();
    std::fs::write(
        tools.join("lfs-locks--verify.out"),
        r#"{"ours":[],"theirs":[{"id":"6","path":"assets/models/robot.gltf","owner":{"name":"Bo"}}]}"#,
    )
    .unwrap();
    let mut harness = vcs_harness(&project);

    let status = ok(&harness.call("vcs.status", json!({}))).clone();
    assert_eq!(status["provider"], "git");
    assert_eq!(status["checkoutOnEdit"], false);
    assert_eq!(file(&status, "level.ron")["state"], "modified");
    assert_eq!(file(&status, "new.png")["state"], "untracked");
    assert_eq!(file(&status, "textures/grid.png")["lockable"], true);
    let named = ok(&harness.call("vcs.status", json!({ "paths": ["input.ron"] }))).clone();
    assert_eq!(file(&named, "input.ron")["state"], "unchanged");

    let locks = ok(&harness.call("vcs.locks", json!({}))).clone();
    assert_eq!(
        locks["locks"],
        json!([{ "path": "models/robot.gltf", "owner": "Bo", "mine": false, "id": "6" }])
    );
    let locked = ok(&harness.call("vcs.lock", json!({ "paths": ["textures/grid.png"] }))).clone();
    assert_eq!(locked["locks"][0]["path"], "textures/grid.png");
    assert_eq!(locked["locks"][0]["mine"], true);
    let checked = ok(&harness.call(
        "vcs.checkout",
        json!({ "paths": ["textures/grid.png", "level.ron"] }),
    ))
    .clone();
    assert_eq!(
        checked["done"],
        json!(["locked `assets/textures/grid.png`"]),
        "only the lockable file is locked"
    );
    ok(&harness.call(
        "vcs.unlock",
        json!({ "paths": ["textures/grid.png"], "force": true }),
    ));
    let error = failed(&harness.call("vcs.lock", json!({ "paths": ["../../outside.png"] })));
    assert!(!error.is_empty());

    let calls = std::fs::read_to_string(tools.join("args.log")).unwrap();
    let calls: Vec<&str> = calls.lines().map(str::trim).collect();
    assert!(
        calls.contains(&"lfs lock --json assets/textures/grid.png"),
        "{calls:#?}"
    );
    assert!(
        calls.contains(&"lfs unlock --json --force assets/textures/grid.png"),
        "{calls:#?}"
    );
    assert!(
        calls.iter().all(|call| !call.contains("level.ron")),
        "{calls:#?}"
    );
}

#[test]
fn vcs_says_when_the_project_has_no_source_control() {
    let dir = support::project("pipeline_no_vcs");
    let manifest = std::fs::read_to_string(dir.join("ackee.toml")).unwrap();
    std::fs::write(
        dir.join("ackee.toml"),
        format!("{manifest}\n[source_control]\nprovider = \"none\"\n"),
    )
    .unwrap();
    let mut harness = vcs_harness(&dir);
    let error = failed(&harness.call("vcs.status", json!({})));
    assert!(error.contains("neither Git nor Perforce"), "{error}");
}
