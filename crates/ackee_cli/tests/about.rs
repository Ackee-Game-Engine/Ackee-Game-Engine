//! What an engine says about itself (Phase 93b): `ackee --version --json`, `ackee new
//! --templates --json`, `ackee samples --json` and `ackee doctor`, as the Ackee Launcher reads
//! them through `ackee_launcher_core::probe`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ackee_launcher_core::probe::{DoctorReport, EngineInfo, SampleList, Status, TemplateList};
use serde_json::Value;

fn ackee_path() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_ackee"))
}

fn ackee(args: &[&str]) -> Command {
    let mut command = Command::new(ackee_path());
    command.args(args);
    command
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("not JSON ({e}): {}", text(output)))
}

/// The keys of a JSON object: the schema tests hold each answer to exactly these.
fn keys(value: &Value) -> BTreeSet<&str> {
    value
        .as_object()
        .unwrap_or_else(|| panic!("not an object: {value}"))
        .keys()
        .map(String::as_str)
        .collect()
}

fn set<'a>(names: &[&'a str]) -> BTreeSet<&'a str> {
    names.iter().copied().collect()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee_cli_about_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A program that prints one line and succeeds, standing in for a tool.
fn fake_tool(dir: &Path, name: &str, line: &str) -> PathBuf {
    if cfg!(windows) {
        let path = dir.join(format!("{name}.cmd"));
        std::fs::write(&path, format!("@echo {line}\r\n")).unwrap();
        path
    } else {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\necho '{line}'\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }
}

#[test]
fn the_engine_says_what_it_is() {
    // The plain line is what it always was: an older launcher, and scripts, read it.
    let plain = ackee(&["--version"]).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&plain.stdout).trim(),
        format!("ackee {}", ackee_project::ENGINE_VERSION)
    );

    let output = ackee(&["--version", "--json"]).output().unwrap();
    assert!(output.status.success(), "{}", text(&output));
    let answer = json(&output);
    assert_eq!(
        keys(&answer),
        set(&[
            "version",
            "abi",
            "commit",
            "profile",
            "rustc",
            "rust_version",
            "engine_root",
            "programs"
        ])
    );
    assert_eq!(keys(&answer["abi"]), set(&["major", "minor"]));
    assert_eq!(
        keys(&answer["programs"]),
        set(&["ackee", "player", "editor", "launcher"])
    );

    // And as the launcher reads it.
    let info = EngineInfo::ask(ackee_path()).unwrap();
    assert!(!info.older);
    assert_eq!(info.version, ackee_project::ENGINE_VERSION);
    assert_eq!(info.abi.major, 1);
    assert!(info.abi.minor >= 51, "{:?}", info.abi);
    assert!(
        matches!(info.profile.as_str(), "debug" | "release"),
        "{}",
        info.profile
    );
    assert!(
        ackee_launcher_core::probe::version_at_least(&info.rustc, &info.rust_version),
        "built with {} which is at least {}",
        info.rustc,
        info.rust_version
    );
    let root = PathBuf::from(info.engine_root.unwrap());
    assert!(root.join("sdk/rust/ackee/Cargo.toml").is_file());
    assert!(Path::new(&info.programs.ackee.unwrap()).is_file());
}

