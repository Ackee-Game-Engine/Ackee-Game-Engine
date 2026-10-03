//! The panic hook, the guard around a run, and writing a report from the game.

use std::any::Any;
use std::backtrace::Backtrace;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, PanicHookInfo};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::SystemTime;

use ackee_core::log::LogBuffer;

use crate::compose::{compose, crash_dir, write_into};
use crate::report::{PanicInfo, ReportKind};

/// How many caught panics a report lists.
const RECENT: usize = 5;

/// Where reports go, and the log lines they carry.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// The crash directory: each report is written to `<dir>/<time, UTC>/report.json`.
    pub dir: PathBuf,
    /// The log's most recent lines (from `ackee_core::log::init_game`).
    pub log: Option<LogBuffer>,
    /// This run's log file, if it has one: the native crash monitor, which cannot read the
    /// game's memory, takes the log's last lines from it.
    pub log_file: Option<PathBuf>,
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
/// The report directories this process wrote, which wait for the next start rather than being
/// sent now. Kept by name, not told apart by time: a file's modified time on Windows comes from
/// a coarser clock than `SystemTime::now`, so a report written just after sending was
/// configured could read as older than that and be taken for an earlier run's.
static WRITTEN_THIS_RUN: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Whether this process wrote the report directory `dir` (see [`WRITTEN_THIS_RUN`]).
pub(crate) fn written_this_run(dir: &std::path::Path) -> bool {
    WRITTEN_THIS_RUN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .any(|written| written == dir)
}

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

pub(crate) fn settings() -> Option<&'static Settings> {
    SETTINGS.get()
}

pub(crate) fn log_file() -> Option<PathBuf> {
    SETTINGS
        .get()
        .and_then(|settings| settings.log_file.clone())
}

/// How many panics have been raised, and the last few, oldest first.
pub(crate) fn panics() -> (u64, Vec<String>) {
    (
        PANICS.load(Ordering::Relaxed),
        lock(&RECENT_PANICS).iter().cloned().collect(),
    )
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
    // Only the counts, never the context's lock: a panic can be raised while it is held.
    let (count, recent) = panics();
    crate::native::panics_changed(count, &recent);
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
            let report = write(ReportKind::Panic, panic, None);
            Err(Crash { message, report })
        }
    }
}

/// Writes a report of something other than a panic — a lost device — and returns its
/// directory, or `None` if [`install`] has not run or the disk refused.
pub fn write_report(kind: ReportKind, detail: Option<&str>) -> Option<PathBuf> {
    #[cfg(not(target_arch = "wasm32"))]
    if kind == ReportKind::DeviceLost {
        crate::telemetry::telemetry_device_lost();
    }
    write(kind, None, detail.map(str::to_owned))
}

fn write(kind: ReportKind, panic: Option<PanicInfo>, detail: Option<String>) -> Option<PathBuf> {
    let settings = SETTINGS.get()?;
    let now = SystemTime::now();
    let mut run = crate::context::snapshot();
    if panic.is_some() {
        // The panic this report is about was counted with the caught ones; it is the newest.
        run.caught_panics = run.caught_panics.saturating_sub(1);
        run.recent_panics.pop();
    }
    let log_tail = settings
        .log
        .as_ref()
        .map(LogBuffer::lines)
        .unwrap_or_default();
    let report = compose(kind, run, panic, detail, &log_tail, now);
    let written = crash_dir(&settings.dir, now).and_then(|dir| {
        write_into(&dir, &report)?;
        Ok(dir)
    });
    match written {
        Ok(dir) => {
            WRITTEN_THIS_RUN
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(dir.clone());
            Some(dir)
        }
        Err(error) => {
            eprintln!(
                "could not write a crash report under `{}`: {error}",
                settings.dir.display()
            );
            None
        }
    }
}
