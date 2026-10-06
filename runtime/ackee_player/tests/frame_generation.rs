//! Phase 22g: frame generation in the player. The windowed player presents a generated frame
//! between every two it renders, and nothing the game does changes: the same replay writes the
//! same report with it on and off. Headless runs never generate, so a screenshot with it asked
//! for is the screenshot without it.
//!
//! The demo runs as graphs (`samples/demo_graph`), which needs no module built. The windowed
//! test opens a real window for a few seconds, so it is ignored by default: run it with
//! `cargo test -p ackee_player --test frame_generation -- --ignored` on a machine with a display.
//! Both skip (pass with a message) where the player cannot make a renderer, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::{Path, PathBuf};
use std::process::Command;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("ackee_player_frame_generation");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

/// The demo as graphs, replaying its recorded input at a fixed step.
fn demo(frames: u32) -> Command {
    let repo = repo();
    let samples = repo.join("samples");
    let mut command = Command::new(env!("CARGO_BIN_EXE_ackee_player"));
    command
        .arg("--graph")
        .arg(format!(
            "demo_graph={}",
            samples.join("demo_graph/graphs").display()
        ))
        .arg("--scene")
        .arg(samples.join("demo_assets/level.ron"))
        .arg("--input")
        .arg(samples.join("demo_assets/input.ron"))
        .arg("--replay")
        .arg(samples.join("demo_assets/replays/collect.ron"))
        .args(["--frames", &frames.to_string(), "--no-hot-reload", "--mute"])
        .current_dir(&repo);
    command
}

/// Runs the player; `None` (with a message) where it could not make a renderer.
fn run(mut command: Command) -> Option<String> {
    let output = command.output().expect("the player runs");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if !output.status.success() {
        let no_gpu = stderr.contains("adapter") || stderr.contains("surface");
        if no_gpu && std::env::var_os("ACKEE_REQUIRE_GPU").is_none() {
            eprintln!("skipping: the player could not make a renderer:\n{stderr}");
            return None;
        }
        panic!("the player failed:\n{stdout}\n{stderr}");
    }
    Some(stdout)
}

/// `presented N frames (G generated, ...)`, as the player says at the end of a windowed run
/// with a frame limit.
fn presents(stdout: &str) -> (u64, u64, String) {
    let line = stdout
        .lines()
        .find(|line| line.starts_with("presented "))
        .unwrap_or_else(|| panic!("no present count in:\n{stdout}"));
    let numbers: Vec<u64> = line
        .split(|c: char| !c.is_ascii_digit())
        .filter(|word| !word.is_empty())
        .take(2)
        .map(|word| word.parse().unwrap())
        .collect();
    (numbers[0], numbers[1], line.to_owned())
}

/// With frame generation on, the window shows a generated frame between every two rendered
/// ones (the first frame starts the generator over and shows once), and the replay's report is
/// byte for byte the report with it off.
#[test]
#[ignore = "opens a window"]
fn the_window_presents_twice_as_many_frames_and_the_game_is_unchanged() {
    const FRAMES: u64 = 180;
    let mut reports = Vec::new();
    let mut counts = Vec::new();
    for (flag, vsync) in [
        ("--no-frame-generation", false),
        ("--frame-generation", false),
        // With vsync the swapchain paces the two presents.
        ("--frame-generation", true),
    ] {
        let report = scratch(&format!("report{flag}-vsync{vsync}.json"));
        let _ = std::fs::remove_file(&report);
        let mut command = demo(FRAMES as u32);
        command.arg(flag).arg("--report").arg(&report);
        if !vsync {
            command.arg("--no-vsync");
        }
        let Some(stdout) = run(command) else {
            return;
        };
        let (presented, generated, line) = presents(&stdout);
        eprintln!("{flag}, vsync {vsync}: {line}");
        counts.push((presented, generated));
        reports.push(std::fs::read(&report).expect("the report is written"));
    }
    assert_eq!(counts[0], (FRAMES, 0), "frame generation off");
    assert_eq!(
        counts[1],
        (2 * FRAMES - 1, FRAMES - 1),
        "frame generation on"
    );
    assert_eq!(
        counts[2],
        (2 * FRAMES - 1, FRAMES - 1),
        "frame generation on, vsync"
    );
    assert!(
        reports[0] == reports[1],
        "the report changed with frame generation"
    );
    assert!(
        reports[0] == reports[2],
        "the report changed with frame generation and vsync"
    );
}