/// 93b's test: an engine from before this phase, which answers only `ackee 0.1.0`, is read as
/// an older engine and not as an error.
#[test]
fn an_engine_from_before_the_json_answers_is_read_as_older() {
    let dir = scratch("older");
    let old = fake_tool(&dir, "ackee", "ackee 0.0.9");
    let info = EngineInfo::ask(&old).unwrap();
    assert!(info.older);
    assert_eq!(info.version, "0.0.9");
    assert_eq!(info.programs.editor, None);

    // What it cannot answer is an error that says so, not a crash.
    let error = TemplateList::ask(&old).unwrap_err();
    assert!(error.contains("older than the launcher"), "{error}");

    // And a program that is not `ackee` at all is refused.
    let other = fake_tool(&dir, "rustc", "rustc 1.98.1 (48a229cea 2026-09-01)");
    assert!(EngineInfo::ask(&other).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_engine_says_what_it_can_make() {
    let output = ackee(&["new", "--templates", "--json"]).output().unwrap();
    assert!(output.status.success(), "{}", text(&output));
    let answer = json(&output);
    assert_eq!(keys(&answer), set(&["templates", "graphics"]));
    // The graphics a new project can be given: each switch, and presets with a value for
    // every one of them.
    assert_eq!(keys(&answer["graphics"]), set(&["switches", "presets"]));
    let switches = answer["graphics"]["switches"].as_array().unwrap();
    for switch in switches {
        assert_eq!(
            keys(switch),
            set(&["name", "title", "description", "choices"])
        );
    }
    for preset in answer["graphics"]["presets"].as_array().unwrap() {
        assert_eq!(
            keys(preset),
            set(&["name", "title", "description", "values"])
        );
        assert_eq!(preset["values"].as_array().unwrap().len(), switches.len());
    }
    for template in answer["templates"].as_array().unwrap() {
        assert_eq!(
            keys(template),
            set(&[
                "name",
                "title",
                "description",
                "languages",
                "book_page",
                "preview"
            ])
        );
    }

    let list = TemplateList::ask(ackee_path()).unwrap();
    // What the launcher sends for a choice is what `--graphics` reads: a preset by its name,
    // anything else as pairs.
    let graphics = list
        .graphics
        .clone()
        .expect("this engine has graphics switches");
    for preset in &graphics.presets {
        assert_eq!(graphics.arg(&preset.values), preset.name);
    }
    let mut custom = graphics.presets[0].values.clone();
    custom[1] = 1 - custom[1];
    let arg = graphics.arg(&custom);
    let read = ackee_project::graphics::GraphicsSection::parse_arg(&arg).unwrap();
    assert_eq!(read.0.len(), graphics.switches.len(), "{arg}");
    assert_eq!(
        read.get(&graphics.switches[1].name),
        Some(custom[1] as f32),
        "{arg}"
    );
    let names: Vec<&str> = list.templates.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        ["", "fps", "third_person", "top_down", "survival"],
        "the blank project, then the starters"
    );
    let book = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/book/src");
    for template in &list.templates {
        assert!(!template.title.is_empty() && !template.description.is_empty());
        assert_eq!(template.languages, ["cpp", "rust", "graph"]);
        let page = template.book_page.as_deref().unwrap();
        assert!(book.join(page).is_file(), "{page} is a page of the book");
    }

    // The plain listing is unchanged.
    let plain = ackee(&["new", "--templates"]).output().unwrap();
    assert!(
        text(&plain).contains("First-person shooter"),
        "{}",
        text(&plain)
    );
}

/// Also 93g's test: every row names a sample that exists, in the languages it claims.
#[test]
fn the_engine_says_which_samples_it_comes_with() {
    let output = ackee(&["samples", "--json"]).output().unwrap();
    assert!(output.status.success(), "{}", text(&output));
    let answer = json(&output);
    assert_eq!(keys(&answer), set(&["samples"]));
    for sample in answer["samples"].as_array().unwrap() {
        assert_eq!(
            keys(sample),
            set(&["name", "title", "description", "languages", "picture"])
        );
        for language in sample["languages"].as_array().unwrap() {
            assert_eq!(keys(language), set(&["language", "dir"]));
        }
    }

    let list = SampleList::ask(ackee_path()).unwrap();
    assert!(list.samples.len() >= 20, "{} samples", list.samples.len());
    let blaster = list
        .samples
        .iter()
        .find(|sample| sample.name == "blaster")
        .expect("Blaster is a sample");
    assert_eq!(blaster.title, "Ackee Blaster");
    let languages: Vec<&str> = blaster
        .languages
        .iter()
        .map(|language| language.language.as_str())
        .collect();
    assert_eq!(languages, ["cpp", "rust"]);
    assert!(
        list.samples.iter().all(|s| !s.name.starts_with("starter_")),
        "the templates are `ackee new`'s"
    );

    for sample in &list.samples {
        assert!(!sample.title.is_empty(), "{}", sample.name);
        assert!(!sample.languages.is_empty(), "{}", sample.name);
        for language in &sample.languages {
            let dir = Path::new(&language.dir);
            let manifest = std::fs::read_to_string(dir.join("ackee.toml"))
                .unwrap_or_else(|e| panic!("{}: {e}", language.dir));
            let manifest = ackee_project::Manifest::parse(&manifest)
                .unwrap_or_else(|e| panic!("{}: {e}", language.dir));
            let claimed = match manifest.project.language {
                ackee_project::Language::Cpp => "cpp",
                ackee_project::Language::Rust => "rust",
                ackee_project::Language::Graph => "graph",
            };
            assert_eq!(claimed, language.language, "{}", language.dir);
        }
    }

    let plain = ackee(&["samples"]).output().unwrap();
    assert!(text(&plain).contains("blaster"), "{}", text(&plain));
}

/// The doctor on this machine, without the two checks that take seconds. Whatever it finds,
/// every finding is whole, and its exit status agrees with its report.
#[test]
fn the_doctor_reports_every_check_and_its_exit_agrees() {
    let output = ackee(&["doctor", "--json", "--skip", "gpu,disk"])
        .output()
        .unwrap();
    let answer = json(&output);
    assert_eq!(keys(&answer), set(&["ok", "findings"]));
    for finding in answer["findings"].as_array().unwrap() {
        let mut expected = set(&["id", "title", "status", "detail"]);
        if finding.get("fix").is_some() {
            expected.insert("fix");
        }
        assert_eq!(keys(finding), expected);
        assert!(
            matches!(
                finding["status"].as_str(),
                Some("ok" | "warning" | "missing")
            ),
            "{finding}"
        );
        assert_eq!(
            finding["status"] == "ok",
            finding.get("fix").is_none(),
            "a fix for what needs one, and only that: {finding}"
        );
    }

    let report: DoctorReport = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report.ok, output.status.success(), "{}", text(&output));
    let ids: Vec<&str> = report.findings.iter().map(|f| f.id.as_str()).collect();
    for id in ["rust", "cargo", "cmake", "player", "editor", "steam"] {
        assert!(ids.contains(&id), "{id} is checked: {ids:?}");
    }
    assert!(!ids.contains(&"gpu") && !ids.contains(&"disk"), "skipped");
    assert_eq!(ids[0], "rust", "in the order a developer would fix them");
    // The tests are built by this toolchain, so the doctor finds it.
    let rust = report.find("rust").unwrap();
    assert_eq!(rust.status, Status::Ok, "{rust:?}");
    assert!(
        rust.detail.contains(env!("CARGO_PKG_RUST_VERSION")),
        "{rust:?}"
    );

    // The plain report says the same, a line a check.
    let plain = ackee(&["doctor", "--skip", "gpu,disk"]).output().unwrap();
    let plain = text(&plain);
    assert!(plain.contains("Rust") && plain.contains("CMake"), "{plain}");
    assert!(plain.contains("needs"), "{plain}");
}

