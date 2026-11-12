//! The editor's side of the Ackee Launcher (Phase 93h), from outside the crate: the program
//! started with nothing to open, and a saved scene's picture for the launcher's card.
//!
//! The lock and the watch for the launcher's request are tested where they live, in
//! `src/launcher.rs`, without a window.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use ackee_editor::project_picture;
use ackee_editor_core::EditorOptions;
use ackee_engine::core::log::LogBuffer;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn scratch(name: &str) -> PathBuf {
    let dir = root()
        .join("target/ackee-test-scratch/editor-launcher")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            // What another run of the editor left in the sample is not the sample.
            if entry.file_name() != ".ackee" && entry.file_name() != "saves" {
                copy_dir(&entry.path(), &target);
            }
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A program that does nothing but say it was started, in a file beside itself: what the
/// test names as the launcher, so that no window opens.
fn stand_in(dir: &Path) -> (PathBuf, PathBuf) {
    let started = dir.join("started.txt");
    #[cfg(windows)]
    let program = {
        let program = dir.join("stand_in_launcher.cmd");
        std::fs::write(
            &program,
            "@echo off\r\necho started %*> \"%~dp0started.txt\"\r\n",
        )
        .unwrap();
        program
    };
    #[cfg(not(windows))]
    let program = {
        use std::os::unix::fs::PermissionsExt;
        let program = dir.join("stand_in_launcher.sh");
        std::fs::write(
            &program,
            "#!/bin/sh\necho \"started $*\" > \"$(dirname \"$0\")/started.txt\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    };
    (program, started)
}

/// 93h's test: the editor with no arguments starts the launcher and exits.
#[test]
fn the_editor_with_no_arguments_starts_the_launcher_and_exits() {
    let dir = scratch("no_arguments");
    let (launcher, started) = stand_in(&dir);

    let began = Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_ackee_editor"))
        .env(ackee_editor::launcher::LAUNCHER_ENV, &launcher)
        // Somewhere with no project and no scene in it: nothing here is opened either way.
        .current_dir(&dir)
        .output()
        .expect("the editor starts");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "exit {}: {said}", output.status);
    assert!(
        !said.contains("first frame presented"),
        "the editor opened a window instead of leaving: {said}"
    );
    // It does not wait for the launcher, so the launcher may still be on its way up.
    let deadline = Instant::now() + Duration::from_secs(30);
    while !started.is_file() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let record = std::fs::read_to_string(&started)
        .unwrap_or_else(|e| panic!("the launcher was never started ({e}): {said}"));
    assert_eq!(
        record.trim(),
        "started",
        "the launcher is given no arguments"
    );
    // Leaving is quick: no GPU device, no window, no project.
    assert!(
        began.elapsed() < Duration::from_secs(30),
        "{:?}",
        began.elapsed()
    );
    // And nothing was opened where it ran: no project's folder was made or touched.
    assert!(!dir.join(".ackee").exists());
}

/// `--version` is what `ackee doctor` asks every program of the engine. It is answered
/// before the start is decided: asking the editor its version must not open a launcher.
#[test]
fn the_version_is_answered_before_anything_is_started() {
    let dir = scratch("version");
    let (launcher, started) = stand_in(&dir);
    let output = Command::new(env!("CARGO_BIN_EXE_ackee_editor"))
        .arg("--version")
        .env(ackee_editor::launcher::LAUNCHER_ENV, &launcher)
        .current_dir(&dir)
        .output()
        .expect("the editor starts");
    assert!(output.status.success());
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(said.starts_with("ackee_editor "), "{said}");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!started.exists(), "`--version` started the launcher");
}

/// Opens a copy of the graph demo with no window, saves its scene, and returns the picture
/// the save left for the launcher. `None` skips the test: no GPU here.
fn saved_picture(name: &str) -> Option<Vec<u8>> {
    let dir = scratch(name);
    copy_dir(
        &root().join("samples/demo_assets"),
        &dir.join("demo_assets"),
    );
    copy_dir(&root().join("samples/demo_graph"), &dir.join("demo_graph"));
    let project = dir.join("demo_graph");
    let options = EditorOptions {
        project: Some(project.clone()),
        ..Default::default()
    };
    let saved = ackee_editor::screenshot(options, [1280, 720], 3, LogBuffer::new(100), |app| {
        assert!(!project.join(project_picture::FILE).exists());
        app.save();
    });
    match saved {
        Ok(_) => {}
        Err(error)
            if error.contains("no suitable GPU adapter")
                && std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
        {
            eprintln!("skipping GPU test: {error}");
            return None;
        }
        Err(error) => panic!("{error}"),
    }
    let picture = std::fs::read(project.join(project_picture::FILE))
        .expect("saving the scene left the project's picture");
    // The scene itself was saved, where the project keeps it.
    assert!(dir.join("demo_assets/level.ron").is_file());
    // Nothing half-written is left beside it.
    let beside: Vec<String> = std::fs::read_dir(project.join(".ackee"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("partial"))
        .collect();
    assert!(beside.is_empty(), "{beside:?}");
    Some(picture)
}

/// 93h's test: saving a scene writes a thumbnail under a size limit, and writes the same
/// bytes for the same scene.
#[test]
fn saving_a_scene_writes_the_projects_picture_the_same_each_time() {
    let Some(first) = saved_picture("picture_first") else {
        return;
    };
    if let Some(out) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        std::fs::write(
            PathBuf::from(out).join("editor_project_picture.png"),
            &first,
        )
        .unwrap();
    }
    let picture = image::load_from_memory_with_format(&first, image::ImageFormat::Png)
        .expect("a PNG")
        .to_rgb8();
    let (width, height) = picture.dimensions();
    assert!(
        width.max(height) <= project_picture::LONGEST_SIDE,
        "{width} by {height}"
    );
    // The scene view of a 1280 by 720 editor is wider than it is tall, and not a sliver.
    assert!(width > height && height > 100, "{width} by {height}");
    assert!(
        first.len() < 1024 * 1024,
        "{} bytes is no thumbnail",
        first.len()
    );
    // It shows the lit, textured level, not one flat color.
    let colors: std::collections::HashSet<[u8; 3]> = picture
        .enumerate_pixels()
        .filter(|(x, y, _)| x % 7 == 0 && y % 7 == 0)
        .map(|(_, _, pixel)| pixel.0)
        .collect();
    assert!(colors.len() > 60, "only {} colors", colors.len());

    let second = saved_picture("picture_second").expect("the GPU was there a moment ago");
    assert!(
        first == second,
        "the same scene saved twice gave different pictures ({} and {} bytes)",
        first.len(),
        second.len()
    );
}
