//! `ackee new` / `ackee build` end to end.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn ackee(args: &[&str], cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(args)
        .current_dir(cwd)
        // Share one target dir across generated Rust projects to avoid recompiling the SDK.
        .env(
            "CARGO_TARGET_DIR",
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ackee-test-modules/cli"),
        )
        .output()
        .expect("ackee runs")
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn render_needs_somewhere_to_put_the_frames() {
    let dir = scratch("render_args");
    // The one argument `ackee render` cannot guess: a capture that wrote its frames somewhere
    // chosen for you would be a capture nobody could find.
    let output = ackee(&["render"], &dir);
    assert!(!output.status.success());
    assert!(
        text(&output).contains("--out"),
        "and it says so: {}",
        text(&output)
    );
    // It is in the usage text, where someone looking for it would look.
    let usage = ackee(&["--help"], &dir);
    assert!(usage.status.success());
    let usage = text(&usage);
    assert!(usage.contains("ackee render"), "{usage}");
    assert!(usage.contains("--samples"), "{usage}");
}

/// `ackee render --sequence` (Phase 42c): the player plays the sequence from the first fixed
/// tick and keeps a frame a tick until the frame that shows its last key, so a lamp the
/// sequence brings up from dark is darker in the first frame than in the last.
#[test]
fn render_plays_a_sequence_to_its_end() {
    let dir = scratch("render_sequence");
    let real_player = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .with_file_name(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    if !real_player.is_file() {
        assert!(
            std::env::var_os("ACKEE_REQUIRE_GPU").is_none(),
            "ackee render needs ackee_player beside ackee: `cargo build -p ackee_player`"
        );
        eprintln!("skipping: build ackee_player to render");
        return;
    }
    let out = ackee(&["new", "lit", "--lang", "graph"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("lit");
    std::fs::write(
        project.join("level.ron"),
        r#"(entities: [
    (name: Some("Camera"), transform: (translation: (0.0, 1.5, 4.0), look_at: Some((0.0, 0.0, 0.0))),
     camera: Some((fov_degrees: 60.0, clear_color: (0.0, 0.0, 0.0, 1.0)))),
    (name: Some("Floor"), mesh: Some(Plane(uv_repeat: 1.0)), transform: (scale: (8.0, 1.0, 8.0))),
    (name: Some("Lamp"), transform: (translation: (0.0, 1.0, 0.5)),
     point_light: Some((intensity: 0.0, range: 12.0))),
])"#,
    )
    .unwrap();
    std::fs::create_dir_all(project.join("cutscenes")).unwrap();
    std::fs::write(
        project.join("cutscenes/up.sequence.ron"),
        r#"(properties: [
    (target: "Lamp", component: "PointLight", field: "intensity", keys: [
        (time: 0.0, value: 0.0), (time: 0.25, value: 40.0),
    ]),
])"#,
    )
    .unwrap();
    let manifest = std::fs::read_to_string(project.join("ackee.toml")).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        format!("{manifest}\n[game]\nscene = \"level.ron\"\n"),
    )
    .unwrap();
    let frames = dir.join("frames");
    let out = Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(["render", "lit", "--out"])
        .arg(&frames)
        .args(["--sequence", "cutscenes/up.sequence.ron", "--size", "64x48"])
        .current_dir(&dir)
        .env("ACKEE_PLAYER", &real_player)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    // A quarter of a second at 60 a second, and the frame that shows the last key.
    let mut written: Vec<String> = std::fs::read_dir(&frames)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    written.sort();
    assert_eq!(written.len(), 16, "{written:?}");
    let brightness = |name: &str| {
        let image = ackee_engine::asset::load_image(frames.join(name)).unwrap();
        image.rgba8.iter().map(|&v| u64::from(v)).sum::<u64>()
    };
    let (first, last) = (brightness(&written[0]), brightness(&written[15]));
    assert!(
        last > first,
        "the lamp came up over the sequence: {first} then {last}"
    );
}

/// A cutscene for the movie render (Phase 81c): a dolly on a rail looking at the floor's centre,
/// two shots, a lamp coming up and a fade in.
fn movie_project(dir: &Path) -> PathBuf {
    let out = ackee(&["new", "film", "--lang", "graph"], dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("film");
    std::fs::write(
        project.join("level.ron"),
        r#"(entities: [
    (name: Some("Dolly"), transform: (translation: (0.0, 1.5, 4.0)),
     camera: Some((fov_degrees: 50.0, clear_color: (0.02, 0.02, 0.03, 1.0))),
     cine_camera: Some((
        rail: Some((points: [(-3.0, 1.5, 4.0), (0.0, 1.8, 4.5), (3.0, 1.5, 4.0)])),
        look_at: Some((target: "Floor")),
     ))),
    (name: Some("Wide"), transform: (translation: (0.0, 6.0, 6.0), look_at: Some((0.0, 0.0, 0.0))),
     camera: Some((fov_degrees: 70.0))),
    (name: Some("Floor"), mesh: Some(Plane(uv_repeat: 1.0)), transform: (scale: (8.0, 1.0, 8.0))),
    (name: Some("Box"), mesh: Some(Cube), transform: (translation: (1.5, 0.5, 0.0))),
    (name: Some("Lamp"), transform: (translation: (0.0, 2.0, 0.5)),
     point_light: Some((intensity: 0.0, range: 12.0))),
])"#,
    )
    .unwrap();
    std::fs::create_dir_all(project.join("cutscenes")).unwrap();
    std::fs::write(
        project.join("cutscenes/reveal.sequence.ron"),
        r#"(
    shots: [
        (name: "Dolly", start: 0.0, end: 0.1, camera: "Dolly"),
        (name: "Wide", start: 0.1, end: 0.2, camera: "Wide"),
    ],
    curves: [(target: "Dolly", component: "CineCamera", field: "rail_position",
        curve: [(time: 0.0, value: 0.0, mode: Linear), (time: 0.2, value: 1.0, mode: Linear)])],
    properties: [(target: "Lamp", component: "PointLight", field: "intensity", keys: [
        (time: 0.0, value: 0.0), (time: 0.2, value: 40.0),
    ])],
    fades: [(time: 0.0, to: 1.0), (time: 0.0, seconds: 0.1, to: 0.0)],
)"#,
    )
    .unwrap();
    let manifest = std::fs::read_to_string(project.join("ackee.toml")).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        format!("{manifest}\n[game]\nscene = \"level.ron\"\n"),
    )
    .unwrap();
    project
}

/// Every file a render wrote, by name, with its bytes.
fn rendered(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect();
    files.sort();
    files
}

#[test]
fn a_movie_render_is_the_same_bytes_twice_in_either_pipeline() {
    let dir = scratch("render_movie");
    let real_player = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .with_file_name(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    if !real_player.is_file() {
        assert!(
            std::env::var_os("ACKEE_REQUIRE_GPU").is_none(),
            "ackee render needs ackee_player beside ackee: `cargo build -p ackee_player`"
        );
        eprintln!("skipping: build ackee_player to render");
        return;
    }
    movie_project(&dir);
    let render = |out: &str, pipeline: &str, extra: &[&str]| {
        let frames = dir.join(out);
        let started = std::time::Instant::now();
        let output = Command::new(env!("CARGO_BIN_EXE_ackee"))
            .args(["render", "film", "--out"])
            .arg(&frames)
            .args([
                "--sequence",
                "cutscenes/reveal.sequence.ron",
                "--size",
                "96x64",
            ])
            .args(["--samples", "2", "--passes", "all", "--burn-in"])
            .args(extra)
            .current_dir(&dir)
            .env("ACKEE_PLAYER", &real_player)
            .env("ACKEE_RENDER_PIPELINE", pipeline)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
        eprintln!(
            "{out} ({pipeline}): {:.2} s\n{}",
            started.elapsed().as_secs_f64(),
            text(&output)
        );
        rendered(&frames)
    };
    for pipeline in ["forward", "deferred"] {
        let first = render(&format!("{pipeline}_a"), pipeline, &["--exr", "half"]);
        let second = render(&format!("{pipeline}_b"), pipeline, &["--exr", "half"]);
        // 0.2 s at 60 a second and the frame showing the last key: 13 PNGs, 13 EXRs and the
        // object ids' names.
        let names: Vec<&str> = first.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names.len(), 27, "{names:?}");
        assert!(names.contains(&"object_ids.json"));
        // The same bytes, file for file.
        assert_eq!(first.len(), second.len());
        for ((name, a), (other, b)) in first.iter().zip(&second) {
            assert_eq!(name, other);
            assert!(a == b, "{pipeline}: {name} differs between two renders");
        }
        // The passes are there and say what the scene is.
        let exr = dir.join(format!("{pipeline}_a")).join("frame_00012.exr");
        let image = exr::prelude::read_all_flat_layers_from_file(&exr).unwrap();
        let layer = &image.layer_data[0];
        let channel = |name: &str| {
            layer
                .channel_data
                .list
                .iter()
                .find(|c| c.name.to_string() == name)
                .unwrap_or_else(|| panic!("{pipeline}: no `{name}` channel"))
        };
        let (w, h) = (layer.size.0, layer.size.1);
        let centre = (h / 2) * w + w / 2;
        // The wide shot looks down at the floor's centre from 6 m up and 6 m back.
        let z = channel("Z")
            .sample_data
            .value_by_flat_index(centre)
            .to_f32();
        assert!(z > 5.0 && z < 12.0, "{pipeline}: Z {z}");
        let up = channel("normal.Y")
            .sample_data
            .value_by_flat_index(centre)
            .to_f32();
        assert!(up > 0.9, "{pipeline}: the floor faces up, {up}");
        let names: serde_json::Value = serde_json::from_slice(
            &first
                .iter()
                .find(|(n, _)| n == "object_ids.json")
                .unwrap()
                .1,
        )
        .unwrap();
        let named: Vec<&str> = names
            .as_object()
            .unwrap()
            .values()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(named.contains(&"Floor"), "{pipeline}: {named:?}");
        let id = match &channel("id").sample_data {
            exr::prelude::FlatSamples::U32(ids) => ids[centre],
            other => panic!("{pipeline}: ids are {other:?}"),
        };
        assert_eq!(
            names[id.to_string()].as_str(),
            Some("Floor"),
            "{pipeline}: the centre pixel's id"
        );
    }
    // Full float, and one shot alone: the frames showing 0.1 s up to 0.2 s, frame i showing
    // the sequence at (i + 1) / 60 s.
    let wide = render("wide", "forward", &["--exr", "float", "--shot", "Wide"]);
    let pngs: Vec<&str> = wide
        .iter()
        .map(|(n, _)| n.as_str())
        .filter(|n| n.ends_with(".png"))
        .collect();
    assert_eq!(pngs.first(), Some(&"frame_00005.png"), "{pngs:?}");
    assert_eq!(pngs.last(), Some(&"frame_00010.png"), "{pngs:?}");
    let image =
        exr::prelude::read_all_flat_layers_from_file(dir.join("wide").join("frame_00005.exr"))
            .unwrap();
    let red = image.layer_data[0]
        .channel_data
        .list
        .iter()
        .find(|c| c.name.to_string() == "R")
        .unwrap();
    assert!(matches!(red.sample_data, exr::prelude::FlatSamples::F32(_)));
}

/// The module `ackee_test_runs_tests_in_processes_of_their_own` tests: two tests that save into
/// a slot of the same name and read their own marker back, and one that fails with a message
/// full of what JSON has to escape.
const TESTED_LIB: &str = r#"use ackee::prelude::*;

fn save_and_check(ctx: &mut Context<'_>, ticks: u32, marker: f64) {
    match ticks {
        1 => {
            ctx.set_global("marker", marker);
            ctx.save_game("shared");
        }
        12 => {
            let found = ctx.save_peek("shared", "marker");
            ctx.check(found == Some(marker), &format!("found {found:?}, not {marker}"));
            ctx.test_pass();
        }
        _ => {}
    }
}

#[ackee::test(scene = "level.ron", frames = 20)]
#[derive(Component, Debug, Default)]
pub struct SavesFirst {
    ticks: u32,
}

impl Behaviour for SavesFirst {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        self.ticks += 1;
        save_and_check(ctx, self.ticks, 1.0);
    }
}

#[ackee::test(scene = "level.ron", frames = 20)]
#[derive(Component, Debug, Default)]
pub struct SavesSecond {
    ticks: u32,
}

impl Behaviour for SavesSecond {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        self.ticks += 1;
        save_and_check(ctx, self.ticks, 2.0);
    }
}

#[ackee::test(scene = "level.ron", frames = 10)]
#[derive(Component, Debug, Default)]
pub struct FailsAwkwardly {
    ticks: u32,
}

impl Behaviour for FailsAwkwardly {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        self.ticks += 1;
        if self.ticks == 3 {
            ctx.test_fail("the door is \"shut\" \\ \u{1b}[31mred\u{1b}[0m caf\u{e9}");
        }
    }
}

ackee::module!("tested", [SavesFirst, SavesSecond, FailsAwkwardly]);
"#;

