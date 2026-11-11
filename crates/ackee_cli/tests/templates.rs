//! `ackee new --template` end to end (Phase 91a): every starter template, in C++, Rust and
//! graphs, generated into a directory of its own outside the engine's tree, packaged, and played
//! headless from its own replay. The three languages must report the same numbers, as the
//! samples the templates are made from do in `samples/parity.toml`.
//!
//! C++ is skipped when CMake is missing, unless `ACKEE_REQUIRE_CPP=1`; the packaged runs are
//! skipped when the player has not been built beside `ackee` (`cargo build -p ackee_player`).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ackee_project::starter::Template;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn scratch(name: &str) -> PathBuf {
    let dir = repo()
        .join("target/ackee-test-scratch/templates")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn real_player() -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_ackee"))
        .with_file_name(format!("ackee_player{}", std::env::consts::EXE_SUFFIX))
}

fn ackee(args: &[&str], cwd: &Path) -> Output {
    let player = real_player();
    let player = if player.is_file() {
        player
    } else {
        PathBuf::from(env!("CARGO_BIN_EXE_ackee"))
    };
    Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(args)
        .current_dir(cwd)
        // One target directory for every generated Rust project, so the SDK builds once.
        .env(
            "CARGO_TARGET_DIR",
            repo().join("target/ackee-test-modules/templates"),
        )
        .env("ACKEE_PLAYER", &player)
        .output()
        .expect("ackee runs")
}

fn cmake_available() -> bool {
    if Command::new("cmake").arg("--version").output().is_ok() {
        return true;
    }
    assert!(
        std::env::var_os("ACKEE_REQUIRE_CPP").is_none(),
        "cmake is required for the C++ templates"
    );
    eprintln!("skipping the C++ template: cmake not found");
    false
}

/// Makes `template` in each language, checks what was made, packages it and plays its replay
/// for `frames` frames; returns each language's report.
fn make_package_and_play(template: Template, frames: u32) -> Vec<(String, String)> {
    let dir = scratch(template.name());
    let mut reports = Vec::new();
    for lang in ["rust", "cpp", "graph"] {
        if lang == "cpp" && !cmake_available() {
            continue;
        }
        let name = format!("my_{}_{lang}", template.name());
        let out = ackee(
            &["new", &name, "--template", template.name(), "--lang", lang],
            &dir,
        );
        assert!(out.status.success(), "{}", text(&out));
        assert!(
            text(&out).contains(template.book_page()),
            "points at the book: {}",
            text(&out)
        );

        // What a new project holds: its own manifest, the starter pack and this template's
        // level, and none of the other templates' levels.
        let project = dir.join(&name);
        let manifest = std::fs::read_to_string(project.join("ackee.toml")).unwrap();
        let parsed = ackee_project::Manifest::parse(&manifest).unwrap();
        assert_eq!(parsed.project.name, name);
        assert!(parsed.project.dlss_project_id.is_some(), "{manifest}");
        assert_eq!(parsed.window.title.as_deref(), Some(name.as_str()));
        assert_eq!(
            parsed.game.as_ref().unwrap().scene,
            format!("assets/{}", template.scene())
        );
        assert!(!manifest.contains("starter_assets"), "{manifest}");
        for file in [
            "assets/LICENSES.md".to_owned(),
            "assets/pack.ron".to_owned(),
            "assets/models/mannequin.glb".to_owned(),
            format!("assets/{}", template.scene()),
            format!("assets/{}", template.replay()),
            ".gitignore".to_owned(),
            ".mcp.json".to_owned(),
        ] {
            assert!(project.join(&file).is_file(), "{name}: missing {file}");
        }
        for other in Template::ALL.into_iter().filter(|t| *t != template) {
            assert!(
                !project.join("assets").join(other.scene()).exists(),
                "{name} carries {}",
                other.scene()
            );
            assert!(!project.join("assets").join(other.name()).exists());
        }
        match lang {
            "rust" => {
                let cargo = std::fs::read_to_string(project.join("Cargo.toml")).unwrap();
                assert!(cargo.contains(&format!("name = \"{name}\"")), "{cargo}");
                assert!(cargo.contains("[workspace]"), "{cargo}");
                let lib = std::fs::read_to_string(project.join("src/lib.rs")).unwrap();
                // The module takes the project's name.
                assert!(lib.contains(&format!("\"{name}\"")), "{lib}");
                assert!(!lib.contains(&template.sample(ackee_project::Language::Rust)));
            }
            "cpp" => {
                let cmake = std::fs::read_to_string(project.join("CMakeLists.txt")).unwrap();
                assert!(
                    cmake.contains(&format!("ackee_add_module({name}")),
                    "{cmake}"
                );
                assert!(!cmake.contains("../../sdk"), "{cmake}");
            }
            _ => assert!(project.join("graphs").is_dir()),
        }

        // Packaged, it plays its own replay headless.
        let dist = dir.join(format!("dist_{lang}"));
        let out = ackee(&["package", &name, "--out", dist.to_str().unwrap()], &dir);
        assert!(out.status.success(), "{name}: {}", text(&out));
        if !real_player().is_file() {
            eprintln!("skipping the packaged run of {name}: build ackee_player to include it");
            continue;
        }
        let exe = dist.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        let report = dir.join(format!("{name}.json"));
        let run = Command::new(&exe)
            .args(["--simulate", "--frames", &frames.to_string(), "--replay"])
            .arg(project.join("assets").join(template.replay()))
            .arg("--report")
            .arg(&report)
            .arg("--save-dir")
            .arg(dir.join(format!("saves_{lang}")))
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(run.status.success(), "{name}: {}", text(&run));
        assert!(
            !text(&run).contains("graph error"),
            "{name}: {}",
            text(&run)
        );
        reports.push((name, std::fs::read_to_string(report).unwrap()));
    }
    if let [(first, first_report), others @ ..] = reports.as_slice() {
        for (other, report) in others {
            assert_eq!(first_report, report, "{first} and {other} differ");
        }
    }
    reports
}

