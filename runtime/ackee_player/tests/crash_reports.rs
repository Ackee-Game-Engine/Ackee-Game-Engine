//! The player's log file and crash report (Phase 29a), from the outside: `--crash-test panic`
//! panics once the reporter is set up, as a game's own crash would.

use std::path::PathBuf;
use std::process::Command;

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