/// A screenshot run with frame generation asked for writes the screenshot and report it writes
/// without: headless runs never see a generated frame.
#[test]
fn a_headless_screenshot_is_unchanged_by_the_setting() {
    let mut images = Vec::new();
    let mut reports = Vec::new();
    for flag in ["--no-frame-generation", "--frame-generation"] {
        let screenshot = scratch(&format!("screenshot{flag}.png"));
        let report = scratch(&format!("screenshot_report{flag}.json"));
        let mut command = demo(90);
        command
            .arg(flag)
            .arg("--screenshot")
            .arg(&screenshot)
            .args(["--headless-size", "320x180"])
            .arg("--report")
            .arg(&report);
        if run(command).is_none() {
            return;
        }
        images.push(std::fs::read(&screenshot).expect("the screenshot is written"));
        reports.push(std::fs::read(&report).expect("the report is written"));
    }
    assert!(
        images[0] == images[1],
        "the screenshot changed with the setting"
    );
    assert!(
        reports[0] == reports[1],
        "the report changed with the setting"
    );
}

/// `frame generation pacing: real frames at M% of the generated interval (median), W% of them
/// within 10% of half, A% of presents alternating, over N intervals`, as the player says at the
/// end of a windowed run that generated: (M, W, A). `on`: `"frame generation pacing: "`, by when
/// the images were presented, or `"frame generation pacing on the GPU: "`, by when the GPU
/// finished them (which the player says where the GPU timed them).
fn pacing(stdout: &str, on: &str) -> Option<(f64, f64, f64, String)> {
    let line = stdout.lines().find(|line| line.starts_with(on))?.to_owned();
    let numbers: Vec<f64> = line
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .filter(|word| !word.is_empty() && *word != ".")
        .filter_map(|word| word.parse().ok())
        .collect();
    // M, W, 10 (the tolerance's own number), A, N.
    Some((numbers[0], numbers[1], numbers[3], line))
}

/// Phase 23: frame generation's pacing on the render thread. With the window drawing on its
/// render thread (the player's default), generated and real frames alternate, and the real
/// frame reaches the display half-way between two generated ones: its share of the
/// generated-to-generated interval is within a tenth of a half for almost every frame -- held
/// to 60 frames a second, and without a limit, where the frame-generation pass then sets the
/// pace (the demo at its default size), and where the pass is most of the frame (a 2560x1440
/// window: 4K on the development machine's display at 150 %).
/// Judged on the GPU's times, when the GPU finished each image, which is when it could be shown
/// (`docs/perf.md`, *Frame generation's pacing*); where the device keeps no GPU times, on when
/// each was presented. Measured on the RTX 4070: 99 % and more.
///
/// With `ACKEE_DLSS_DIR` set (NVIDIA's libraries and the shim there), the same runs with DLSS
/// Frame Generation, where it can run.
#[test]
#[ignore = "opens a window"]
fn on_the_render_thread_the_real_frame_is_shown_half_way_between_generated_frames() {
    const FRAMES: u32 = 600;
    let dlss = std::env::var_os("ACKEE_DLSS_DIR").is_some_and(|dir| !dir.is_empty());
    let runs: &[(&str, &[&str])] = &[
        ("limit 60", &["--frame-rate-limit", "60"]),
        ("unlimited", &[]),
        ("unlimited, 2560x1440", &["--window-size", "2560x1440"]),
    ];
    for generator in ["FSR 3", "DLSS"] {
        if generator == "DLSS" && !dlss {
            eprintln!("DLSS Frame Generation: ACKEE_DLSS_DIR is not set, not run");
            continue;
        }
        for (name, flags) in runs {
            let mut command = demo(FRAMES);
            command
                .args(["--frame-generation", "--pipelined-rendering", "--no-vsync"])
                .args(*flags);
            if generator == "DLSS" {
                command
                    .env("ACKEE_DLSS", "on")
                    .env("ACKEE_GRAPHICS", "anti_aliasing=4,upscaler_quality=1");
            }
            let Some(stdout) = run(command) else {
                return;
            };
            let (_, _, presented) = presents(&stdout);
            if generator == "DLSS" && !presented.contains("dlss frame generation") {
                eprintln!("{generator}, {name}: DLSS Frame Generation did not run: {presented}");
                continue;
            }
            let on_cpu = pacing(&stdout, "frame generation pacing: ")
                .unwrap_or_else(|| panic!("no pacing in:\n{stdout}"));
            let on_gpu = pacing(&stdout, "frame generation pacing on the GPU: ");
            eprintln!(
                "{generator}, {name}: {presented}\n  presented: {}",
                on_cpu.3
            );
            if let Some(on_gpu) = &on_gpu {
                eprintln!("  on the GPU: {}", on_gpu.3);
            }
            let (median, within, alternating, _) = on_gpu.unwrap_or(on_cpu);
            assert_eq!(
                alternating, 100.0,
                "{generator}, {name}: generated and real frames alternate"
            );
            assert!(
                (median - 50.0).abs() <= 5.0,
                "{generator}, {name}: the real frame at {median}% of the interval"
            );
            assert!(
                within >= 90.0,
                "{generator}, {name}: only {within}% of real frames within 10% of half the \
                 interval"
            );
        }
    }
}