fn global(report: &str, name: &str) -> f64 {
    let report: serde_json::Value = serde_json::from_str(report).unwrap();
    report["globals"][name]
        .as_f64()
        .unwrap_or_else(|| panic!("no global {name}: {report}"))
}

#[test]
fn the_shooter_template_shoots_targets_down_in_every_language() {
    let reports = make_package_and_play(Template::Fps, 600);
    if let Some((_, report)) = reports.first() {
        assert!(global(report, "hits") >= 9.0, "{report}");
        assert!(global(report, "targets_down") >= 3.0, "{report}");
        assert!(global(report, "reloads") >= 1.0, "{report}");
    }
}

#[test]
fn the_third_person_template_fights_and_collects_in_every_language() {
    let reports = make_package_and_play(Template::ThirdPerson, 600);
    if let Some((_, report)) = reports.first() {
        assert!(global(report, "gems") >= 1.0, "{report}");
        assert!(global(report, "kills") >= 1.0, "{report}");
        assert!(global(report, "dodges") >= 1.0, "{report}");
    }
}

#[test]
fn the_top_down_template_clears_waves_in_every_language() {
    let reports = make_package_and_play(Template::TopDown, 900);
    if let Some((_, report)) = reports.first() {
        assert!(global(report, "wave") >= 2.0, "{report}");
        assert!(global(report, "kills") >= 4.0, "{report}");
    }
}

#[test]
fn the_survival_template_keeps_the_fire_through_the_night_in_every_language() {
    let reports = make_package_and_play(Template::Survival, 1200);
    if let Some((_, report)) = reports.first() {
        assert!(global(report, "logs") >= 3.0, "{report}");
        assert!(global(report, "night") >= 1.0, "{report}");
        assert_eq!(global(report, "fire_out"), 0.0, "{report}");
    }
}

#[test]
fn new_rejects_an_unknown_template_and_lists_the_real_ones() {
    let dir = scratch("unknown");
    let out = ackee(&["new", "racer", "--template", "racing"], &dir);
    assert!(!out.status.success());
    assert!(
        text(&out).contains("unknown template `racing`") && text(&out).contains("`top_down`"),
        "{}",
        text(&out)
    );
    let out = ackee(&["new", "--templates"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    for template in Template::ALL {
        assert!(text(&out).contains(template.title()), "{}", text(&out));
    }
}
