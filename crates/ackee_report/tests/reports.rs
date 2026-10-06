//! The hook and the guard, in a process of their own: the panic hook is process-wide.

use std::path::{Path, PathBuf};

use ackee_core::log::LogBuffer;
use ackee_report::{GpuInfo, REPORT_FILE, Report, ReportKind, Settings};

fn crash_dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("ackee-report-tests");
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn read(dir: &Path) -> Report {
    let json = std::fs::read_to_string(dir.join(REPORT_FILE)).expect("the report was written");
    serde_json::from_str(&json).expect("the report parses")
}

fn reports_in(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |entries| entries.count())
}

/// One test, because every step shares the process's hook and counters.
#[test]
fn caught_panics_are_counted_and_a_panic_that_ends_the_run_is_reported() {
    let dir = crash_dir();
    let log = LogBuffer::new(3);
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .expect("a home directory");
    for line in ["one", "two", "three"] {
        log.push(line);
    }
    log.push(format!("saved to {home}/saves"));
    assert!(ackee_report::install(Settings {
        dir: dir.clone(),
        log: Some(log),
        log_file: None,
    }));
    assert!(
        !ackee_report::install(Settings {
            dir: dir.join("elsewhere"),
            log: None,
            log_file: None,
        }),
        "installed once"
    );
    ackee_report::set_game("Report Test", Some("1.2.3"));
    ackee_report::set_abi_minor(21);
    ackee_report::set_scene(Some("levels/mine.ron"));
    ackee_report::set_modules(vec!["mine (Rust)".to_owned()]);
    ackee_report::set_frame(4321);
    ackee_report::set_gpu(GpuInfo {
        adapter: "Test GPU".to_owned(),
        tier: "full".to_owned(),
        ..Default::default()
    });

    // A run that ends normally writes nothing.
    assert_eq!(ackee_report::run_guarded(|| 7).unwrap(), 7);
    // A panic something catches -- a module's, at the ABI boundary -- writes nothing either.
    let caught = std::panic::catch_unwind(|| panic!("a module's mistake"));
    assert!(caught.is_err());
    assert_eq!(reports_in(&dir), 0, "a caught panic is not a crash");

    // A panic that ends the run, raised on a worker and carried to the guard as the pool and
    // the render thread carry theirs.
    let crash = ackee_report::run_guarded(|| {
        let worker = std::thread::Builder::new()
            .name("render".to_owned())
            .spawn(|| -> () { panic!("the frame could not be drawn") })
            .unwrap();
        if let Err(payload) = worker.join() {
            std::panic::resume_unwind(payload);
        }
    })
    .expect_err("the run panicked");
    assert_eq!(crash.message, "the frame could not be drawn");
    let report = read(crash.report.as_deref().expect("a report"));
    assert_eq!(report.schema, ackee_report::SCHEMA);
    assert_eq!(report.kind, ReportKind::Panic);
    let panic = report.panic.expect("the panic");
    assert_eq!(panic.message, "the frame could not be drawn");
    assert_eq!(panic.thread, "render");
    assert!(
        panic
            .location
            .as_deref()
            .is_some_and(|l| l.contains("reports.rs")),
        "{:?}",
        panic.location
    );
    assert!(!panic.backtrace.is_empty());
    assert_eq!(report.game.name, "Report Test");
    assert_eq!(report.game.version.as_deref(), Some("1.2.3"));
    assert_eq!(report.engine.abi_minor, Some(21));
    assert_eq!(report.engine.version, ackee_report::ENGINE_VERSION);
    assert_eq!(report.run.frame, 4321);
    assert_eq!(report.run.scene.as_deref(), Some("levels/mine.ron"));
    assert_eq!(report.run.modules, ["mine (Rust)"]);
    assert_eq!(report.run.caught_panics, 1);
    assert_eq!(report.run.recent_panics.len(), 1);
    assert!(report.run.recent_panics[0].starts_with("a module's mistake"));
    assert_eq!(
        report.gpu.map(|gpu| gpu.adapter).as_deref(),
        Some("Test GPU")
    );
    assert_eq!(
        report.log_tail,
        ["two", "three", "saved to ~/saves"],
        "the log's last lines, without the player's home directory"
    );
    assert_eq!(report.system.os, std::env::consts::OS);

    // A lost device is reported without a panic, beside the first report.
    let lost = ackee_report::write_report(ReportKind::DeviceLost, Some("the driver reset"))
        .expect("a report");
    let report = read(&lost);
    assert_eq!(report.kind, ReportKind::DeviceLost);
    assert_eq!(report.detail.as_deref(), Some("the driver reset"));
    assert!(report.panic.is_none());
    assert_eq!(report.run.caught_panics, 2, "both panics so far");
    assert_eq!(reports_in(&dir), 2);
}