/// `ackee test` end to end (Phase 44d): the parent builds the module, starts a process for
/// each test, two at a time, and reads each one's result line back; the two tests that save
/// into a slot of the same name each find their own, in a save directory of their own; a
/// failing test's message comes back whole; and `--filter` runs only the tests it names.
#[test]
fn ackee_test_runs_tests_in_processes_of_their_own() {
    let dir = scratch("ackee_test");
    let out = ackee(&["new", "tested", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("tested");
    std::fs::write(project.join("src/lib.rs"), TESTED_LIB).unwrap();
    std::fs::write(
        project.join("level.ron"),
        r#"(entities: [(name: Some("Camera"), camera: Some(()))])"#,
    )
    .unwrap();
    let manifest = std::fs::read_to_string(project.join("ackee.toml")).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        format!("{manifest}\n[game]\nscene = \"level.ron\"\n"),
    )
    .unwrap();

    let out = ackee(&["test", "tested", "--jobs", "2"], &dir);
    let all = text(&out);
    assert!(!out.status.success(), "one test fails: {all}");
    assert!(all.contains("2 passed, 1 failed"), "{all}");
    for name in ["saves_first", "saves_second"] {
        assert!(
            all.lines()
                .any(|l| l.starts_with("ok ") && l.contains(name)),
            "{name}: {all}"
        );
    }
    assert!(
        all.contains("fails_awkwardly")
            && all.contains("the door is \"shut\" \\ \u{1b}[31mred\u{1b}[0m caf\u{e9}"),
        "the message came back whole through the result line: {all}"
    );
    // One run directory, a save directory a test, and each of the two saved there.
    let runs: Vec<_> = std::fs::read_dir(project.join("target/ackee-test"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(runs.len(), 1, "{runs:?}");
    for name in ["saves_first", "saves_second"] {
        let saves = runs[0].join(name);
        let files: Vec<_> = std::fs::read_dir(&saves)
            .unwrap_or_else(|e| panic!("{}: {e}", saves.display()))
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            files.iter().any(|f| f.contains("shared")),
            "{name} saved in its own directory: {files:?}"
        );
    }

    // A filter runs only what it names.
    let out = ackee(&["test", "tested", "--filter", "saves_"], &dir);
    let all = text(&out);
    assert!(out.status.success(), "{all}");
    assert!(all.contains("2 passed, 0 failed"), "{all}");
    assert!(!all.contains("fails_awkwardly"), "{all}");

    // And through MCP's `test.game`, with a filter each way.
    mcp_test_game(&project);
}

/// `test.game` over `ackee mcp`'s stdio on the project above: a filter naming one passing test
/// runs it alone, and one naming the failing test brings back its frame and message.
fn mcp_test_game(project: &Path) {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;

    let mut child = Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(["mcp", project.to_str().unwrap()])
        .env(
            "CARGO_TARGET_DIR",
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ackee-test-modules/cli"),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("ackee mcp starts");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let mut answer = |stdin: &mut std::process::ChildStdin, line: &str| {
        writeln!(stdin, "{line}").expect("the server is reading");
        stdin.flush().expect("the server is reading");
        loop {
            let mut reply = String::new();
            stdout.read_line(&mut reply).expect("the server answers");
            if reply.contains("\"id\"") {
                return reply;
            }
            assert!(!reply.is_empty(), "the server stopped");
        }
    };
    answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{}}}"#,
    );
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
    )
    .unwrap();
    let one = answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"test.game","arguments":{"filter":"saves_second"}}}"#,
    );
    assert!(one.contains(r#""ok":true"#), "{one}");
    assert!(one.contains(r#""passed":1"#), "only the one named: {one}");
    assert!(one.contains(r#""failed":0"#), "{one}");
    let failing = answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"test.game","arguments":{"filter":"awkward"}}}"#,
    );
    assert!(failing.contains(r#""ok":false"#), "{failing}");
    assert!(failing.contains(r#""passed":0"#), "{failing}");
    assert!(failing.contains(r#""failed":1"#), "{failing}");
    assert!(
        failing.contains(r#""test":"fails_awkwardly""#) && failing.contains(r#""frame":"#),
        "{failing}"
    );
    drop(stdin);
    let status = child.wait().expect("ackee mcp stops");
    assert!(status.success());
}

#[test]
fn rejects_invalid_names_and_languages() {
    let dir = scratch("invalid");
    let out = ackee(&["new", "my-game", "--lang", "rust"], &dir);
    assert!(!out.status.success());
    assert!(text(&out).contains("letters, digits"), "{}", text(&out));
    let out = ackee(&["new", "game", "--lang", "cobol"], &dir);
    assert!(!out.status.success() && text(&out).contains("unknown language"));
}

#[test]
fn build_rejects_rust_edition_2021_before_compiling() {
    let dir = scratch("edition");
    let out = ackee(&["new", "old_edition", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let manifest = dir.join("old_edition/Cargo.toml");
    let cargo_toml = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace("edition = \"2024\"", "edition = \"2021\"");
    std::fs::write(&manifest, cargo_toml).unwrap();

    let out = ackee(&["build", "old_edition"], &dir);
    assert!(!out.status.success(), "edition 2021 must be rejected");
    let message = text(&out);
    assert!(message.contains("uses Rust edition 2021"), "{message}");
    assert!(
        message.contains("require edition 2024 or newer"),
        "{message}"
    );
    assert!(
        !message.contains("Compiling"),
        "rejected before compiling anything:\n{message}"
    );
}

#[test]
fn new_rust_project_builds_a_module() {
    let dir = scratch("rust");
    let out = ackee(&["new", "hello_rust", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    for file in [
        "ackee.toml",
        "Cargo.toml",
        "src/lib.rs",
        ".gitignore",
        ".mcp.json",
    ] {
        assert!(
            dir.join("hello_rust").join(file).is_file(),
            "missing {file}"
        );
    }
    let out = ackee(&["build", "hello_rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let built = stdout
        .lines()
        .find_map(|l| l.strip_prefix("built "))
        .expect("prints the module path");
    assert!(Path::new(built.trim()).is_file(), "{built}");
    assert!(built.contains("hello_rust"));

    // The launch configurations `ackee new` wrote load the module `ackee build` made, with
    // the editor and player beside `ackee` (Phase 47f).
    let launch = std::fs::read_to_string(dir.join("hello_rust/.vscode/launch.json")).unwrap();
    let launch: serde_json::Value = serde_json::from_str(&launch).unwrap();
    let configs = launch["configurations"].as_array().unwrap();
    let module = configs[0]["args"]
        .as_array()
        .unwrap()
        .windows(2)
        .find(|w| w[0] == "--module")
        .map(|w| w[1].as_str().unwrap().replace("${workspaceFolder}", ""))
        .expect("the editor loads the module");
    // The very file `ackee build` made, though CARGO_TARGET_DIR puts it outside the project.
    let module = if Path::new(&module).is_absolute() {
        PathBuf::from(&module)
    } else {
        dir.join("hello_rust").join(module.trim_start_matches('/'))
    };
    assert_eq!(
        ackee_project::normalize(&module).unwrap(),
        ackee_project::normalize(Path::new(built.trim())).unwrap(),
        "{}",
        module.display()
    );
    let exe = std::env::consts::EXE_SUFFIX;
    let program = configs[1]["program"].as_str().unwrap();
    assert!(
        program.ends_with(&format!("/ackee_player{exe}")),
        "{program}"
    );
    for file in [".vscode/tasks.json", ".vs/launch.vs.json"] {
        let text = std::fs::read_to_string(dir.join("hello_rust").join(file)).unwrap();
        serde_json::from_str::<serde_json::Value>(&text).expect(file);
    }
}

/// `ackee new` gives every project its own DLSS project id, so no two games share one with
/// NVIDIA's driver.
#[test]
fn new_projects_get_their_own_dlss_project_id() {
    let dir = scratch("dlss_id");
    let ids: Vec<String> = ["first", "second"]
        .into_iter()
        .map(|name| {
            let out = ackee(&["new", name, "--lang", "graph"], &dir);
            assert!(out.status.success(), "{}", text(&out));
            let text = std::fs::read_to_string(dir.join(name).join("ackee.toml")).unwrap();
            let manifest = ackee_project::Manifest::parse(&text).unwrap();
            manifest
                .project
                .dlss_project_id
                .expect("`ackee new` writes a dlss_project_id")
        })
        .collect();
    assert!(ackee_project::is_dlss_project_id(&ids[0]), "{}", ids[0]);
    assert_ne!(ids[0], ids[1]);
}

#[test]
fn new_graph_project_checks_packages_and_runs_its_graphs() {
    let dir = scratch("graph");
    let out = ackee(&["new", "hello_graph", "--lang", "graph"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("hello_graph");
    for file in [
        "ackee.toml",
        "graphs/Rotator.graph.ron",
        ".gitignore",
        ".mcp.json",
    ] {
        assert!(project.join(file).is_file(), "missing {file}");
    }

    // Building a graph project compiles its graphs.
    let out = ackee(&["build", "hello_graph"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("checked 1 graph module"),
        "{}",
        text(&out)
    );
    let graph = project.join("graphs/Rotator.graph.ron");
    let good = std::fs::read_to_string(&graph).unwrap();
    std::fs::write(
        &graph,
        good.replace("to: (4, \"rotation\")", "to: (4, \"nope\")"),
    )
    .unwrap();
    let out = ackee(&["build", "hello_graph"], &dir);
    assert!(!out.status.success());
    assert!(
        text(&out).contains("Rotator.graph.ron") && text(&out).contains("nope"),
        "{}",
        text(&out)
    );
    std::fs::write(&graph, good).unwrap();

    // A scene-based graph game packages without a module library.
    std::fs::write(
        project.join("level.ron"),
        "(entities: [(name: Some(\"Spinner\"), components: [(type: \"Rotator\")])])",
    )
    .unwrap();
    let manifest = std::fs::read_to_string(project.join("ackee.toml")).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        format!(
            "{manifest}
[game]
scene = \"level.ron\"
"
        ),
    )
    .unwrap();
    let real_player = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .with_file_name(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    let player = if real_player.is_file() {
        real_player.clone()
    } else {
        PathBuf::from(env!("CARGO_BIN_EXE_ackee"))
    };
    let package = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ackee"))
            .args(["package", "hello_graph", "--out", "dist"])
            .args(extra)
            .current_dir(&dir)
            .env("ACKEE_PLAYER", &player)
            .output()
            .unwrap()
    };
    let out = package(&["--static"]);
    assert!(!out.status.success());
    assert!(text(&out).contains("without --static"), "{}", text(&out));
    let out = package(&[]);
    assert!(out.status.success(), "{}", text(&out));
    let dist = dir.join("dist");
    assert!(dist.join("graphs/hello_graph/Rotator.graph.ron").is_file());
    let config = std::fs::read_to_string(dist.join("game.toml")).unwrap();
    assert!(config.contains("modules = []"), "{config}");
    // Every package carries the licences of what it contains that is not Ackee's.
    let notices = std::fs::read_to_string(dist.join("THIRD-PARTY-NOTICES.txt")).unwrap();
    assert!(
        notices.contains("AMD FidelityFX SDK") && notices.contains("Rust crates"),
        "{notices}"
    );

    if !real_player.is_file() {
        eprintln!("skipping the packaged run: build ackee_player to include it");
        return;
    }
    let exe = dist.join(format!("hello_graph{}", std::env::consts::EXE_SUFFIX));
    let run = Command::new(&exe)
        .args(["--simulate", "--frames", "5", "--save-dir"])
        .arg(dir.join("saves"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", text(&run));
    assert!(
        text(&run).contains("loaded hello_graph (Graph") && text(&run).contains("Rotator started"),
        "{}",
        text(&run)
    );
}

#[test]
fn new_cpp_project_builds_a_module() {
    if Command::new("cmake").arg("--version").output().is_err() {
        assert!(
            std::env::var_os("ACKEE_REQUIRE_CPP").is_none(),
            "cmake is required"
        );
        eprintln!("skipping: cmake not found");
        return;
    }
    let dir = scratch("cpp");
    let out = ackee(&["new", "hello_cpp"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    assert!(dir.join("hello_cpp/CMakeLists.txt").is_file());
    assert!(dir.join("hello_cpp/.mcp.json").is_file());
    let out = ackee(&["build", "hello_cpp"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let module = dir
        .join("hello_cpp/build/bin")
        .join(format!("hello_cpp{}", std::env::consts::DLL_SUFFIX));
    assert!(module.is_file(), "missing {}", module.display());

    // The launch configurations `ackee new` wrote for C++ parse, debug with the platform's
    // native debugger, build first, and load the module `ackee build` made (Phase 47f).
    let project = dir.join("hello_cpp");
    let launch = std::fs::read_to_string(project.join(".vscode/launch.json")).unwrap();
    let launch: serde_json::Value = serde_json::from_str(&launch).unwrap();
    let configs = launch["configurations"].as_array().unwrap();
    assert_eq!(configs.len(), 2);
    let exe = std::env::consts::EXE_SUFFIX;
    for (config, program) in configs.iter().zip(["ackee_editor", "ackee_player"]) {
        let path = config["program"].as_str().unwrap();
        assert!(path.ends_with(&format!("/{program}{exe}")), "{path}");
        let debugger = if cfg!(windows) { "cppvsdbg" } else { "cppdbg" };
        assert_eq!(config["type"], debugger);
        assert_eq!(config["preLaunchTask"], "ackee: build");
        let loaded = config["args"]
            .as_array()
            .unwrap()
            .windows(2)
            .find(|w| w[0] == "--module")
            .map(|w| w[1].as_str().unwrap().replace("${workspaceFolder}/", ""))
            .expect("loads the module");
        assert_eq!(
            ackee_project::normalize(&project.join(loaded)).unwrap(),
            ackee_project::normalize(&module).unwrap()
        );
    }
    let tasks = std::fs::read_to_string(project.join(".vscode/tasks.json")).unwrap();
    let tasks: serde_json::Value = serde_json::from_str(&tasks).unwrap();
    assert_eq!(tasks["tasks"][0]["args"][0], "build");
    let vs = std::fs::read_to_string(project.join(".vs/launch.vs.json")).unwrap();
    let vs: serde_json::Value = serde_json::from_str(&vs).unwrap();
    let vs_configs = vs["configurations"].as_array().unwrap();
    assert!(
        vs_configs[1]["project"]
            .as_str()
            .unwrap()
            .ends_with(&format!("/ackee_player{exe}"))
    );

    // Creating over an existing project is refused.
    let out = ackee(&["new", "hello_cpp"], &dir);
    assert!(!out.status.success() && text(&out).contains("already exists"));
}

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn cook_packs_a_games_assets() {
    let dir = scratch("cook");
    let pack_path = dir.join("blaster.ackpak");
    let out = ackee(
        &[
            "cook",
            "samples/blaster_rust",
            "--out",
            pack_path.to_str().unwrap(),
        ],
        &repo(),
    );
    assert!(out.status.success(), "{}", text(&out));
    // Blaster's Blender sheets (Phase 71): the ship, the asteroids, the pickup and their normal
    // maps, the icon, the laser, the explosion, the smoke and the nebula.
    assert!(
        text(&out).contains("11 textures, 4 sounds"),
        "{}",
        text(&out)
    );
    let pack = ackee_engine::vfs::Pack::open(&pack_path).unwrap();
    for name in [
        "level.ron",
        "input.ron",
        "prefabs/laser.ron",
        "textures/ship.png",
        "sounds/laser.wav",
    ] {
        assert!(pack.contains(name), "missing {name}");
    }
    assert!(!pack.entries().any(|e| e.name.starts_with("saves/")));

    // Only scene-based games can be cooked.
    let out = ackee(&["new", "no_scene", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let out = ackee(&["cook", "no_scene"], &dir);
    assert!(!out.status.success());
    assert!(text(&out).contains("no [game] scene"), "{}", text(&out));
}

#[test]
fn bake_fills_light_probe_volumes() {
    let dir = scratch("bake");
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (directional_light: Some((intensity: 2.0)), transform: (rotation: (-50.0, 0.0, 0.0))),
    (mesh: Some(Plane(uv_repeat: 1.0)), transform: (scale: (20.0, 1.0, 20.0))),
    (name: Some("Yard"), transform: (translation: (0.0, 1.5, 0.0)), light_probes: Some((size: (8.0, 2.0, 8.0), spacing: 4.0, samples: 32, file: "baked/yard.probes"))),
])"#,
    )
    .unwrap();
    let out = ackee(&["bake", ".", "--scene", "level.ron"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("baked Yard: 3x2x3 probes"),
        "{}",
        text(&out)
    );
    let volume = ackee_engine::asset::load_light_probes(dir.join("baked/yard.probes")).unwrap();
    assert_eq!(volume.counts, [3, 2, 3]);
    assert!(
        volume
            .probes
            .iter()
            .all(|p| p.irradiance([0.0, -1.0, 0.0].into()).x > 0.0),
        "the sunlit floor lights the probes from below"
    );
    // Baking again writes the same bytes.
    let first = std::fs::read(dir.join("baked/yard.probes")).unwrap();
    let out = ackee(&["bake", ".", "--scene", "level.ron"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(std::fs::read(dir.join("baked/yard.probes")).unwrap(), first);

    std::fs::write(dir.join("empty.ron"), "(entities: [])").unwrap();
    let out = ackee(&["bake", ".", "--scene", "empty.ron"], &dir);
    assert!(!out.status.success());
    assert!(
        text(&out).contains("no light probe volumes"),
        "{}",
        text(&out)
    );
}

/// A packaged game carries the D3D12 shader compiler when this installation has one, because
/// without it a card that can trace rays reports that it cannot, and the game quietly ships
/// with screen-space reflections instead. Both libraries or neither: `dxcompiler.dll` compiles
/// the shader and `dxil.dll` signs it, and D3D12 refuses an unsigned shader anywhere Developer
/// Mode is off — which is every machine a game ships to.
#[test]
#[cfg(windows)]
fn packages_carry_the_d3d12_shader_compiler() {
    let dir = scratch("package-dxc");
    let out_dir = dir.join("blaster");
    let dxc_dir = dir.join("dxc");
    std::fs::create_dir_all(&dxc_dir).unwrap();

    let bin_dir = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .parent()
        .unwrap()
        .to_owned();
    let real_player = bin_dir.join(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    let player = if real_player.is_file() {
        real_player
    } else {
        PathBuf::from(env!("CARGO_BIN_EXE_ackee"))
    };
    let package = || {
        Command::new(env!("CARGO_BIN_EXE_ackee"))
            .args([
                "package",
                "samples/blaster_rust",
                "--out",
                out_dir.to_str().unwrap(),
            ])
            .current_dir(repo())
            .env(
                "CARGO_TARGET_DIR",
                repo().join("target/ackee-test-modules/cli-dxc"),
            )
            .env("ACKEE_PLAYER", &player)
            .env("ACKEE_DXC_DIR", &dxc_dir)
            .output()
            .unwrap()
    };

    // An installation without them packages a game without them, and says nothing is wrong:
    // the game runs, and its reflections take the screen-space path on D3D12.
    let out = package();
    assert!(out.status.success(), "{}", text(&out));
    for file in ["dxcompiler.dll", "dxil.dll"] {
        assert!(!out_dir.join(file).exists(), "{file} came from nowhere",);
    }

    // Half an installation is no installation: signing needs `dxil.dll`, so one on its own
    // would ship a game that compiles a shader D3D12 then refuses.
    std::fs::write(dxc_dir.join("dxcompiler.dll"), b"stub").unwrap();
    let out = package();
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        !out_dir.join("dxcompiler.dll").exists(),
        "a compiler with nothing to sign with was packaged anyway"
    );

    // With both, and the notice whose display the SDK licence asks for, all three travel.
    std::fs::write(dxc_dir.join("dxil.dll"), b"stub").unwrap();
    std::fs::write(dxc_dir.join("DXC-LICENSE.txt"), b"terms").unwrap();
    let out = package();
    assert!(out.status.success(), "{}", text(&out));
    for file in ["dxcompiler.dll", "dxil.dll", "DXC-LICENSE.txt"] {
        assert!(out_dir.join(file).is_file(), "missing {file}");
    }
    assert!(
        text(&out).contains("D3D12 shader compiler"),
        "the package said nothing about it: {}",
        text(&out)
    );
}

/// A packaged game carries the Agility SDK's D3D12 runtime in `D3D12\` when this installation
/// has one, with its licence, and never the debug layer, which Microsoft's terms keep to
/// developers' machines (Phase 28b). Without one the game runs on the system's runtime, so its
/// absence is no error and no note.
#[test]
#[cfg(windows)]
fn packages_carry_the_agility_sdk_runtime_when_it_is_beside_the_tools() {
    let dir = scratch("package-agility");
    let out_dir = dir.join("blaster");
    let agility_dir = dir.join("agility");
    std::fs::create_dir_all(agility_dir.join("D3D12")).unwrap();

    let bin_dir = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .parent()
        .unwrap()
        .to_owned();
    let real_player = bin_dir.join(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    let player = if real_player.is_file() {
        real_player
    } else {
        PathBuf::from(env!("CARGO_BIN_EXE_ackee"))
    };
    let package = || {
        Command::new(env!("CARGO_BIN_EXE_ackee"))
            .args([
                "package",
                "samples/blaster_rust",
                "--out",
                out_dir.to_str().unwrap(),
            ])
            .current_dir(repo())
            .env(
                "CARGO_TARGET_DIR",
                repo().join("target/ackee-test-modules/cli-agility"),
            )
            .env("ACKEE_PLAYER", &player)
            .env("ACKEE_AGILITY_DIR", &agility_dir)
            .output()
            .unwrap()
    };

    let out = package();
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        !out_dir.join("D3D12").join("D3D12Core.dll").exists(),
        "a runtime came from nowhere"
    );

    std::fs::write(agility_dir.join("D3D12/D3D12Core.dll"), b"stub").unwrap();
    std::fs::write(agility_dir.join("D3D12/AGILITY-LICENSE.txt"), b"terms").unwrap();
    std::fs::write(agility_dir.join("D3D12/D3D12SDKLayers.dll"), b"debug").unwrap();
    let out = package();
    assert!(out.status.success(), "{}", text(&out));
    for file in ["D3D12Core.dll", "AGILITY-LICENSE.txt"] {
        assert!(out_dir.join("D3D12").join(file).is_file(), "missing {file}");
    }
    assert!(
        !out_dir.join("D3D12/D3D12SDKLayers.dll").exists(),
        "the debug layer is for developers' machines"
    );
    assert!(
        text(&out).contains("Agility SDK"),
        "the package said nothing about it: {}",
        text(&out)
    );
}

/// A packaged game carries DLSS when this installation has it: the `ackee_ngx.dll` shim,
/// NVIDIA's `nvngx_dlss.dll`, whichever of the Ray Reconstruction and Frame Generation
/// libraries are beside them, the SDK's licence and its notices. Both of the pair or neither:
/// the shim without NVIDIA's library has no model to run, and the library without the shim has nothing
/// in the engine to call it.
#[test]
#[cfg(windows)]
fn packages_carry_dlss_when_it_is_beside_the_tools() {
    let dir = scratch("package-dlss");
    let out_dir = dir.join("blaster");
    let dlss_dir = dir.join("dlss");
    std::fs::create_dir_all(&dlss_dir).unwrap();

    let bin_dir = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .parent()
        .unwrap()
        .to_owned();
    let real_player = bin_dir.join(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    let player = if real_player.is_file() {
        real_player
    } else {
        PathBuf::from(env!("CARGO_BIN_EXE_ackee"))
    };
    let dlss_files = [
        "ackee_ngx.dll",
        "nvngx_dlss.dll",
        "nvngx_dlssd.dll",
        "nvngx_dlssg.dll",
        "DLSS-LICENSE.txt",
    ];
    let package = || {
        Command::new(env!("CARGO_BIN_EXE_ackee"))
            .args([
                "package",
                "samples/blaster_rust",
                "--out",
                out_dir.to_str().unwrap(),
            ])
            .current_dir(repo())
            // The same sample as the DXC test, so the same release build of its module.
            .env(
                "CARGO_TARGET_DIR",
                repo().join("target/ackee-test-modules/cli-dxc"),
            )
            .env("ACKEE_PLAYER", &player)
            .env("ACKEE_DLSS_DIR", &dlss_dir)
            .output()
            .unwrap()
    };

    // An installation without DLSS packages a game without it, which upscales with FSR.
    let out = package();
    assert!(out.status.success(), "{}", text(&out));
    for file in dlss_files {
        assert!(!out_dir.join(file).exists(), "{file} came from nowhere");
    }

    // Half of the pair is no DLSS: the shim alone has no model to run, so nothing travels —
    // not the shim, the extras or the licence.
    std::fs::write(dlss_dir.join("ackee_ngx.dll"), b"stub").unwrap();
    std::fs::write(dlss_dir.join("nvngx_dlssd.dll"), b"stub").unwrap();
    std::fs::write(dlss_dir.join("DLSS-LICENSE.txt"), b"terms").unwrap();
    let out = package();
    assert!(out.status.success(), "{}", text(&out));
    for file in dlss_files {
        assert!(
            !out_dir.join(file).exists(),
            "{file} was packaged without nvngx_dlss.dll"
        );
    }
    assert!(!text(&out).contains("DLSS"), "{}", text(&out));

    // With the pair, it travels with the extras that are there and the licence; the Frame
    // Generation library is not there, so it is not in the package either.
    std::fs::write(dlss_dir.join("nvngx_dlss.dll"), b"stub").unwrap();
    let out = package();
    assert!(out.status.success(), "{}", text(&out));
    for file in [
        "ackee_ngx.dll",
        "nvngx_dlss.dll",
        "nvngx_dlssd.dll",
        "DLSS-LICENSE.txt",
    ] {
        assert!(out_dir.join(file).is_file(), "missing {file}");
    }
    assert!(
        !out_dir.join("nvngx_dlssg.dll").exists(),
        "nvngx_dlssg.dll came from nowhere"
    );
    // The line names what travelled: the pair, Ray Reconstruction's library and the licence,
    // and not Frame Generation's.
    assert!(
        text(&out).contains(
            "with DLSS (ackee_ngx.dll, nvngx_dlss.dll, nvngx_dlssd.dll (Ray Reconstruction), \
             DLSS-LICENSE.txt)"
        ),
        "the package did not say what it carried: {}",
        text(&out)
    );
    assert!(!text(&out).contains("nvngx_dlssg.dll"), "{}", text(&out));

    // With Frame Generation's library there too, everything travels, and the line says so.
    std::fs::write(dlss_dir.join("nvngx_dlssg.dll"), b"stub").unwrap();
    let out = package();
    assert!(out.status.success(), "{}", text(&out));
    for file in dlss_files {
        assert!(out_dir.join(file).is_file(), "missing {file}");
    }
    assert!(
        text(&out).contains(
            "with DLSS (ackee_ngx.dll, nvngx_dlss.dll, nvngx_dlssd.dll (Ray Reconstruction), \
             nvngx_dlssg.dll (Frame Generation), DLSS-LICENSE.txt)"
        ),
        "the package did not say what it carried: {}",
        text(&out)
    );
    // Blaster names no DLSS project id, so the package offers one, and without the notices
    // `scripts/fetch-dlss.ps1` extracts it says they are missing.
    assert!(
        text(&out).contains("dlss_project_id = \""),
        "no project id was offered: {}",
        text(&out)
    );
    assert!(
        text(&out).contains("no DLSS-NOTICES.txt"),
        "the missing notices went unmentioned: {}",
        text(&out)
    );
    let launcher = std::fs::read_to_string(out_dir.join("game.toml")).unwrap();
    assert!(!launcher.contains("dlss_project_id"), "{launcher}");

    // With the notices beside the libraries, they travel too, and the note goes.
    std::fs::write(dlss_dir.join("DLSS-NOTICES.txt"), b"notices").unwrap();
    let out = package();
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        out_dir.join("DLSS-NOTICES.txt").is_file(),
        "missing the notices"
    );
    assert!(
        text(&out).contains("DLSS-LICENSE.txt, DLSS-NOTICES.txt)"),
        "{}",
        text(&out)
    );
    assert!(
        !text(&out).contains("no DLSS-NOTICES.txt"),
        "{}",
        text(&out)
    );
}

/// Phase 44b: a game with `[platform] steam_app_id` carries the Steam shim and Valve's library
/// beside the player -- the shim from `ACKEE_STEAM_DIR` (or beside `ackee`), Valve's library
/// beside it or from the SDK `STEAMWORKS_SDK` names -- and a game without one carries neither,
/// whatever is there. A game with an app id whose files are missing is packaged without them
/// and the package says why. No `steam_appid.txt` is ever written. The files here are stand-ins;
/// where `STEAMWORKS_SDK` names the real SDK, Valve's library is also taken from it.
#[test]
#[cfg(any(windows, target_os = "linux"))]
fn packages_carry_steam_only_for_a_game_with_an_app_id() {
    let dir = scratch("package_steam");
    let out = ackee(&["new", "steamy", "--lang", "graph"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("steamy");
    std::fs::write(project.join("level.ron"), "(entities: [])").unwrap();
    let manifest = std::fs::read_to_string(project.join("ackee.toml")).unwrap();
    let write_manifest = |platform: &str| {
        std::fs::write(
            project.join("ackee.toml"),
            format!("{manifest}\n[game]\nscene = \"level.ron\"\n{platform}"),
        )
        .unwrap();
    };
    let (shim, valve, platform) = if cfg!(windows) {
        ("ackee_steam.dll", "steam_api64.dll", "win64")
    } else {
        ("libackee_steam.so", "libsteam_api.so", "linux64")
    };
    let tools = dir.join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    std::fs::write(tools.join(shim), b"shim").unwrap();
    let fake_sdk = dir.join("sdk");
    std::fs::create_dir_all(fake_sdk.join("redistributable_bin").join(platform)).unwrap();
    std::fs::write(
        fake_sdk
            .join("redistributable_bin")
            .join(platform)
            .join(valve),
        b"from the sdk",
    )
    .unwrap();
    let package = |sdk: Option<&Path>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ackee"));
        command
            .args(["package", "steamy", "--out", "dist"])
            .current_dir(&dir)
            .env("ACKEE_PLAYER", env!("CARGO_BIN_EXE_ackee"))
            .env("ACKEE_STEAM_DIR", &tools)
            .env_remove("STEAMWORKS_SDK");
        if let Some(sdk) = sdk {
            command.env("STEAMWORKS_SDK", sdk);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{}", text(&output));
        text(&output)
    };
    let dist = dir.join("dist");
    let no_appid_file = |said: &str| {
        assert!(
            !dist.join("steam_appid.txt").exists(),
            "a steam_appid.txt was written: {said}"
        );
    };

    // No app id: nothing of Steam's, though the shim and the SDK are both there.
    write_manifest("");
    let said = package(Some(&fake_sdk));
    for file in [shim, valve] {
        assert!(
            !dist.join(file).exists(),
            "{file} travelled without an app id"
        );
    }
    assert!(!said.contains("Steam"), "{said}");
    no_appid_file(&said);

    // An app id, the shim, and no Valve library anywhere: packaged without Steam, saying why.
    write_manifest("\n[platform]\nsteam_app_id = 480\n");
    let said = package(None);
    for file in [shim, valve] {
        assert!(
            !dist.join(file).exists(),
            "{file} travelled without its pair"
        );
    }
    assert!(
        said.contains("names a Steam app id") && said.contains("STEAMWORKS_SDK is not set"),
        "{said}"
    );
    let launcher = std::fs::read_to_string(dist.join("game.toml")).unwrap();
    assert!(launcher.contains("steam_app_id = 480"), "{launcher}");

    // With the SDK named, Valve's library comes from it.
    let said = package(Some(&fake_sdk));
    assert_eq!(std::fs::read(dist.join(shim)).unwrap(), b"shim");
    assert_eq!(std::fs::read(dist.join(valve)).unwrap(), b"from the sdk");
    assert!(
        said.contains(&format!("with Steam ({shim}, {valve})")),
        "{said}"
    );
    no_appid_file(&said);

    // Valve's library beside the shim is taken before the SDK's.
    std::fs::write(tools.join(valve), b"beside").unwrap();
    package(Some(&fake_sdk));
    assert_eq!(std::fs::read(dist.join(valve)).unwrap(), b"beside");
    std::fs::remove_file(tools.join(valve)).unwrap();

    // And the real SDK, where this machine has it.
    let Some(sdk) = std::env::var_os("STEAMWORKS_SDK")
        .map(PathBuf::from)
        .filter(|sdk| sdk.join("public/steam/steam_api.h").is_file())
    else {
        eprintln!("skipped in part: STEAMWORKS_SDK does not name the Steamworks SDK");
        return;
    };
    package(Some(&sdk));
    assert_eq!(
        std::fs::read(dist.join(valve)).unwrap(),
        std::fs::read(sdk.join("redistributable_bin").join(platform).join(valve)).unwrap()
    );
}

#[test]
fn package_assembles_a_runnable_game() {
    let dir = scratch("package");
    let out_dir = dir.join("blaster");

    // Cargo only builds the player for `cargo test` when something else needs it; stand in for
    // it with the `ackee` binary when it's missing (the packaged run below is then skipped).
    let bin_dir = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .parent()
        .unwrap()
        .to_owned();
    let real_player = bin_dir.join(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    let player = if real_player.is_file() {
        real_player.clone()
    } else {
        PathBuf::from(env!("CARGO_BIN_EXE_ackee"))
    };
    let package = || {
        Command::new(env!("CARGO_BIN_EXE_ackee"))
            .args([
                "package",
                "samples/blaster_rust",
                "--out",
                out_dir.to_str().unwrap(),
            ])
            .current_dir(repo())
            .env(
                "CARGO_TARGET_DIR",
                repo().join("target/ackee-test-modules/cli"),
            )
            .env("ACKEE_PLAYER", &player)
            .output()
            .unwrap()
    };

    // Packaging refuses to overwrite a directory that isn't a previous package.
    std::fs::create_dir_all(&out_dir).unwrap();
    std::fs::write(out_dir.join("important.txt"), "keep me").unwrap();
    let out = package();
    assert!(
        !out.status.success() && text(&out).contains("not empty"),
        "{}",
        text(&out)
    );
    std::fs::remove_file(out_dir.join("important.txt")).unwrap();

    let out = package();
    assert!(out.status.success(), "{}", text(&out));
    // Packaging again replaces the previous package.
    let out = package();
    assert!(out.status.success(), "{}", text(&out));

    let exe = out_dir.join(format!("blaster_rust{}", std::env::consts::EXE_SUFFIX));
    let module = out_dir.join(format!(
        "{}blaster_rust{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    for file in [&exe, &module, &out_dir.join("blaster_rust.ackpak")] {
        assert!(file.is_file(), "missing {}", file.display());
    }
    let config = std::fs::read_to_string(out_dir.join("game.toml")).unwrap();
    assert!(config.contains("scene = \"level.ron\""), "{config}");
    assert!(
        config.contains("title = \"Ackee Blaster (Rust)\""),
        "{config}"
    );

    if !real_player.is_file() {
        eprintln!("skipping the packaged run: build ackee_player to include it");
        return;
    }
    // The packaged game starts from game.toml alone and plays the recorded session.
    let report = dir.join("report.json");
    let run = Command::new(&exe)
        .args(["--simulate", "--frames", "900", "--replay"])
        .arg(repo().join("samples/blaster_assets/replays/play.ron"))
        .arg("--report")
        .arg(&report)
        .arg("--save-dir")
        .arg(dir.join("saves"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", text(&run));
    assert!(
        text(&run).contains("blaster_rust.ackpak (23 files)"),
        "{}",
        text(&run)
    );
    let report = std::fs::read_to_string(report).unwrap();
    assert!(report.contains("\"score\": 110"), "{report}");

    // With --server the package also carries the dedicated server, which starts from its
    // server.toml alone.
    let refused = Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(["package", "samples/blaster_rust", "--static", "--server"])
        .current_dir(repo())
        .output()
        .unwrap();
    assert!(
        !refused.status.success() && text(&refused).contains("--static"),
        "{}",
        text(&refused)
    );
    let real_server = bin_dir.join(format!("ackee_server{}", std::env::consts::EXE_SUFFIX));
    if !real_server.is_file() {
        eprintln!("skipping the packaged server: build ackee_server to include it");
        return;
    }
    let out = Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args([
            "package",
            "samples/blaster_rust",
            "--out",
            out_dir.to_str().unwrap(),
            "--server",
        ])
        .current_dir(repo())
        .env(
            "CARGO_TARGET_DIR",
            repo().join("target/ackee-test-modules/cli"),
        )
        .env("ACKEE_PLAYER", &player)
        .env("ACKEE_SERVER", &real_server)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let server = out_dir.join(format!(
        "blaster_rust_server{}",
        std::env::consts::EXE_SUFFIX
    ));
    assert!(server.is_file(), "{}", text(&out));
    let config = std::fs::read_to_string(out_dir.join("server.toml")).unwrap();
    assert!(
        config.contains("[server]") && config.contains("listen = \"0.0.0.0:7777\""),
        "{config}"
    );
    let run = Command::new(&server)
        .args(["--frames", "30", "--listen", "127.0.0.1:0"])
        .current_dir(&dir)
        .output()
        .unwrap();
    let output = text(&run);
    assert!(run.status.success(), "{output}");
    assert!(
        output.contains("loaded blaster_rust")
            && output.contains("listening on 127.0.0.1:")
            && output.contains("stopped after 30 frames"),
        "{output}"
    );
}

#[test]
fn packages_carry_graph_modules() {
    let dir = scratch("package_graphs");
    let out_dir = dir.join("graph_interop");
    let real_player = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .with_file_name(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    let player = if real_player.is_file() {
        real_player.clone()
    } else {
        PathBuf::from(env!("CARGO_BIN_EXE_ackee"))
    };
    let out = Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args([
            "package",
            "samples/graph_interop_rust",
            "--out",
            out_dir.to_str().unwrap(),
        ])
        .current_dir(repo())
        .env(
            "CARGO_TARGET_DIR",
            repo().join("target/ackee-test-modules/cli"),
        )
        .env("ACKEE_PLAYER", &player)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));

    // The graphs ship as loose files beside the pack, not inside it.
    for graph in ["Door", "Easing"] {
        let path = out_dir.join(format!("graphs/vault/{graph}.graph.ron"));
        assert!(path.is_file(), "missing {}", path.display());
    }
    let pack = ackee_engine::vfs::Pack::open(out_dir.join("graph_interop_rust.ackpak")).unwrap();
    assert!(pack.contains("level.ron"));
    assert!(!pack.entries().any(|e| e.name.ends_with(".graph.ron")));
    let config = std::fs::read_to_string(out_dir.join("game.toml")).unwrap();
    assert!(
        config.contains(
            "[[game.graphs]]
name = \"vault\"
dir = \"graphs/vault\""
        ),
        "{config}"
    );

    if !real_player.is_file() {
        eprintln!("skipping the packaged run: build ackee_player to include it");
        return;
    }
    // The packaged game loads the graphs from game.toml and the door opens on the third try.
    let exe = out_dir.join(format!(
        "graph_interop_rust{}",
        std::env::consts::EXE_SUFFIX
    ));
    let report = dir.join("report.json");
    let run = Command::new(&exe)
        .args(["--simulate", "--frames", "240", "--replay"])
        .arg(repo().join("samples/graph_interop_assets/replays/play.ron"))
        .arg("--report")
        .arg(&report)
        .arg("--save-dir")
        .arg(dir.join("saves"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", text(&run));
    assert!(text(&run).contains("loaded vault (Graph"), "{}", text(&run));
    let report = std::fs::read_to_string(report).unwrap();
    assert!(report.contains("\"door_opened_on_try\": 3,"), "{report}");
    assert!(report.contains("\"door_progress\": 1,"), "{report}");
}

#[test]
fn deterministic_projects_need_a_deterministic_player() {
    let player = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .with_file_name(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    if !player.is_file() {
        eprintln!("skipping: build ackee_player first");
        return;
    }
    let features = Command::new(&player)
        .arg("--build-features")
        .output()
        .unwrap();
    assert!(features.status.success(), "{}", text(&features));
    if String::from_utf8_lossy(&features.stdout).contains("deterministic") {
        eprintln!("skipping: this player is deterministic");
        return;
    }

    let dir = scratch("deterministic");
    let out = ackee(&["new", "lockstep", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let manifest = dir.join("lockstep/ackee.toml");
    let text_before = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(
        &manifest,
        format!("{text_before}\n[physics]\ndeterministic = true\n"),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(["package", "lockstep"])
        .current_dir(&dir)
        .env("ACKEE_PLAYER", &player)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        text(&out).contains("--features deterministic"),
        "{}",
        text(&out)
    );

    let out = Command::new(&player)
        .args(["--require-deterministic", "--module", "missing.dll"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        text(&out).contains("deterministic physics"),
        "{}",
        text(&out)
    );
}

#[test]
fn parity_rejects_unknown_samples_and_bad_tables() {
    let out = ackee(
        &[
            "parity",
            "no_such_sample",
            "--out",
            "target/parity-cli-test",
        ],
        &repo(),
    );
    assert!(!out.status.success());
    assert!(
        text(&out).contains("no parity sample named"),
        "{}",
        text(&out)
    );

    let dir = scratch("parity_table");
    std::fs::write(
        dir.join("parity.toml"),
        "[[sample]]\nname = \"x\"\nframes = 1\nsimulate_frames = 5\n",
    )
    .unwrap();
    let out = ackee(&["parity", "--samples", dir.to_str().unwrap()], &dir);
    assert!(!out.status.success());
    assert!(text(&out).contains("needs a replay"), "{}", text(&out));
}

#[test]
fn run_gives_the_player_the_projects_collision_layers() {
    let player = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .with_file_name(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    if !player.is_file() {
        eprintln!("skipping: build ackee_player first");
        return;
    }
    let dir = scratch("layers");
    let out = ackee(&["new", "layered", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("layered");
    let manifest = std::fs::read_to_string(project.join("ackee.toml"))
        .unwrap()
        .replace("[demo]\ncomponents = [\"Rotator\"]\n", "");
    std::fs::write(
        project.join("level.ron"),
        r#"(entities: [
    (name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (10.0, 0.5, 10.0))))),
    (name: Some("Crate"), transform: (translation: (-2.0, 2.0, 0.0)), rigid_body: Some(()), collider: Some(())),
    (name: Some("Ghost"), transform: (translation: (2.0, 2.0, 0.0)), rigid_body: Some(()), collider: Some((layer: "ghost"))),
])"#,
    )
    .unwrap();
    let run = |layers: &str| {
        std::fs::write(
            project.join("ackee.toml"),
            format!("{manifest}\n[game]\nscene = \"level.ron\"\n\n[physics.layers]\n{layers}"),
        )
        .unwrap();
        let report = dir.join("report.json");
        let _ = std::fs::remove_file(&report);
        let out = Command::new(env!("CARGO_BIN_EXE_ackee"))
            .args([
                "run",
                "layered",
                "--mute",
                "--no-hot-reload",
                "--frames",
                "90",
            ])
            .args(["--screenshot", "shot.png", "--report"])
            .arg(&report)
            .current_dir(&dir)
            .env(
                "CARGO_TARGET_DIR",
                repo().join("target/ackee-test-modules/cli"),
            )
            .env("ACKEE_PLAYER", &player)
            .output()
            .unwrap();
        (out, std::fs::read_to_string(report).unwrap_or_default())
    };

    let (out, report) = run("names = [\"ghost\"]\nignore = [[\"ghost\", \"default\"]]\n");
    assert!(out.status.success(), "{}", text(&out));
    let height = |name: &str| -> f32 {
        let line = report
            .lines()
            .find(|l| l.trim_start().starts_with(&format!("\"{name}\"")))
            .unwrap_or_else(|| panic!("{name} in {report}"));
        let values: Vec<f32> = line[line.find('[').unwrap() + 1..line.find(']').unwrap()]
            .split(',')
            .map(|v| v.trim().parse().unwrap())
            .collect();
        values[1]
    };
    assert!((height("Crate") - 0.5).abs() < 0.05, "{report}");
    assert!(
        height("Ghost") < -2.0,
        "the ghost falls through the floor: {report}"
    );

    let (out, _) = run("names = [\"ghost\", \"ghost\"]\n");
    assert!(!out.status.success());
    assert!(text(&out).contains("[physics.layers]"), "{}", text(&out));
}

/// Speaks the protocol to `ackee mcp` over a pipe: the handshake, a listing, an unknown
/// method and a clean end when stdin closes.
#[test]
fn mcp_serves_the_protocol_over_stdio() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;

    let dir = scratch("mcp");
    let out = ackee(&["new", "assistant_demo", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("assistant_demo");

    let mut child = Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(["mcp", project.to_str().unwrap(), "--allow", "read"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("ackee mcp starts");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));

    fn send(stdin: &mut std::process::ChildStdin, line: &str) {
        writeln!(stdin, "{line}").expect("the server is reading");
        stdin.flush().expect("the server is reading");
    }
    let mut answer = |stdin: &mut std::process::ChildStdin, line: &str| {
        send(stdin, line);
        let mut reply = String::new();
        stdout.read_line(&mut reply).expect("the server answers");
        reply
    };

    let initialized = answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{}}}"#,
    );
    assert!(
        initialized.contains(r#""protocolVersion":"2025-06-18""#),
        "{initialized}"
    );
    assert!(initialized.contains("assistant_demo"), "{initialized}");
    assert!(initialized.contains(r#""name":"ackee""#), "{initialized}");

    send(
        &mut stdin,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    );
    let listed = answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    );
    assert!(listed.contains(r#""name":"project.info""#), "{listed}");
    // `--allow read` was given, so nothing that writes is offered.
    assert!(!listed.contains("assets.write"), "{listed}");

    let called = answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"project.info","arguments":{}}}"#,
    );
    assert!(called.contains("assistant_demo"), "{called}");

    let unknown = answer(&mut stdin, r#"{"jsonrpc":"2.0","id":3,"method":"nope"}"#);
    assert!(unknown.contains("-32601"), "{unknown}");
    let malformed = answer(&mut stdin, "{");
    assert!(malformed.contains("-32700"), "{malformed}");

    // Closing stdin ends the server.
    drop(stdin);
    let status = child.wait().expect("ackee mcp stops");
    assert!(status.success());
}

#[test]
fn mcp_refuses_a_permission_it_does_not_know_and_a_directory_that_is_not_a_project() {
    let dir = scratch("mcp_bad");
    let out = ackee(&["new", "picky", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));

    let out = ackee(&["mcp", "picky", "--allow", "read,fly"], &dir);
    assert!(!out.status.success());
    assert!(
        text(&out).contains("`fly` is not a permission"),
        "{}",
        text(&out)
    );

    let out = ackee(&["mcp", "nowhere"], &dir);
    assert!(!out.status.success());
}

/// A whole session through `ackee mcp`: scaffold a component, build it, and read the
/// diagnostics. This is the only test that runs a real build through the server, because it
/// is the only place where the `ackee` tool is beside the running server.
#[test]
fn mcp_scaffolds_a_component_and_builds_it() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;

    let dir = scratch("mcp_build");
    let out = ackee(&["new", "pickup_demo", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("pickup_demo");
    // A scene-based game, so `game.run` has a scene to report on: the player writes a
    // report for one of those, not for the demo cube.
    std::fs::write(
        project.join("level.ron"),
        "(entities: [(name: Some(\"Spinner\"), mesh: Some(Cube), components: [(type: \"Rotator\")])])",
    )
    .unwrap();
    let manifest = std::fs::read_to_string(project.join("ackee.toml")).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        format!(
            "{manifest}
[game]
scene = \"level.ron\"
"
        ),
    )
    .unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(["mcp", project.to_str().unwrap()])
        .env(
            "CARGO_TARGET_DIR",
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ackee-test-modules/cli"),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("ackee mcp starts");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let mut answer = |stdin: &mut std::process::ChildStdin, line: &str| {
        writeln!(stdin, "{line}").expect("the server is reading");
        stdin.flush().expect("the server is reading");
        loop {
            let mut reply = String::new();
            stdout.read_line(&mut reply).expect("the server answers");
            // Progress notifications come first; the answer is the one with an id.
            if reply.contains("\"id\"") {
                return reply;
            }
            assert!(!reply.is_empty(), "the server stopped");
        }
    };

    answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{}}}"#,
    );
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
    )
    .unwrap();

    let scaffolded = answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"code.scaffold_component","arguments":{"name":"Pickup","doc":"Gives points.","properties":[{"name":"points","type":"i32","default":5}],"functions":[{"name":"collect","returns":"bool"}],"events":[{"name":"collected","params":[{"name":"points","type":"i32"}]}]}}}"#,
    );
    assert!(scaffolded.contains("src/pickup.rs"), "{scaffolded}");
    assert!(project.join("src/pickup.rs").exists());

    let built = answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"code.build","arguments":{},"_meta":{"progressToken":"build"}}}"#,
    );
    assert!(
        built.contains(r#""ok":true"#),
        "the scaffolded component compiles: {built}"
    );
    assert!(built.contains(r#""errors":0"#), "{built}");

    // With the module built, the game runs headless and reports what happened. The run
    // needs the player beside the tool, which a plain `cargo test` may not have built.
    let player = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .with_file_name(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    let ran = answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"game.run","arguments":{"frames":5,"output":true}}}"#,
    );
    if player.is_file() {
        assert!(ran.contains(r#""ok":true"#), "{ran}");
        assert!(ran.contains(r#""frames":5"#), "{ran}");
        assert!(
            ran.contains(r#""positions""#),
            "the report came back: {ran}"
        );
        assert!(
            ran.contains("Spinner"),
            "the scene's entity is in it: {ran}"
        );
    } else {
        eprintln!("skipping the headless run: build ackee_player to include it");
        assert!(ran.contains(r#""ok":false"#), "{ran}");
    }

    // A component that does not compile comes back with the file and line.
    std::fs::write(
        project.join("src/pickup.rs"),
        "//! Broken.\n\nuse ackee::prelude::*;\n\npub fn broken() -> i32 { \"text\" }\n",
    )
    .unwrap();
    let broken = answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"code.build","arguments":{}}}"#,
    );
    assert!(broken.contains(r#""ok":false"#), "{broken}");
    // The server reports the file the way every other tool does: relative to the project,
    // with forward slashes, whatever the compiler printed.
    assert!(broken.contains(r#""file":"src/pickup.rs""#), "{broken}");
    assert!(broken.contains(r#""severity":"error""#), "{broken}");
    assert!(broken.contains(r#""line":"#), "{broken}");

    drop(stdin);
    let status = child.wait().expect("ackee mcp stops");
    assert!(status.success());
}

/// The `.mcp.json` `ackee new` writes is the one an assistant picks up.
#[test]
fn new_projects_carry_an_mcp_config() {
    let dir = scratch("mcp_config");
    let out = ackee(&["new", "configured", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let config = std::fs::read_to_string(dir.join("configured/.mcp.json")).unwrap();
    let value: serde_json::Value = serde_json::from_str(&config).expect("it is JSON");
    assert_eq!(value["mcpServers"]["ackee"]["command"], "ackee");
    assert_eq!(
        value["mcpServers"]["ackee"]["args"],
        serde_json::json!(["mcp", "."])
    );
    // The socket a live editor writes is not checked in.
    let ignored = std::fs::read_to_string(dir.join("configured/.gitignore")).unwrap();
    assert!(ignored.contains("/.ackee/"), "{ignored}");
}

/// `[mcp] allow` in `ackee.toml` decides what a server offers, and `--allow` replaces it.
#[test]
fn mcp_takes_its_permissions_from_the_project() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;

    let dir = scratch("mcp_allow");
    let out = ackee(&["new", "picky_demo", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("picky_demo");
    let manifest = std::fs::read_to_string(project.join("ackee.toml")).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        format!("{manifest}\n[mcp]\nallow = [\"read\"]\n"),
    )
    .unwrap();

    let listed = |extra: &[&str]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ackee"))
            .args(["mcp", project.to_str().unwrap()])
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("ackee mcp starts");
        let mut stdin = child.stdin.take().expect("stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
        for line in [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        ] {
            writeln!(stdin, "{line}").unwrap();
        }
        stdin.flush().unwrap();
        let reply = loop {
            let mut line = String::new();
            stdout.read_line(&mut line).expect("an answer");
            assert!(!line.is_empty(), "the server stopped");
            if line.contains("\"id\":2") {
                break line;
            }
        };
        drop(stdin);
        let _ = child.wait();
        reply
    };

    // The project says `read`, so nothing that writes is offered.
    let read_only = listed(&[]);
    assert!(read_only.contains("project.info"), "{read_only}");
    assert!(!read_only.contains("assets.write"), "{read_only}");
    assert!(!read_only.contains("code.build"), "{read_only}");

    // `--allow` replaces what the project said.
    let wider = listed(&["--allow", "read,edit"]);
    assert!(wider.contains("assets.write"), "{wider}");
    assert!(!wider.contains("code.build"), "{wider}");
    // `live` is never on by default, and has to be asked for.
    assert!(!wider.contains("editor.play"), "{wider}");
    let live = listed(&["--allow", "read,live"]);
    assert!(live.contains("editor.play"), "{live}");
}

/// `ackee import` on the generated figure: everything a character is made of, counted, and a
/// missing credit said out loud without failing the command.
#[test]
fn import_reports_what_a_character_is_made_of() {
    use ackee_engine::asset::test_human::{TestHumanOptions, test_human_glb};

    let dir = scratch("import");
    let model = dir.join("human.glb");
    std::fs::write(
        &model,
        test_human_glb(TestHumanOptions {
            joints: 150,
            segments: 4,
            ..Default::default()
        }),
    )
    .unwrap();

    let out = ackee(&["import", "human.glb"], &dir);
    let report = text(&out);
    assert!(out.status.success(), "warnings are not failures: {report}");
    assert!(report.contains("joints:     150 of 65536"), "{report}");
    assert!(report.contains("primitives: 6"), "{report}");
    assert!(
        report.contains("Skin, Eyes, Teeth, Hair, Cloth"),
        "the five materials: {report}"
    );
    assert!(report.contains("Casual, Formal"), "the variants: {report}");
    assert!(report.contains("8 influences"), "{report}");
    assert!(
        report.contains("52 targets, 52/52 ARKit shapes"),
        "{report}"
    );
    assert!(
        report.contains("morph weight channels"),
        "Talk keys morph weights: {report}"
    );
    // Nothing credits it, and the rule says every shipped asset is credited.
    assert!(report.contains("LICENSES.md"), "{report}");
    assert!(report.contains("warning:"), "{report}");

    // The same thing as JSON, for the editor and for scripts.
    let out = ackee(&["import", "human.glb", "--json"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    let report = &json[0];
    assert_eq!(report["joints"], 150);
    assert_eq!(report["primitives"].as_array().unwrap().len(), 6);
    assert_eq!(report["materials"].as_array().unwrap().len(), 5);
    assert_eq!(report["morphs"]["arkit"], 52);
    assert!(report["quantized_bytes"].as_u64().unwrap() < report["cooked_bytes"].as_u64().unwrap());

    // A LICENSES.md that names the file settles it.
    std::fs::write(dir.join("LICENSES.md"), "- human.glb: generated, CC0\n").unwrap();
    let out = ackee(&["import", "human.glb"], &dir);
    let report = text(&out);
    assert!(report.contains("credited:   yes"), "{report}");
    assert!(
        !report.contains("warning:"),
        "nothing left to report: {report}"
    );
}

/// `ackee import --into` brings a model in and records how; `--preset` starts from a named
/// preset; `--batch` does a folder, keeping its shape; `--reimport` does it again.
#[test]
fn import_into_a_project_with_presets_batches_and_reimport() {
    use ackee_engine::asset::test_human::{TestHumanOptions, test_human_glb};

    let dir = scratch("import_into");
    let art = dir.join("art");
    std::fs::create_dir_all(art.join("props")).unwrap();
    let human = test_human_glb(TestHumanOptions {
        joints: 20,
        segments: 3,
        ..Default::default()
    });
    std::fs::write(art.join("hero.glb"), &human).unwrap();
    std::fs::write(art.join("props/crate.glb"), &human).unwrap();
    std::fs::write(art.join("notes.txt"), "not a model").unwrap();

    // One model, with a preset and a flag on top of it.
    let out = ackee(
        &[
            "import",
            "art/hero.glb",
            "--into",
            "assets/characters",
            "--preset",
            "houdini",
            "--scale",
            "0.5",
        ],
        &dir,
    );
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("written"), "{}", text(&out));
    let settings =
        std::fs::read_to_string(dir.join("assets/characters/hero.glb.model.ron")).unwrap();
    assert!(settings.contains("preset: Some(\"houdini\")"), "{settings}");
    assert!(settings.contains("scale: 0.5"), "{settings}");
    assert!(settings.contains("merge_meshes: true"), "{settings}");
    let first = ackee(&["import", "assets/characters/hero.glb", "--json"], &dir);
    let first: serde_json::Value = serde_json::from_slice(&first.stdout).expect("valid JSON");
    let first_vertices = first[0]["primitives"][0]["vertices"].clone();

    // An unknown preset names the ones there are.
    let out = ackee(
        &["import", "art/hero.glb", "--into", "x", "--preset", "nope"],
        &dir,
    );
    assert!(!out.status.success());
    assert!(text(&out).contains("maya_fbx"), "{}", text(&out));

    // A preset kept in the asset root above the folder the model goes into: not found from
    // `--into` alone, found once `--asset-root` names the folder it is in.
    std::fs::create_dir_all(dir.join("assets/import_presets")).unwrap();
    std::fs::write(
        dir.join("assets/import_presets/props.importpreset.ron"),
        "(name: \"props\", settings: (scale: 2.0))",
    )
    .unwrap();
    let args = [
        "import",
        "art/hero.glb",
        "--into",
        "assets/props",
        "--preset",
        "props",
    ];
    let out = ackee(&args, &dir);
    assert!(!out.status.success(), "{}", text(&out));
    let out = ackee(&[&args[..], &["--asset-root", "assets"]].concat(), &dir);
    assert!(out.status.success(), "{}", text(&out));
    let settings = std::fs::read_to_string(dir.join("assets/props/hero.glb.model.ron")).unwrap();
    assert!(settings.contains("preset: Some(\"props\")"), "{settings}");
    assert!(settings.contains("scale: 2.0"), "{settings}");

    // A folder: every model, in its own subfolder, and nothing else.
    let out = ackee(
        &[
            "import",
            "--batch",
            "art",
            "--into",
            "assets/batch",
            "--json",
        ],
        &dir,
    );
    assert!(out.status.success(), "{}", text(&out));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(json.as_array().unwrap().len(), 2);
    assert!(dir.join("assets/batch/props/crate.glb").is_file());
    assert!(dir.join("assets/batch/hero.glb").is_file());

    // The source changes and the model follows it.
    std::fs::write(
        art.join("hero.glb"),
        test_human_glb(TestHumanOptions {
            joints: 20,
            segments: 6,
            ..Default::default()
        }),
    )
    .unwrap();
    let out = ackee(
        &[
            "import",
            "--reimport",
            "assets/characters/hero.glb",
            "--json",
        ],
        &dir,
    );
    assert!(out.status.success(), "{}", text(&out));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    // The reimported model has the new source's skeleton.
    let source = ackee(&["import", "art/hero.glb", "--json"], &dir);
    let source: serde_json::Value = serde_json::from_slice(&source.stdout).expect("valid JSON");
    let vertices = &json[0]["primitives"][0]["vertices"];
    assert_eq!(vertices, &source[0]["primitives"][0]["vertices"]);
    assert_ne!(vertices, &first_vertices);
}

/// `ackee import` takes a BVH take: a skeleton and a clip with no mesh, in the CMU preset's
/// unit, and a batch picks `.bvh` files up with the rest.
#[test]
fn import_takes_a_bvh_motion_capture_file() {
    let dir = scratch("import_bvh");
    std::fs::create_dir_all(dir.join("mocap")).unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../ackee_import/tests/fixtures/cmu_style.bvh");
    std::fs::copy(&fixture, dir.join("mocap/02_01.bvh")).unwrap();

    let out = ackee(
        &[
            "import",
            "mocap/02_01.bvh",
            "--into",
            "anims",
            "--preset",
            "cmu_bvh",
        ],
        &dir,
    );
    assert!(out.status.success(), "{}", text(&out));
    let settings = std::fs::read_to_string(dir.join("anims/02_01.glb.model.ron")).unwrap();
    assert!(settings.contains("preset: Some(\"cmu_bvh\")"), "{settings}");
    assert!(settings.contains("scale: 5.644"), "{settings}");

    let out = ackee(&["import", "anims/02_01.glb", "--json"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(report[0]["joints"], 38);
    assert_eq!(report[0]["primitives"].as_array().unwrap().len(), 0);
    assert_eq!(report[0]["animations"].as_array().unwrap().len(), 1);

    let out = ackee(
        &["import", "--batch", "mocap", "--into", "batch", "--json"],
        &dir,
    );
    assert!(out.status.success(), "{}", text(&out));
    assert!(dir.join("batch/02_01.glb").is_file());
}

/// A skeleton over the limit is an import error, and the message says how many joints it has.
#[test]
fn import_fails_on_a_skeleton_over_the_joint_limit() {
    use ackee_engine::asset::test_human::{TestHumanOptions, test_human_glb};

    let dir = scratch("import_joints");
    std::fs::write(
        dir.join("crowd.glb"),
        test_human_glb(TestHumanOptions {
            joints: 70_000,
            segments: 3,
            ..Default::default()
        }),
    )
    .unwrap();
    let out = ackee(&["import", "crowd.glb"], &dir);
    assert!(!out.status.success(), "{}", text(&out));
    let message = text(&out);
    assert!(message.contains("70000 joints"), "{message}");
    assert!(message.contains("65536"), "{message}");

    // And it needs something to import.
    let out = ackee(&["import"], &dir);
    assert!(!out.status.success());
    assert!(text(&out).contains("needs one model"), "{}", text(&out));
}

#[test]
fn facecap_turns_a_capture_csv_into_a_performance() {
    let dir = scratch("facecap");
    // A tiny capture: a jaw that opens over four frames, and a head that turns.
    let csv = "Timecode,BlendShapeCount,jawOpen,mouthSmile_L,HeadYaw,HeadPitch,HeadRoll\n\
               00:00:00:00.000,2,0.0,0.0,0.0,0.0,0.0\n\
               00:00:00:01.000,2,0.5,0.0,0.1,0.0,0.0\n\
               00:00:00:02.000,2,1.0,0.0,0.2,0.0,0.0\n\
               00:00:00:03.000,2,0.0,0.0,0.0,0.0,0.0\n";
    std::fs::write(dir.join("take.csv"), csv).unwrap();
    let out = ackee(&["facecap", "take.csv"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let said = text(&out);
    assert!(
        said.contains("jawOpen"),
        "it names the shapes that move: {said}"
    );
    assert!(
        !said.contains("mouthSmileLeft"),
        "and not the ones that stay at zero: {said}"
    );
    assert!(
        said.contains("head and eye rotation: present"),
        "the head turned: {said}"
    );

    // Beside the CSV, and it is a performance that loads again.
    let written = dir.join("take.facecap.ron");
    assert!(written.is_file(), "{said}");
    let text_of = std::fs::read_to_string(&written).unwrap();
    let performance = ackee_anim::face::FacePerformance::parse(&text_of, &written)
        .unwrap_or_else(|e| panic!("{e}"));
    let jaw = ackee_engine::asset::face::arkit_index("jawOpen").unwrap();
    let peak = performance
        .frames
        .iter()
        .map(|frame| frame.weights[jaw])
        .fold(0.0f32, f32::max);
    assert!(peak > 0.9, "the jaw opened: {peak}");

    // A file with no ARKit column at all is an error that says so, not an empty clip.
    std::fs::write(dir.join("wrong.csv"), "time,x\n0,1\n").unwrap();
    let out = ackee(&["facecap", "wrong.csv"], &dir);
    assert!(!out.status.success());
    assert!(text(&out).contains("ARKit"), "{}", text(&out));
}

#[test]
fn lipsync_converts_rhubarb_cues_and_says_where_to_get_rhubarb() {
    let dir = scratch("lipsync");
    // Rhubarb's own output format: seconds, a tab, a mouth shape.
    let cues = "0.00\tX\n0.10\tB\n0.25\tF\n0.40\tX\n";
    std::fs::write(dir.join("line.tsv"), cues).unwrap();
    // A half-second of silence, so the duration comes from the header rather than the cues.
    std::fs::write(dir.join("line.wav"), wav_of_silence(8000, 4000)).unwrap();

    let out = ackee(
        &[
            "lipsync",
            "line.wav",
            "--cues",
            "line.tsv",
            "--out",
            "line.facecap.ron",
        ],
        &dir,
    );
    assert!(out.status.success(), "{}", text(&out));
    let said = text(&out);
    assert!(said.contains("4 mouth cue(s)"), "{said}");
    assert!(
        said.contains("0.50s"),
        "the WAV header, not the last cue: {said}"
    );
    let written = dir.join("line.facecap.ron");
    let performance = ackee_anim::face::FacePerformance::parse(
        &std::fs::read_to_string(&written).unwrap(),
        &written,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert!(
        (performance.duration() - 0.5).abs() < 0.05,
        "{}",
        performance.duration()
    );
    let jaw = ackee_engine::asset::face::arkit_index("jawOpen").unwrap();
    assert!(
        performance
            .frames
            .iter()
            .any(|frame| frame.weights[jaw] > 0.0),
        "the F shape opens the jaw a little",
    );

    // Without cues and without Rhubarb, the error is the one that tells you what to install.
    let out = ackee(
        &["lipsync", "line.wav", "--rhubarb", "nowhere/rhubarb"],
        &dir,
    );
    assert!(!out.status.success());
    let said = text(&out);
    assert!(said.contains("MIT"), "{said}");
    assert!(said.contains("rhubarb-lip-sync"), "{said}");
    assert!(
        said.contains("--cues"),
        "and how to work without it: {said}"
    );

    // Both commands are in the usage text.
    let usage = text(&ackee(&["--help"], &dir));
    assert!(usage.contains("ackee facecap"), "{usage}");
    assert!(usage.contains("ackee lipsync"), "{usage}");
}

/// A 16-bit mono RIFF/WAVE of `samples` silent frames at `rate`.
fn wav_of_silence(rate: u32, samples: u32) -> Vec<u8> {
    let block_align = 2u32;
    let byte_rate = rate * block_align;
    let data_len = samples * block_align;
    let mut out = Vec::new();
    out.extend(b"RIFF");
    out.extend((36 + data_len).to_le_bytes());
    out.extend(b"WAVE");
    out.extend(b"fmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend(byte_rate.to_le_bytes());
    out.extend((block_align as u16).to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(data_len.to_le_bytes());
    out.extend(std::iter::repeat_n(0u8, data_len as usize));
    out
}

#[test]
fn nav_bake_writes_what_the_cook_would_and_info_says_when_it_is_stale() {
    let dir = scratch("nav");
    let level = r#"(
    environment: (navigation: Some((agents: [(name: "human")], tile_size: 32))),
    entities: [
        (name: Some("Ground"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (10.0, 0.5, 10.0))))),
        (name: Some("Wall"), transform: (translation: (0.0, 1.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (0.25, 1.5, 6.0))))),
    ],
)"#;
    std::fs::write(dir.join("level.ron"), level).unwrap();
    let out = ackee(&["nav", "bake", ".", "--scene", "level.ron"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("human:"), "{}", text(&out));
    let baked = std::fs::read(dir.join("level.nav")).unwrap();

    // The cook bakes the same bytes (and writes them beside the scene too).
    std::fs::remove_file(dir.join("level.nav")).unwrap();
    let report = ackee_engine::cook::cook_to_file(
        &ackee_engine::cook::CookOptions {
            root: dir.clone(),
            scene: Some(dir.join("level.ron")),
            ..Default::default()
        },
        &dir.join("game.ackpak"),
    )
    .unwrap();
    assert_eq!(report.count(ackee_engine::cook::CookKind::Navigation), 1);
    assert_eq!(std::fs::read(dir.join("level.nav")).unwrap(), baked);

    let out = ackee(&["nav", "info", ".", "--scene", "level.ron"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("(current)"), "{}", text(&out));
    std::fs::write(
        dir.join("level.ron"),
        level.replace("(0.25, 1.5, 6.0)", "(0.25, 1.5, 7.0)"),
    )
    .unwrap();
    let out = ackee(&["nav", "info", ".", "--scene", "level.ron"], &dir);
    assert!(text(&out).contains("stale"), "{}", text(&out));

    let out = ackee(&["nav", "sideways", "."], &dir);
    assert!(!out.status.success());
}

/// Phase 44a: a game packaged in chunks, then a new version packaged as a patch against it.
/// The old packs with the patch over them show exactly the files the new full package has, byte
/// for byte, with the patch holding only what changed; a mod pack over that overrides only the
/// one file it has.
#[test]
fn packages_layer_into_chunks_and_patches() {
    use ackee_engine::vfs::{Pack, PackWriter, layers};

    // Not "layers": the physics layers test has that directory, and nextest runs both at once.
    let dir = scratch("pack_layers");
    let out = ackee(&["new", "layered", "--lang", "graph"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("layered");
    std::fs::create_dir_all(project.join("prefabs")).unwrap();
    let write = |name: &str, text: &str| std::fs::write(project.join(name), text).unwrap();
    let level = |prefabs: &[&str]| {
        let entities: Vec<String> = prefabs
            .iter()
            .map(|p| format!("(name: Some(\"{p}\"), prefab: Some(\"prefabs/{p}.ron\"))"))
            .collect();
        format!("(entities: [{}])", entities.join(", "))
    };
    // Version 1: two prefabs, split into a chunk of their own.
    write("level.ron", &level(&["a", "b"]));
    write("prefabs/a.ron", "(name: Some(\"A\"), mesh: Some(Cube))");
    write("prefabs/b.ron", "(name: Some(\"B\"), mesh: Some(Sphere))");
    let manifest = std::fs::read_to_string(project.join("ackee.toml")).unwrap();
    write(
        "ackee.toml",
        &format!(
            "{manifest}
[game]
scene = \"level.ron\"

[[package.chunk]]
name = \"prefabs\"
files = [\"prefabs/**\"]
"
        ),
    );
    let package = |out: &str, extra: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_ackee"))
            .args(["package", "layered", "--chunk", "--out", out])
            .args(extra)
            .current_dir(&dir)
            .env("ACKEE_PLAYER", env!("CARGO_BIN_EXE_ackee"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
        text(&output)
    };
    package("v1", &[]);
    let v1 = dir.join("v1");
    let config = std::fs::read_to_string(v1.join("game.toml")).unwrap();
    assert!(
        config.contains("packs = [\"layered_prefabs.ackpak\"]"),
        "{config}"
    );
    let open =
        |path: PathBuf| Pack::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let chunk = open(v1.join("layered_prefabs.ackpak"));
    assert!(chunk.contains("prefabs/a.ron") && chunk.contains("prefabs/b.ron"));
    assert!(!open(v1.join("layered.ackpak")).contains("prefabs/a.ron"));

    // Version 2: the level changed, a changed, b gone, c new.
    write("level.ron", &level(&["a", "c"]));
    write("prefabs/a.ron", "(name: Some(\"A2\"), mesh: Some(Cube))");
    std::fs::remove_file(project.join("prefabs/b.ron")).unwrap();
    write(
        "prefabs/c.ron",
        "(name: Some(\"C\"), mesh: Some(Capsule(radius: 0.4, half_height: 0.5)))",
    );
    let said = package("v2", &["--patch", "v1"]);
    assert!(said.contains("removed"), "{said}");
    let v2 = dir.join("v2");
    let patch_pack = v2.join("patch/layered_patch1.ackpak");
    let patch = open(patch_pack.clone());
    let names: Vec<(&str, bool)> = patch
        .entries()
        .map(|e| (e.name.as_str(), e.is_removed()))
        .collect();
    assert!(names.contains(&("level.ron", false)), "{names:?}");
    assert!(names.contains(&("prefabs/a.ron", false)), "{names:?}");
    assert!(names.contains(&("prefabs/c.ron", false)), "{names:?}");
    assert!(names.contains(&("prefabs/b.ron", true)), "{names:?}");
    // Read as the launcher reads it: the writer puts a long list of packs on several lines.
    let patched_config =
        ackee_project::launcher::LauncherConfig::load(&v2.join("patch/game.toml")).unwrap();
    assert_eq!(
        patched_config.game.packs,
        ["layered_prefabs.ackpak", "layered_patch1.ackpak"]
    );

    let shown = |packs: &[Pack]| -> Vec<(String, Vec<u8>)> {
        layers::layered(packs)
            .into_iter()
            .map(|(name, (index, _))| {
                let data = packs[index].read(&name).unwrap().unwrap();
                (name, data)
            })
            .collect()
    };
    let old_and_patch = [
        open(v1.join("layered.ackpak")),
        open(v1.join("layered_prefabs.ackpak")),
        open(patch_pack),
    ];
    let full = [
        open(v2.join("layered.ackpak")),
        open(v2.join("layered_prefabs.ackpak")),
    ];
    assert_eq!(
        shown(&old_and_patch),
        shown(&full),
        "the patched game is the new one"
    );
    // The patch holds only what changed: everything it has differs from version 1.
    let v1_files = shown(&old_and_patch[..2]);
    for entry in patch.entries().filter(|e| !e.is_removed()) {
        let data = patch.read(&entry.name).unwrap().unwrap();
        assert!(
            !v1_files.iter().any(|(n, d)| *n == entry.name && *d == data),
            "`{}` did not change",
            entry.name
        );
    }

    // A mod over all of it overrides only its one file.
    let mut writer = PackWriter::new();
    writer
        .add("prefabs/c.ron", b"(name: Some(\"Modded\"))".to_vec(), false)
        .unwrap();
    let mut modded: Vec<Pack> = old_and_patch.into_iter().collect();
    modded.push(Pack::from_bytes(writer.to_bytes()).unwrap());
    let (with_mod, without) = (shown(&modded), shown(&full));
    assert_eq!(with_mod.len(), without.len());
    for ((name, data), (_, before)) in with_mod.iter().zip(&without) {
        match name.as_str() {
            "prefabs/c.ron" => assert_eq!(data, b"(name: Some(\"Modded\"))"),
            _ => assert_eq!(data, before, "{name}"),
        }
    }
}

/// Phase 44's Done-when: Breachline ships as a base pack and a patch pack.
///
/// The sample is packaged as it is, chunked (its sounds in a pack of their own). The release
/// before it is that package with an older level, rewritten into its base pack; packaging the
/// sample again with `--patch` over that release writes a patch holding only the level, and the
/// old packs with the patch over them show exactly what the full package does. Where the player
/// is built, the patched release runs, and a mod the player's load order names
/// (`<user data>/<game>/mods/load_order.txt`) is mounted over it.
#[test]
fn breachline_ships_as_a_base_pack_and_a_patch_pack() {
    use ackee_engine::vfs::{Pack, PackWriter, layers};

    let dir = scratch("breachline_packs");
    let real_player = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .with_file_name(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    let player = if real_player.is_file() {
        real_player.clone()
    } else {
        PathBuf::from(env!("CARGO_BIN_EXE_ackee"))
    };
    let project = repo().join("samples/breachline_rust");
    let package = |out: &Path, extra: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_ackee"))
            .arg("package")
            .arg(&project)
            .args(["--chunk", "--out"])
            .arg(out)
            .args(extra)
            .current_dir(&dir)
            .env("ACKEE_PLAYER", &player)
            .env(
                "CARGO_TARGET_DIR",
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../target/ackee-test-modules/cli"),
            )
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
        text(&output)
    };
    let read = |path: &Path| {
        Pack::from_bytes(std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
            .unwrap()
    };

    // The release as it is now: a base pack and the sounds' chunk.
    let full = dir.join("full");
    package(&full, &[]);
    let config = ackee_project::launcher::LauncherConfig::load(&full.join("game.toml")).unwrap();
    let base_name = config
        .game
        .pack
        .clone()
        .expect("a packaged game has a base pack");
    assert_eq!(config.game.packs, ["breachline_rust_sounds.ackpak"]);
    let sounds = read(&full.join("breachline_rust_sounds.ackpak"));
    assert!(
        sounds.entries().count() > 0 && sounds.entries().all(|e| e.name.starts_with("sounds/")),
        "the sounds are a pack of their own"
    );

    // The release before it: the same, with the level as it was.
    let old = dir.join("old");
    std::fs::create_dir_all(&old).unwrap();
    for entry in std::fs::read_dir(&full).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            std::fs::copy(&path, old.join(path.file_name().unwrap())).unwrap();
        }
    }
    let base = read(&full.join(&base_name));
    let mut writer = PackWriter::new();
    for entry in base.entries() {
        let mut data = base.read(&entry.name).unwrap().unwrap();
        if entry.name == "level.ron" {
            let text = String::from_utf8(data).unwrap();
            let older = text.replacen(
                "\"dev_mode\": 0.0",
                "\"dev_mode\": 0.0, \"release\": 1.0",
                1,
            );
            assert_ne!(older, text, "the level has the globals this edits");
            data = older.into_bytes();
        }
        writer
            .add(&entry.name, data, entry.is_compressed())
            .unwrap();
    }
    writer.write(old.join(&base_name)).unwrap();

    // The patch over the old release holds the level and nothing else.
    let said = package(&dir.join("new"), &["--patch", old.to_str().unwrap()]);
    let patch_dir = dir.join("new/patch");
    let patched = ackee_project::launcher::LauncherConfig::load(&patch_dir.join("game.toml"))
        .unwrap_or_else(|e| panic!("{e}: {said}"));
    assert_eq!(patched.game.pack.as_deref(), Some(base_name.as_str()));
    let patch_name = patched.game.packs.last().unwrap().clone();
    assert_eq!(
        patched.game.packs,
        [
            "breachline_rust_sounds.ackpak".to_owned(),
            patch_name.clone()
        ],
        "the sounds' chunk is untouched and the patch goes over it"
    );
    let patch = read(&patch_dir.join(&patch_name));
    let names: Vec<(&str, bool)> = patch
        .entries()
        .map(|e| (e.name.as_str(), e.is_removed()))
        .collect();
    assert_eq!(names, [("level.ron", false)], "only what changed");
    let shown = |packs: &[Pack]| -> Vec<(String, Vec<u8>)> {
        layers::layered(packs)
            .into_iter()
            .map(|(name, (index, _))| {
                let data = packs[index].read(&name).unwrap().unwrap();
                (name, data)
            })
            .collect()
    };
    let old_and_patch = [
        read(&old.join(&base_name)),
        read(&old.join("breachline_rust_sounds.ackpak")),
        read(&patch_dir.join(&patch_name)),
    ];
    let now = [
        read(&full.join(&base_name)),
        read(&full.join("breachline_rust_sounds.ackpak")),
    ];
    assert_eq!(
        shown(&old_and_patch),
        shown(&now),
        "patched, it is the new release"
    );

    if !real_player.is_file() {
        eprintln!("skipping the patched run: build ackee_player to include it");
        return;
    }
    // The patched release, as a store lays it out: the old release with the patch's files over
    // it. It runs, from the patch's level.
    for entry in std::fs::read_dir(&patch_dir).unwrap() {
        let path = entry.unwrap().path();
        std::fs::copy(&path, old.join(path.file_name().unwrap())).unwrap();
    }
    let user = dir.join("user");
    let run = |name: &str| {
        let report = dir.join(format!("{name}.json"));
        let exe = old.join(format!("breachline_rust{}", std::env::consts::EXE_SUFFIX));
        let output = Command::new(&exe)
            .args(["--simulate", "--frames", "20", "--save-dir"])
            .arg(dir.join("saves"))
            .arg("--report")
            .arg(&report)
            .env("APPDATA", &user)
            .env("XDG_DATA_HOME", &user)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
        std::fs::read_to_string(&report).unwrap()
    };
    let report = run("patched");
    assert!(report.contains("\"Player\""), "{report}");
    assert!(
        !report.contains("\"release\""),
        "the patch's level: {report}"
    );

    // A mod in the player's load order is mounted over the patched release.
    let mods = user.join(&patched.game.name).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    let level = String::from_utf8(
        shown(&old_and_patch)
            .into_iter()
            .find(|(name, _)| name == "level.ron")
            .unwrap()
            .1,
    )
    .unwrap();
    let mut writer = PackWriter::new();
    writer
        .add(
            "level.ron",
            level
                .replacen("\"dev_mode\": 0.0", "\"dev_mode\": 0.0, \"modded\": 1.0", 1)
                .into_bytes(),
            false,
        )
        .unwrap();
    writer.write(mods.join("modded.ackpak")).unwrap();
    std::fs::write(
        mods.join("load_order.txt"),
        "# Mine.\nmodded.ackpak\nmissing.ackpak\n",
    )
    .unwrap();
    let report = run("modded");
    assert!(
        report.contains("\"modded\": 1"),
        "the mod's level: {report}"
    );
}

/// `ackee strings export` and `import` (Phase 70f): a locale's strings go out to translators
/// as PO and as XLIFF, and what they translated comes back into its table.
#[test]
fn strings_go_to_translators_and_come_back() {
    let dir = scratch("strings_exchange");
    std::fs::create_dir_all(dir.join("assets/strings")).unwrap();
    std::fs::write(
        dir.join("ackee.toml"),
        "[project]\nname = \"words\"\nlanguage = \"rust\"\n\n[game]\nscene = \"assets/level.ron\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("assets/strings/en.ron"),
        "{ \"menu.start\": \"Start\", \"coins\": (one: \"{count} coin\", other: \"{count} coins\") }",
    )
    .unwrap();
    let out = ackee(&["strings", "export", "--locale", "pl"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("2 keys to translate"), "{}", text(&out));
    let po = dir.join("translations/pl.po");
    let exported = std::fs::read_to_string(&po).unwrap();
    assert!(
        exported.contains("msgstr[3] \"\""),
        "Polish has four forms: {exported}"
    );
    // A translator fills it in.
    let translated = exported
        .replace(
            "msgid \"Start\"\nmsgstr \"\"",
            "msgid \"Start\"\nmsgstr \"Rozpocznij\"",
        )
        .replace(
            "msgstr[0] \"\"\nmsgstr[1] \"\"\nmsgstr[2] \"\"\nmsgstr[3] \"\"",
            "msgstr[0] \"{count} moneta\"\nmsgstr[1] \"{count} monety\"\nmsgstr[2] \"{count} monet\"\nmsgstr[3] \"{count} monety\"",
        );
    std::fs::write(&po, translated).unwrap();
    let out = ackee(&["strings", "import", "--file", "translations/pl.po"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("2 translations"), "{}", text(&out));
    let table = std::fs::read_to_string(dir.join("assets/strings/pl.ron")).unwrap();
    assert!(
        table.contains("Rozpocznij") && table.contains("{count} monet"),
        "{table}"
    );
    // XLIFF the same way: Polish is now fully translated.
    let out = ackee(
        &["strings", "export", "--locale", "pl", "--format", "xliff"],
        &dir,
    );
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("0 keys to translate"), "{}", text(&out));
    let xliff = std::fs::read_to_string(dir.join("translations/pl.xlf")).unwrap();
    assert!(xliff.contains("<target>Rozpocznij</target>"), "{xliff}");
    let out = ackee(
        &["strings", "import", "--file", "translations/pl.xlf"],
        &dir,
    );
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        std::fs::read_to_string(dir.join("assets/strings/pl.ron")).unwrap(),
        table,
        "importing what was exported changes nothing"
    );
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name() == "saves" {
            continue;
        }
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// `ackee assets` and the incremental cook (Phase 73): find, move with a redirect, validate,
/// fix the redirect, and a second cook that cooks nothing.
#[test]
fn assets_command_and_an_incremental_cook() {
    let dir = scratch("assets");
    copy_tree(&repo().join("samples/demo_assets"), &dir.join("assets"));
    std::fs::write(
        dir.join("ackee.toml"),
        "[project]\nname = \"assets_demo\"\nlanguage = \"rust\"\n\n[game]\nscene = \"assets/level.ron\"\ninput = \"assets/input.ron\"\n",
    )
    .unwrap();
    let project = dir.to_str().unwrap();

    let out = ackee(
        &["assets", "find", project, "--type", "Texture", "--json"],
        &dir,
    );
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("\"textures/grid.png\""),
        "{}",
        text(&out)
    );

    let out = ackee(
        &[
            "assets",
            "move",
            project,
            "--asset",
            "textures/grid.png",
            "--to",
            "art/grid.png",
        ],
        &dir,
    );
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("left 1 redirect"), "{}", text(&out));
    assert!(dir.join("assets/textures/grid.png.redirect.ron").is_file());
    let level = std::fs::read_to_string(dir.join("assets/level.ron")).unwrap();
    assert!(level.contains("\"art/grid.png\""));

    let out = ackee(
        &["assets", "dependents", project, "--asset", "art/grid.png"],
        &dir,
    );
    assert!(text(&out).contains("level.ron"), "{}", text(&out));
    let out = ackee(&["assets", "validate", project], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let out = ackee(&["assets", "fix-redirects", project], &dir);
    assert!(text(&out).contains("removed 1 redirect"), "{}", text(&out));
    assert!(!dir.join("assets/textures/grid.png.redirect.ron").exists());

    let pack = dir.join("demo.ackpak");
    let out = ackee(&["cook", project, "--out", pack.to_str().unwrap()], &dir);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("0 from the cache"), "{}", text(&out));
    let first = std::fs::read(&pack).unwrap();
    let out = ackee(&["cook", project, "--out", pack.to_str().unwrap()], &dir);
    assert!(text(&out).contains("cache: 0 cooked"), "{}", text(&out));
    assert_eq!(std::fs::read(&pack).unwrap(), first, "byte for byte");
    let out = ackee(&["assets", "size", project, "--asset", "level.ron"], &dir);
    assert!(text(&out).contains("video memory"), "{}", text(&out));
    let first_line = text(&out).lines().next().unwrap_or_default().to_owned();
    assert!(
        !first_line.contains("estimated"),
        "a cook measured it: {}",
        text(&out)
    );
}

/// Phase 88b: `ackee package --server --target linux` for a graph game, which has no module and
/// so packages from any machine, given a Linux server (here a stand-in ELF file).
#[test]
fn a_graph_games_linux_server_packages_with_its_container_unit_and_fleet() {
    let dir = scratch("linux_server");
    let out = ackee(&["new", "arena_graph", "--lang", "graph"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("arena_graph");
    std::fs::write(
        project.join("level.ron"),
        "(entities: [(name: Some(\"Spinner\"), components: [(type: \"Rotator\")])])",
    )
    .unwrap();
    let manifest = std::fs::read_to_string(project.join("ackee.toml")).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        format!("{manifest}\n[game]\nscene = \"level.ron\"\n"),
    )
    .unwrap();
    // An x86-64 Linux executable's header, then the bytes a server built with audio has.
    let mut elf = vec![0u8; 64];
    elf[..4].copy_from_slice(b"\x7fELF");
    elf[4] = 2;
    elf[5] = 1;
    elf[18] = 62;
    elf.extend_from_slice(b"\0libasound.so.2\0");
    let server = dir.join("ackee_server_linux");
    std::fs::write(&server, &elf).unwrap();

    let package = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ackee"))
            .args(["package", "arena_graph", "--server", "--target", "linux"])
            .args(extra)
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    // Without --server, with a module, or with a Windows program it refuses.
    let out = Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(["package", "arena_graph", "--target", "linux"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        !out.status.success() && text(&out).contains("add --server"),
        "{}",
        text(&out)
    );
    let windows = dir.join("not_linux.exe");
    std::fs::write(
        &windows,
        b"MZ\x90\x00 a Windows program and some more bytes",
    )
    .unwrap();
    let out = package(&["--server-exe", windows.to_str().unwrap()]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("not an x86-64 Linux binary"),
        "{}",
        text(&out)
    );

    let out = package(&[
        "--server-exe",
        server.to_str().unwrap(),
        "--build-id",
        "arena-1",
    ]);
    assert!(out.status.success(), "{}", text(&out));
    let package_dir = project.join("dist/arena_graph_server_linux");
    for file in [
        "arena_graph_server",
        "arena_graph.ackpak",
        "server.toml",
        "Dockerfile",
        ".dockerignore",
        "arena_graph-server.service",
        "agones/fleet.yaml",
        "README-server.txt",
        "THIRD-PARTY-NOTICES.txt",
        "graphs/arena_graph/Rotator.graph.ron",
    ] {
        assert!(package_dir.join(file).is_file(), "missing {file}");
    }
    assert_eq!(
        std::fs::read(package_dir.join("arena_graph_server")).unwrap(),
        elf
    );
    let config = std::fs::read_to_string(package_dir.join("server.toml")).unwrap();
    assert!(config.contains("listen = \"0.0.0.0:7777\""), "{config}");
    assert!(config.contains("status = \"0.0.0.0:7778\""), "{config}");
    assert!(config.contains("build_id = \"arena-1\""), "{config}");
    let dockerfile = std::fs::read_to_string(package_dir.join("Dockerfile")).unwrap();
    assert!(
        dockerfile.contains("libasound2"),
        "the server links ALSA: {dockerfile}"
    );
    assert!(dockerfile.contains("arena_graph-server:arena-1"));
    // Packaging again over the package replaces it.
    let out = package(&["--server-exe", server.to_str().unwrap()]);
    assert!(out.status.success(), "{}", text(&out));
}
