//! The player's log file and crash reports (Phase 29a and 29b), from the outside:
//! `--crash-test` crashes once the reporter is set up, as a game's own crash would.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn a_crash_leaves_a_report_and_the_run_a_log() {
    let saves = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("player-crash-report");
    let _ = std::fs::remove_dir_all(&saves);
    let output = Command::new(env!("CARGO_BIN_EXE_ackee_player"))
        .args([
            "--crash-test",
            "panic",
            "--title",
            "Crash Test",
            "--save-dir",
        ])
        .arg(&saves)
        .output()
        .expect("the player runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "a crash fails the run");
    assert!(stderr.contains("the game crashed"), "{stderr}");
    assert!(stderr.contains("a report is in"), "{stderr}");

    // A loose run keeps its reports and logs in its save directory.
    let reports: Vec<PathBuf> = std::fs::read_dir(saves.join("crashes"))
        .expect("a crash directory")
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(reports.len(), 1);
    let json = std::fs::read_to_string(reports[0].join("report.json")).unwrap();
    let report: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(report["kind"], "panic");
    assert_eq!(report["game"]["name"], "Crash Test");
    assert_eq!(
        report["panic"]["message"],
        "a crash test asked for with --crash-test panic"
    );
    assert_eq!(report["panic"]["thread"], "main");
    assert!(report["system"]["memory_mib"].as_u64().unwrap() > 0);

    // A windowed run (this one would have been) writes a log file.
    let logs = std::fs::read_dir(saves.join("logs"))
        .expect("a log directory")
        .count();
    assert_eq!(logs, 1);
}

#[test]
fn a_headless_run_writes_no_log_file() {
    let saves = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("player-crash-report-headless");
    let _ = std::fs::remove_dir_all(&saves);
    let output = Command::new(env!("CARGO_BIN_EXE_ackee_player"))
        .args(["--crash-test", "panic", "--simulate", "--save-dir"])
        .arg(&saves)
        .output()
        .expect("the player runs");
    assert!(!output.status.success());
    assert!(saves.join("crashes").is_dir(), "a crash is still reported");
    assert!(!saves.join("logs").exists(), "but no log file is written");
}

/// The one crash directory under `crashes`, once its report is there: the native monitor is
/// another process and may still be writing when the game's own process has gone.
fn native_report(saves: &Path) -> PathBuf {
    let started = Instant::now();
    loop {
        let found = std::fs::read_dir(saves.join("crashes"))
            .ok()
            .and_then(|mut entries| entries.next())
            .and_then(Result::ok)
            .map(|entry| entry.path())
            .filter(|dir| dir.join("report.json").is_file());
        if let Some(dir) = found {
            return dir;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "no report under {}",
            saves.display()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn native_crash(kind: &str, code: u32, meaning: &str) {
    let saves = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("player-crash-{kind}"));
    let _ = std::fs::remove_dir_all(&saves);
    let output = Command::new(env!("CARGO_BIN_EXE_ackee_player"))
        .args([
            "--crash-test",
            kind,
            "--title",
            "Native Crash",
            "--save-dir",
        ])
        .arg(&saves)
        .output()
        .expect("the player runs");
    assert!(!output.status.success(), "a fault ends the run");

    let dir = native_report(&saves);
    let json = std::fs::read_to_string(dir.join("report.json")).unwrap();
    let report: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(report["kind"], "native");
    assert_eq!(
        report["game"]["name"], "Native Crash",
        "the monitor heard the context"
    );
    assert!(report["panic"].is_null());
    if cfg!(windows) {
        let detail = report["detail"].as_str().unwrap();
        assert_eq!(detail, format!("exception 0x{code:08X} ({meaning})"));
    }
    let tail = report["log_tail"].as_array().unwrap();
    assert!(
        tail.iter()
            .any(|line| line.as_str().unwrap().contains("logging to a file")),
        "the monitor read the log file: {tail:?}"
    );

    // The minidump reads, and says what happened and on which thread.
    let dump = minidump::Minidump::read_path(dir.join("minidump.dmp")).expect("a minidump");
    let exception: minidump::MinidumpException = dump.get_stream().expect("an exception");
    let threads: minidump::MinidumpThreadList = dump.get_stream().expect("the threads");
    let crashed = exception.get_crashing_thread_id();
    assert!(
        threads
            .threads
            .iter()
            .any(|thread| thread.raw.thread_id == crashed),
        "the faulting thread is in the dump"
    );
    if cfg!(windows) {
        assert_eq!(exception.raw.exception_record.exception_code, code);
    }
}

#[test]
fn a_native_fault_leaves_a_minidump_and_a_report() {
    native_crash("native", 0xC000_0005, "access violation");
}

#[test]
fn a_stack_overflow_leaves_a_minidump_and_a_report() {
    native_crash("stack-overflow", 0xC000_00FD, "stack overflow");
}
