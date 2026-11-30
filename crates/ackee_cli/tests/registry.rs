//! `ackee projects` and `ackee engines` (Phase 93a): the Ackee Launcher's per-user lists from
//! the command line, and `ackee new` and `ackee edit` adding the project they touch.
//!
//! Every test gives `ackee` a settings folder of its own (`ACKEE_USER_DIR`), so none of them
//! reads or writes another's lists, or the developer's.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn scratch(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("ackee_cli_registry_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    ackee_project::normalize(&dir).unwrap()
}

fn run(program: &Path, args: &[&str], user_dir: &Path) -> Output {
    Command::new(program)
        .args(args)
        .env("ACKEE_USER_DIR", user_dir)
        .output()
        .expect("ackee runs")
}

fn ackee(args: &[&str], user_dir: &Path) -> Output {
    run(Path::new(env!("CARGO_BIN_EXE_ackee")), args, user_dir)
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The output of a command that must succeed.
fn ok(args: &[&str], user_dir: &Path) -> String {
    let output = ackee(args, user_dir);
    assert!(output.status.success(), "{args:?}: {}", text(&output));
    text(&output)
}

/// The message of a command that must fail.
fn refused(args: &[&str], user_dir: &Path) -> String {
    let output = ackee(args, user_dir);
    assert!(!output.status.success(), "{args:?}: {}", text(&output));
    text(&output)
}

fn json(args: &[&str], user_dir: &Path) -> Value {
    let output = ackee(args, user_dir);
    assert!(output.status.success(), "{args:?}: {}", text(&output));
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("{args:?} did not print JSON ({e}): {}", text(&output)))
}

fn projects(user_dir: &Path) -> Vec<Value> {
    json(&["projects", "list", "--json"], user_dir)["projects"]
        .as_array()
        .unwrap()
        .clone()
}