/// 93b's test: a `PATH` with no CMake, and one with an old Rust, each give the named finding
/// and a non-zero exit.
#[test]
fn the_doctor_names_a_missing_cmake_and_an_old_rust() {
    let dir = scratch("doctor");
    let empty = dir.join("empty_path");
    std::fs::create_dir_all(&empty).unwrap();

    // A PATH with nothing on it: no CMake.
    let output = ackee(&["doctor", "--json", "--skip", "gpu,disk"])
        .env("PATH", &empty)
        .env_remove("CMAKE")
        .output()
        .unwrap();
    assert!(!output.status.success(), "something needed is missing");
    assert!(text(&output).contains("missing"), "{}", text(&output));
    let report: DoctorReport = serde_json::from_slice(&output.stdout).unwrap();
    assert!(!report.ok);
    let cmake = report.find("cmake").unwrap();
    assert_eq!(cmake.status, Status::Missing, "{cmake:?}");
    assert!(cmake.detail.contains("was not found"), "{cmake:?}");
    assert!(cmake.fix.contains("3.28"), "{cmake:?}");

    // An old Rust, and a CMake older than the SDK needs.
    let old_rust = fake_tool(&dir, "rustc", "rustc 1.80.0 (051478957 2024-07-21)");
    let old_cmake = fake_tool(&dir, "cmake", "cmake version 3.22.1");
    let output = ackee(&["doctor", "--json", "--skip", "gpu,disk"])
        .env("RUSTC", &old_rust)
        .env("CMAKE", &old_cmake)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let report: DoctorReport = serde_json::from_slice(&output.stdout).unwrap();
    let rust = report.find("rust").unwrap();
    assert_eq!(rust.status, Status::Missing, "{rust:?}");
    assert!(
        rust.detail.contains("1.80.0") && rust.detail.contains("older"),
        "{rust:?}"
    );
    assert!(rust.fix.contains("rustup"), "{rust:?}");
    let cmake = report.find("cmake").unwrap();
    assert_eq!(cmake.status, Status::Missing, "{cmake:?}");
    assert!(cmake.detail.contains("3.22.1"), "{cmake:?}");

    // New enough ones are fine, whatever else this machine has.
    let new_rust = fake_tool(&dir, "rustc_new", "rustc 1.99.0-nightly (abc 2026-10-01)");
    let new_cmake = fake_tool(&dir, "cmake_new", "cmake version 3.28.0");
    let output = ackee(&["doctor", "--json", "--skip", "gpu,disk"])
        .env("RUSTC", &new_rust)
        .env("CMAKE", &new_cmake)
        .output()
        .unwrap();
    let report: DoctorReport = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report.find("rust").unwrap().status, Status::Ok);
    assert_eq!(report.find("cmake").unwrap().status, Status::Ok);

    let unknown = ackee(&["doctor", "--fix"]).output().unwrap();
    assert!(!unknown.status.success(), "the doctor installs nothing");
    let _ = std::fs::remove_dir_all(dir);
}

