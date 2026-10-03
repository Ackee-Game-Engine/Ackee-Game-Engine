//! The panic hook, the guard around a run, and writing a report.

use std::any::Any;
use std::backtrace::Backtrace;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, PanicHookInfo};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::SystemTime;

use ackee_core::log::LogBuffer;

use crate::context::{context, frame, uptime_secs};
use crate::report::{
    EngineInfo, GameInfo, PanicInfo, REPORT_FILE, Report, ReportKind, RunInfo, SCHEMA,
};
use crate::system::SystemInfo;

/// How many caught panics a report lists.
const RECENT: usize = 5;

/// Where reports go, and the log lines they carry.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The crash directory: each report is written to `<dir>/<time, UTC>/report.json`.
    pub dir: PathBuf,
    /// The log's most recent lines (from `ackee_core::log::init_game`).
    pub log: Option<LogBuffer>,
}

/// A run that ended in a panic ([`run_guarded`]).
#[derive(Debug)]
pub struct Crash {
    pub message: String,
    /// The report's directory, if it could be written.
    pub report: Option<PathBuf>,
}

/// The last panic, kept with its backtrace unresolved: resolving symbols is the slow part,
/// and only a panic that ends the run needs it.
struct Recorded {
    message: String,
    location: Option<String>,
    thread: String,
    backtrace: Backtrace,
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();
static LAST: Mutex<Option<Recorded>> = Mutex::new(None);
static PANICS: AtomicU64 = AtomicU64::new(0);
static RECENT_PANICS: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Sets the panic hook and where reports go. The hook records each panic and then runs the
/// hook that was there before (the default prints the panic). Once per process: a second call
/// changes nothing and returns `false`.
pub fn install(settings: Settings) -> bool {
    if SETTINGS.set(settings).is_err() {
        return false;
    }
    crate::context::mark_start();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        record(info);
        previous(info);
    }));
    true
}

/// Whether [`install`] has run, so reports have somewhere to go.
pub fn installed() -> bool {
    SETTINGS.get().is_some()
}

fn payload_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "a panic with a non-string payload".to_owned()
    }
}

fn record(info: &PanicHookInfo<'_>) {
    let message = payload_message(info.payload());
    let location = info
        .location()
        .map(|at| format!("{}:{}:{}", at.file(), at.line(), at.column()));
    let thread = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_owned();
    PANICS.fetch_add(1, Ordering::Relaxed);
    {
        let mut recent = lock(&RECENT_PANICS);
        if recent.len() == RECENT {
            recent.pop_front();
        }
        let at = location.as_deref().unwrap_or("an unknown place");
        recent.push_back(format!("{message} (at {at}, thread {thread})"));
    }
    *lock(&LAST) = Some(Recorded {
        message,
        location,
        thread,
        backtrace: Backtrace::force_capture(),
    });
}

/// `text` with the player's home directory written as `~`: log lines name the save
/// directory, and on most machines the home directory's name is the player's.
fn scrub_home(text: &str) -> String {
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

/// Runs `run`, and if a panic ends it, writes a report from the panic the hook recorded and
/// returns it as a [`Crash`] instead of unwinding further.
pub fn run_guarded<R>(run: impl FnOnce() -> R) -> Result<R, Crash> {
    match std::panic::catch_unwind(AssertUnwindSafe(run)) {
        Ok(value) => Ok(value),
        Err(payload) => {
            let message = payload_message(&*payload);
            let recorded = lock(&LAST).take();
            let panic = recorded.map(|recorded| PanicInfo {
                message: recorded.message,
                location: recorded.location,
                thread: recorded.thread,
                backtrace: recorded.backtrace.to_string(),
            });
            // The panic that ended the run was counted with the caught ones.
            let caught = PANICS.load(Ordering::Relaxed).saturating_sub(1);
            let report = write(ReportKind::Panic, panic, None, caught);
            Err(Crash { message, report })
        }
    }
}

/// Writes a report of something other than a panic — a lost device, a native fault — and
/// returns its directory, or `None` if [`install`] has not run or the disk refused.
pub fn write_report(kind: ReportKind, detail: Option<&str>) -> Option<PathBuf> {
    write(
        kind,
        None,
        detail.map(str::to_owned),
        PANICS.load(Ordering::Relaxed),
    )
}

fn write(
    kind: ReportKind,
    panic: Option<PanicInfo>,
    detail: Option<String>,
    caught_panics: u64,
) -> Option<PathBuf> {
    let settings = SETTINGS.get()?;
    let now = SystemTime::now();
    let mut recent_panics: Vec<String> = lock(&RECENT_PANICS).iter().cloned().collect();
    if panic.is_some() {
        // The newest is the panic this report is about, not one that was caught.
        recent_panics.pop();
    }
    let report = {
        let context = context();
        Report {
            schema: SCHEMA,
            kind,
            time: ackee_core::log::rfc3339(now),
            game: GameInfo {
                name: if context.game.is_empty() {
                    "unknown".to_owned()
                } else {
                    context.game.clone()
                },
                version: context.game_version.clone(),
            },
            engine: EngineInfo {
                version: crate::ENGINE_VERSION.to_owned(),
                commit: crate::ENGINE_COMMIT.to_owned(),
                abi_minor: context.abi_minor,
            },
            run: RunInfo {
                uptime_secs: uptime_secs(),
                frame: frame(),
                scene: context.scene.clone(),
                modules: context.modules.clone(),
                caught_panics,
                recent_panics,
            },
            system: SystemInfo::current(),
            gpu: context.gpu.clone(),
            panic,
            detail: detail.map(|detail| scrub_home(&detail)),
            log_tail: settings
                .log
                .as_ref()
                .map(LogBuffer::lines)
                .unwrap_or_default()
                .iter()
                .map(|line| scrub_home(line))
                .collect(),
        }
    };
    let stamp = ackee_core::log::file_stamp(now);
    let mut dir = settings.dir.join(&stamp);
    let mut n = 1;
    while dir.exists() {
        dir = settings.dir.join(format!("{stamp}-{n}"));
        n += 1;
    }
    let written = std::fs::create_dir_all(&dir).and_then(|()| {
        let json = serde_json::to_string_pretty(&report).map_err(std::io::Error::other)?;
        std::fs::write(dir.join(REPORT_FILE), json)
    });
    match written {
        Ok(()) => Some(dir),
        Err(error) => {
            eprintln!(
                "could not write a crash report to `{}`: {error}",
                dir.display()
            );
            None
        }
    }
}