/// A folder as the lists write one.
fn stored(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn engine_checkout() -> PathBuf {
    ackee_project::normalize(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// A project that is only its manifest, for the tests that never build one.
fn bare_project(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("ackee.toml"),
        format!("[project]\nname = \"{name}\"\nlanguage = \"graph\"\n"),
    )
    .unwrap();
}

#[test]
fn new_records_the_project_and_writes_what_the_launcher_lists_it_by() {
    let dir = scratch("new");
    let user = dir.join("user");
    let games = dir.join("games");
    assert!(projects(&user).is_empty());
    assert!(
        ok(&["projects", "list"], &user).contains("no projects yet"),
        "an empty list says how to fill it"
    );

    ok(
        &[
            "new",
            "my_game",
            "--lang",
            "rust",
            "--dir",
            games.to_str().unwrap(),
        ],
        &user,
    );
    let manifest = std::fs::read_to_string(games.join("my_game/ackee.toml")).unwrap();
    let parsed = ackee_project::Manifest::parse(&manifest).unwrap();
    assert_eq!(parsed.project.title.as_deref(), Some("my_game"));
    assert_eq!(parsed.project.description.as_deref(), Some(""));
    assert_eq!(
        parsed.project.engine.as_deref(),
        Some(ackee_project::ENGINE_VERSION)
    );

    let listed = projects(&user);
    assert_eq!(listed.len(), 1, "{listed:?}");
    let row = &listed[0];
    assert_eq!(row["path"], stored(&games.join("my_game")));
    assert_eq!(row["state"], "ok");
    assert_eq!(row["name"], "my_game");
    assert_eq!(row["title"], "my_game");
    assert_eq!(row["language"], "rust");
    assert_eq!(row["engine_version"], ackee_project::ENGINE_VERSION);
    assert_eq!(
        row["engine_root"],
        stored(&engine_checkout()),
        "read from the project's Cargo.toml"
    );
    assert_eq!(
        row["engine"],
        Value::Null,
        "that checkout is not on the engines list yet"
    );
    assert!(row["last_opened"].as_u64().unwrap() > 0);
    assert_eq!(row["pinned"], false);

    // Once the engine is listed, the project names it by id.
    ok(&["engines", "add"], &user);
    let engine_id = json(&["engines", "list", "--json"], &user)["default"].clone();
    assert!(engine_id.is_string(), "{engine_id}");
    assert_eq!(projects(&user)[0]["engine"], engine_id);

    // A second project lists too, and the plain listing names both.
    ok(
        &[
            "new",
            "doors",
            "--lang",
            "graph",
            "--dir",
            games.to_str().unwrap(),
        ],
        &user,
    );
    assert_eq!(projects(&user).len(), 2);
    let plain = ok(&["projects", "list"], &user);
    assert!(
        plain.contains("my_game") && plain.contains("doors"),
        "{plain}"
    );
    assert!(plain.contains("rust") && plain.contains("graph"), "{plain}");
    let _ = std::fs::remove_dir_all(dir);
}

/// `ackee edit` adds the project before the editor opens, and a screenshot run, which is a
/// tool's and not the developer's, adds nothing. The `ackee` here is a copy with no editor
/// beside it, so `edit` stops where it would have started one.
#[test]
fn edit_records_the_project_and_a_screenshot_does_not() {
    let dir = scratch("edit");
    let user = dir.join("user");
    let games = dir.join("games");
    let alone = dir
        .join("bin")
        .join(format!("ackee{}", std::env::consts::EXE_SUFFIX));
    std::fs::create_dir_all(alone.parent().unwrap()).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_ackee"), &alone).unwrap();

    ok(
        &[
            "new",
            "doors",
            "--lang",
            "graph",
            "--dir",
            games.to_str().unwrap(),
        ],
        &user,
    );
    let project = games.join("doors");
    let project_arg = project.to_str().unwrap();
    ok(&["projects", "remove", project_arg], &user);
    assert!(projects(&user).is_empty());

    let shot = dir.join("shot.png");
    let output = run(
        &alone,
        &["edit", project_arg, "--screenshot", shot.to_str().unwrap()],
        &user,
    );
    assert!(text(&output).contains("ackee_editor"), "{}", text(&output));
    assert!(projects(&user).is_empty(), "a screenshot opens nothing");

    // The same copy has no launcher beside it either, and says so.
    let output = run(&alone, &["launcher"], &user);
    assert!(!output.status.success());
    assert!(
        text(&output).contains("ackee_launcher"),
        "{}",
        text(&output)
    );

    let output = run(&alone, &["edit", project_arg], &user);
    assert!(text(&output).contains("ackee_editor"), "{}", text(&output));
    let listed = projects(&user);
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["path"], stored(&project));
    assert!(listed[0]["last_opened"].as_u64().unwrap() > 0);

    // A project an editor already has open is brought forward and not opened twice: `edit`
    // succeeds without looking for an editor to start, and leaves the request the open
    // editor watches for.
    let held = ackee_launcher_core::editor_lock::EditorLock::acquire(&project)
        .unwrap()
        .expect("nothing else has it open");
    let output = run(&alone, &["edit", project_arg], &user);
    assert!(output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("already open"), "{}", text(&output));
    assert!(project.join(".ackee/editor.focus").is_file());
    drop(held);
    let output = run(&alone, &["edit", project_arg], &user);
    assert!(
        !output.status.success(),
        "closed again, it is opened as before"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn projects_are_added_scanned_removed_and_listed_when_missing() {
    let dir = scratch("projects");
    let user = dir.join("user");
    let games = dir.join("games");
    bare_project(&games.join("alpha"), "alpha");
    bare_project(&games.join("studio/beta"), "beta");
    bare_project(&games.join("studio/deep/down/gamma"), "gamma");
    bare_project(&games.join("target/debug/copied"), "copied");
    std::fs::create_dir_all(games.join("not_a_project")).unwrap();

    let added = ok(
        &["projects", "add", games.join("alpha").to_str().unwrap()],
        &user,
    );
    assert!(added.contains("added `alpha`"), "{added}");
    let again = ok(
        &["projects", "add", games.join("alpha").to_str().unwrap()],
        &user,
    );
    assert!(again.contains("already listed"), "{again}");
    assert_eq!(projects(&user).len(), 1);
    assert_eq!(projects(&user)[0]["last_opened"], 0, "added is not opened");

    let not_one = refused(
        &[
            "projects",
            "add",
            games.join("not_a_project").to_str().unwrap(),
        ],
        &user,
    );
    assert!(not_one.contains("not an Ackee project"), "{not_one}");

    // A scan finds what is no more than three folders down, and stays out of build output.
    let scanned = ok(&["projects", "scan", games.to_str().unwrap()], &user);
    assert!(scanned.contains("2 project(s) found, 1 new"), "{scanned}");
    let deeper = ok(
        &["projects", "scan", games.to_str().unwrap(), "--depth", "4"],
        &user,
    );
    assert!(deeper.contains("3 project(s) found, 1 new"), "{deeper}");
    let names: Vec<String> = projects(&user)
        .iter()
        .map(|row| row["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["alpha", "beta", "gamma"], "none opened: by path");
    let bad_depth = refused(
        &[
            "projects",
            "scan",
            games.to_str().unwrap(),
            "--depth",
            "far",
        ],
        &user,
    );
    assert!(bad_depth.contains("--depth"), "{bad_depth}");

    // A project whose folder has gone stays on the list, and is said to be missing.
    std::fs::remove_dir_all(games.join("studio/beta")).unwrap();
    let listed = projects(&user);
    let beta = listed.iter().find(|row| row["name"] == "beta").unwrap();
    assert_eq!(beta["state"], "missing");
    assert!(ok(&["projects", "list"], &user).contains("MISSING"));

    // Removing takes the row and leaves the files.
    let removed = ok(
        &["projects", "remove", games.join("alpha").to_str().unwrap()],
        &user,
    );
    assert!(removed.contains("untouched"), "{removed}");
    assert!(games.join("alpha/ackee.toml").is_file());
    let gone = refused(
        &["projects", "remove", games.join("alpha").to_str().unwrap()],
        &user,
    );
    assert!(gone.contains("not on the list"), "{gone}");
    // A missing project can be removed by the folder it had.
    ok(
        &[
            "projects",
            "remove",
            games.join("studio/beta").to_str().unwrap(),
        ],
        &user,
    );
    assert_eq!(projects(&user).len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn engines_are_added_defaulted_and_removed() {
    let dir = scratch("engines");
    let user = dir.join("user");
    assert!(
        ok(&["engines", "list"], &user).contains("no engines yet"),
        "an empty list says how to fill it"
    );
    assert!(ok(&["engines", "default"], &user).contains("no engines yet"));

    // Without a folder: the engine this `ackee` belongs to, with its programs beside it.
    ok(&["engines", "add"], &user);
    let listed = json(&["engines", "list", "--json"], &user);
    let own = &listed["engines"][0];
    assert_eq!(own["root"], stored(&engine_checkout()));
    assert_eq!(
        own["bin"],
        stored(Path::new(env!("CARGO_BIN_EXE_ackee")).parent().unwrap())
    );
    assert_eq!(own["state"], "ready");
    assert_eq!(own["default"], true);
    let own_id = own["id"].as_str().unwrap().to_owned();
    assert_eq!(listed["default"], own_id.as_str());
    // The same engine again is the same row.
    ok(&["engines", "add"], &user);
    assert_eq!(
        json(&["engines", "list", "--json"], &user)["engines"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // A folder that is not a checkout is refused; one that is, and is not built, says so.
    let not_engine = refused(&["engines", "add", dir.to_str().unwrap()], &user);
    assert!(
        not_engine.contains("not an Ackee engine checkout"),
        "{not_engine}"
    );
    let second = dir.join("second");
    std::fs::create_dir_all(second.join("sdk/rust/ackee")).unwrap();
    std::fs::create_dir_all(second.join("sdk/cpp")).unwrap();
    std::fs::write(second.join("sdk/rust/ackee/Cargo.toml"), "").unwrap();
    std::fs::write(second.join("sdk/cpp/ackeeConfig.cmake"), "").unwrap();
    let added = ok(
        &[
            "engines",
            "add",
            second.to_str().unwrap(),
            "--label",
            "Second Engine",
        ],
        &user,
    );
    assert!(added.contains("engine `second-engine`"), "{added}");
    assert!(added.contains("not built yet"), "{added}");
    let listed = json(&["engines", "list", "--json"], &user);
    let row = &listed["engines"][1];
    assert_eq!(row["id"], "second-engine");
    assert_eq!(row["label"], "Second Engine");
    assert_eq!(row["state"], "not_built");
    assert_eq!(row["bin"], stored(&second.join("target/debug")));
    assert_eq!(row["default"], false, "the first engine stays the default");

    // --bin names a program folder anywhere, as a shared target directory is.
    let elsewhere = dir.join("targets/second");
    ok(
        &[
            "engines",
            "add",
            second.to_str().unwrap(),
            "--bin",
            elsewhere.to_str().unwrap(),
        ],
        &user,
    );
    let listed = json(&["engines", "list", "--json"], &user);
    assert_eq!(listed["engines"][2]["id"], "second");
    assert_eq!(listed["engines"][2]["bin"], stored(&elsewhere));

    ok(&["engines", "default", "second-engine"], &user);
    assert_eq!(ok(&["engines", "default"], &user).trim(), "second-engine");
    let unknown = refused(&["engines", "default", "nowhere"], &user);
    assert!(
        unknown.contains("no engine `nowhere`") && unknown.contains(&own_id),
        "{unknown}"
    );
    let plain = ok(&["engines", "list"], &user);
    assert!(
        plain.contains("Second Engine (default)  [not built]"),
        "{plain}"
    );

    // Removing the default hands it to the first engine left.
    ok(&["engines", "remove", "second-engine"], &user);
    assert_eq!(ok(&["engines", "default"], &user).trim(), own_id);
    let gone = refused(&["engines", "remove", "second-engine"], &user);
    assert!(gone.contains("no engine `second-engine`"), "{gone}");
    assert!(
        second.join("sdk/cpp/ackeeConfig.cmake").is_file(),
        "files stay"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_commands_explain_themselves() {
    let dir = scratch("usage");
    let user = dir.join("user");
    let help = ok(&["--help"], &user);
    assert!(help.contains("ackee projects list"), "{help}");
    assert!(help.contains("ackee engines list"), "{help}");
    assert!(ok(&["projects"], &user).contains("ackee projects <action>"));
    assert!(ok(&["engines"], &user).contains("ackee engines <action>"));
    let unknown = refused(&["projects", "open"], &user);
    assert!(unknown.contains("unknown action `open`"), "{unknown}");
    let unknown = refused(&["engines", "build"], &user);
    assert!(unknown.contains("unknown action `build`"), "{unknown}");
    let needs_dir = refused(&["projects", "add"], &user);
    assert!(needs_dir.contains("needs one folder"), "{needs_dir}");
    assert!(!user.exists(), "asking for help writes nothing");
    let _ = std::fs::remove_dir_all(dir);
}

/// A list file that cannot be read stops `ackee projects`, which is about nothing else, and
/// does not stop `ackee new`, which only mentions it.
#[test]
fn a_broken_list_warns_new_and_is_left_as_it_is() {
    let dir = scratch("broken");
    let user = dir.join("user");
    std::fs::create_dir_all(&user).unwrap();
    std::fs::write(user.join("projects.toml"), "not = = toml").unwrap();

    let listing = refused(&["projects", "list"], &user);
    assert!(listing.contains("invalid"), "{listing}");
    let made = ok(
        &[
            "new",
            "doors",
            "--lang",
            "graph",
            "--dir",
            dir.join("games").to_str().unwrap(),
        ],
        &user,
    );
    assert!(
        made.contains("warning: the launcher's project list"),
        "{made}"
    );
    assert!(dir.join("games/doors/ackee.toml").is_file());
    assert_eq!(
        std::fs::read_to_string(user.join("projects.toml")).unwrap(),
        "not = = toml"
    );
    let _ = std::fs::remove_dir_all(dir);
}

fn cmake_available() -> bool {
    if Command::new("cmake").arg("--version").output().is_ok() {
        return true;
    }
    assert!(
        std::env::var_os("ACKEE_REQUIRE_CPP").is_none(),
        "cmake is required for the C++ project"
    );
    eprintln!("skipping the C++ project: cmake not found");
    false
}

/// 93f: a project whose engine has moved is pointed at an engine again with `ackee retarget`,
/// and builds, in Rust and in C++.
///
/// There is one checkout to test with, so the second engine is this one seen from a project
/// that names another: the project is first pointed at a checkout that is not there, as one
/// is after its engine's folder is moved.
#[test]
fn a_retargeted_project_builds_again() {
    let dir = scratch("retarget");
    let user = dir.join("user");
    let games = dir.join("games");
    let checkout = engine_checkout();
    let moved = dir.join("engine_that_moved");

    let mut languages = vec!["rust"];
    if cmake_available() {
        languages.push("cpp");
    }
    for language in languages {
        let name = format!("game_{language}");
        ok(
            &[
                "new",
                &name,
                "--lang",
                language,
                "--dir",
                games.to_str().unwrap(),
            ],
            &user,
        );
        let project = games.join(&name);
        let project_arg = project.to_str().unwrap();
        let engine_of = |user: &Path| {
            projects(user)
                .into_iter()
                .find(|row| row["name"] == name.as_str())
                .unwrap()["engine_root"]
                .clone()
        };
        assert_eq!(engine_of(&user), stored(&checkout));

        // The engine moves away: the project now names a checkout that is not there.
        let done = ackee_launcher_core::retarget::retarget(&project, &moved, None).unwrap();
        assert_eq!(done.changed.len(), 1, "{done:?}");
        assert_eq!(
            engine_of(&user),
            stored(&moved),
            "the list shows where it points"
        );

        // Pointed back at this engine, with the line that changed and nothing else.
        let pointed = ok(&["retarget", project_arg], &user);
        assert!(pointed.contains("now on the engine at"), "{pointed}");
        assert!(pointed.contains(&stored(&checkout)), "{pointed}");
        assert_eq!(engine_of(&user), stored(&checkout));
        let again = ok(&["retarget", project_arg], &user);
        assert!(again.contains("already on the engine"), "{again}");

        // And it builds.
        let build = Command::new(env!("CARGO_BIN_EXE_ackee"))
            .args(["build", project_arg])
            .env("ACKEE_USER_DIR", &user)
            .env(
                "CARGO_TARGET_DIR",
                checkout.join("target/ackee-test-modules/cli"),
            )
            .output()
            .expect("ackee runs");
        assert!(
            build.status.success(),
            "the {language} project builds after retargeting: {}",
            text(&build)
        );
    }

    // An engine named by folder must be one, and --engine with this checkout is this engine.
    let project = games.join("game_rust");
    let not_engine = refused(
        &[
            "retarget",
            project.to_str().unwrap(),
            "--engine",
            games.to_str().unwrap(),
        ],
        &user,
    );
    assert!(
        not_engine.contains("not an Ackee engine checkout"),
        "{not_engine}"
    );
    let same = ok(
        &[
            "retarget",
            project.to_str().unwrap(),
            "--engine",
            checkout.to_str().unwrap(),
        ],
        &user,
    );
    assert!(same.contains("already on the engine"), "{same}");

    // A Cargo.toml that no longer names a path is left alone, with the line to change.
    let cargo = project.join("Cargo.toml");
    let original = std::fs::read_to_string(&cargo).unwrap();
    let edited: String = original
        .lines()
        .map(|line| {
            if line.starts_with("ackee = ") {
                "ackee = \"0.1\"".to_owned()
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&cargo, &edited).unwrap();
    let unrecognised = refused(&["retarget", project.to_str().unwrap()], &user);
    assert!(unrecognised.contains("line"), "{unrecognised}");
    assert!(unrecognised.contains("ackee = \"0.1\""), "{unrecognised}");
    assert_eq!(std::fs::read_to_string(&cargo).unwrap(), edited);
    let _ = std::fs::remove_dir_all(dir);
}