fn cmake_available() -> bool {
    if Command::new("cmake").arg("--version").output().is_ok() {
        return true;
    }
    assert!(
        std::env::var_os("ACKEE_REQUIRE_CPP").is_none(),
        "cmake is required for the C++ sample"
    );
    eprintln!("skipping the C++ sample: cmake not found");
    false
}

/// 93g's test: a sample copied out builds and runs outside the engine's tree, in Rust and in
/// C++.
#[test]
fn a_sample_copied_out_builds_and_runs_on_its_own() {
    let dir = scratch("copy");
    let user = dir.join("user");
    let games = dir.join("games");
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let run = |args: &[&str]| {
        ackee(args)
            .env("ACKEE_USER_DIR", &user)
            .env(
                "CARGO_TARGET_DIR",
                repo.join("target/ackee-test-modules/cli"),
            )
            .output()
            .expect("ackee runs")
    };

    let mut languages = vec!["rust"];
    if cmake_available() {
        languages.push("cpp");
    }
    let languages_copied = languages.len();
    for language in languages {
        let folder = format!("my_blaster_{language}");
        let copied = run(&[
            "samples",
            "copy",
            "blaster",
            "--lang",
            language,
            "--dir",
            games.to_str().unwrap(),
            "--as",
            &folder,
        ]);
        assert!(copied.status.success(), "{}", text(&copied));
        assert!(
            text(&copied).contains("blaster_assets"),
            "{}",
            text(&copied)
        );
        let project = games.join(&folder).join(format!("blaster_{language}"));
        assert!(project.join("ackee.toml").is_file());
        assert!(
            games
                .join(&folder)
                .join("blaster_assets/level.ron")
                .is_file(),
            "what the project reaches for came with it"
        );
        assert!(
            !project.starts_with(ackee_project::normalize(&repo).unwrap()),
            "outside the engine's tree"
        );

        // It builds against the engine by the path written into it, and plays.
        let played = run(&[
            "run",
            project.to_str().unwrap(),
            "--simulate",
            "--frames",
            "30",
            "--mute",
            "--no-hot-reload",
        ]);
        assert!(
            played.status.success(),
            "the {language} copy builds and runs: {}",
            text(&played)
        );
    }

    // The copies are on the launcher's list.
    let listed = ackee(&["projects", "list", "--json"])
        .env("ACKEE_USER_DIR", &user)
        .output()
        .unwrap();
    assert_eq!(
        json(&listed)["projects"].as_array().unwrap().len(),
        languages_copied,
        "a row for each copy"
    );

    // What is refused: a sample that is not there, a language it is not in, a folder taken.
    assert!(!run(&["samples", "copy", "nothing"]).status.success());
    let graph = run(&[
        "samples",
        "copy",
        "blaster",
        "--lang",
        "graph",
        "--dir",
        games.to_str().unwrap(),
    ]);
    assert!(
        text(&graph).contains("no sample `blaster` in Graph"),
        "{}",
        text(&graph)
    );
    let taken = run(&[
        "samples",
        "copy",
        "blaster",
        "--lang",
        "rust",
        "--dir",
        games.to_str().unwrap(),
        "--as",
        "my_blaster_rust",
    ]);
    assert!(text(&taken).contains("already exists"), "{}", text(&taken));
    let _ = std::fs::remove_dir_all(dir);
}
