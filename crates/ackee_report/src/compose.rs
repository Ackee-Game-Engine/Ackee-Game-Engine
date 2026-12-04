//! A report put together from a snapshot of the run, and written to its own directory —
//! the same in the game (a panic, a lost device) and in the native crash monitor.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::context::Snapshot;
use crate::report::{
    EngineInfo, GameInfo, PanicInfo, REPORT_FILE, Report, ReportKind, RunInfo, SCHEMA,
};
use crate::system::SystemInfo;

/// `text` with the player's home directory written as `~`: log lines name the save
/// directory, and on most machines the home directory's name is the player's.
pub(crate) fn scrub_home(text: &str) -> String {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .ok()
        .filter(|home| home.len() > 3);
    match home {
        Some(home) => text
            .replace(&home, "~")
            .replace(&home.replace('\\', "/"), "~"),
        None => text.to_owned(),
    }
}

pub(crate) fn compose(
    kind: ReportKind,
    run: Snapshot,
    panic: Option<PanicInfo>,
    detail: Option<String>,
    log_tail: &[String],
    time: SystemTime,
) -> Report {
    Report {
        schema: SCHEMA,
        kind,
        time: ackee_core::log::rfc3339(time),
        game: GameInfo {
            name: if run.game.is_empty() {
                "unknown".to_owned()
            } else {
                run.game
            },
            version: run.game_version,
            build: run.build,
        },
        engine: EngineInfo {
            version: crate::ENGINE_VERSION.to_owned(),
            commit: crate::ENGINE_COMMIT.to_owned(),
            abi_minor: run.abi_minor,
        },
        run: RunInfo {
            uptime_secs: run.uptime_secs,
            frame: run.frame,
            scene: run.scene,
            modules: run.modules,
            caught_panics: run.caught_panics,
            recent_panics: run.recent_panics,
        },
        system: SystemInfo::current(),
        gpu: run.gpu,
        panic,
        detail: detail.map(|detail| scrub_home(&detail)),
        log_tail: log_tail.iter().map(|line| scrub_home(line)).collect(),
        gpu_breadcrumbs: run.gpu_breadcrumbs,
    }
}

/// A new directory for one crash under `root`, named by the time.
pub(crate) fn crash_dir(root: &Path, time: SystemTime) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(root)?;
    let stamp = ackee_core::log::file_stamp(time);
    let mut dir = root.join(&stamp);
    let mut n = 1;
    // Claimed with `create_dir`, which fails if the name is taken: the game and its crash
    // monitor are two processes, and a check before creating would let both take one name.
    loop {
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                dir = root.join(format!("{stamp}-{n}"));
                n += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Writes `report.json` into `dir`.
pub(crate) fn write_into(dir: &Path, report: &Report) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(report).map_err(std::io::Error::other)?;
    std::fs::write(dir.join(REPORT_FILE), json)
}

/// The last `lines` lines of a log file, or none if it cannot be read. Only the crash monitor
/// reads one, and iOS has no monitor.
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn log_file_tail(path: &Path, lines: usize) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..]
        .iter()
        .map(|line| (*line).to_owned())
        .collect()
}
