//! Logging. Engine code uses the re-exported `tracing` macros.

use std::collections::VecDeque;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

pub use tracing::{debug, error, info, trace, warn};

use tracing_subscriber::EnvFilter;

/// The variables a log filter is read from, the first set one winning.
const FILTER_VARIABLES: [&str; 2] = ["ACKEE_LOG", "RUST_LOG"];

/// What is logged: `ACKEE_LOG`, else `RUST_LOG`, in `tracing`'s directive syntax
/// (`warn,ackee_render=debug`), else [`DEFAULT_FILTER`]. A filter that does not parse is
/// reported on stderr and the next one is tried, so a typo never silences the log.
fn filter() -> EnvFilter {
    // `ACKEE_LOG` is `core.log`'s old name (Phase 85b): the console variable, so a value the
    // command line gave it counts too.
    filter_from(|name| match name {
        "ACKEE_LOG" => crate::cvar::text_given("core.log"),
        _ => std::env::var(name).ok(),
    })
}

fn filter_from(var: impl Fn(&str) -> Option<String>) -> EnvFilter {
    for name in FILTER_VARIABLES {
        let Some(directives) = var(name) else {
            continue;
        };
        match EnvFilter::try_new(&directives) {
            Ok(filter) => return filter,
            // The logger is not installed yet, so stderr is the only place to say so.
            Err(error) => eprintln!("ignoring {name}={directives:?}: {error}"),
        }
    }
    EnvFilter::new(DEFAULT_FILTER)
}

/// What is logged when nothing says: `info`, but winit's iOS event loop only for errors. It
/// warns of its own event order every frame there (winit 0.30), which says nothing of the game.
const DEFAULT_FILTER: &str = "info,winit::platform_impl::ios::app_state=error";

/// Installs the default console logger, filtered as `filter` says. Safe to call more than
/// once; later calls (or an already-installed subscriber) are ignored.
pub fn init() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter())
        .with_target(true)
        .try_init();
}

/// Installs a logger that prints to the console and also keeps the most recent lines in
/// memory (for an in-app console such as the editor's). Returns `None` if a logger was
/// already installed.
pub fn init_with_capture(capacity: usize) -> Option<LogBuffer> {
    capture(capacity, Stream::Stdout)
}

/// The same, printing to stderr. `ackee mcp` speaks JSON-RPC on stdout, so a line of logging
/// there would corrupt the protocol.
pub fn init_with_capture_to_stderr(capacity: usize) -> Option<LogBuffer> {
    capture(capacity, Stream::Stderr)
}

fn capture(capacity: usize, stream: Stream) -> Option<LogBuffer> {
    install(LogBuffer::new(capacity), None, stream)
}

/// A game's log ([`init_game`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameLog {
    /// Where each run writes its own file, `<dir>/<start time, UTC>.log`; `None` writes none.
    pub dir: Option<PathBuf>,
    /// How many of those files are kept, the newest; older ones are deleted as a run starts.
    pub keep: usize,
    /// How many of the most recent lines are kept in memory, for a crash report.
    pub tail: usize,
}

impl Default for GameLog {
    fn default() -> Self {
        Self {
            dir: None,
            keep: 10,
            tail: 500,
        }
    }
}

/// Installs a game's logger: the console, the most recent lines in memory and, with a
/// directory, a file for this run. Returns the lines in memory and the file's path, or `None`
/// if a logger was already installed. A directory that cannot be written leaves the console
/// and the memory working and says so on stderr.
pub fn init_game(log: &GameLog) -> Option<(LogBuffer, Option<PathBuf>)> {
    let opened = log.dir.as_deref().and_then(|dir| {
        open_run_file(dir, log.keep, SystemTime::now())
            .map_err(|error| eprintln!("no log file in `{}`: {error}", dir.display()))
            .ok()
    });
    let path = opened.as_ref().map(|(path, _)| path.clone());
    let file = opened.map(|(_, file)| Arc::new(Mutex::new(file)));
    install(LogBuffer::new(log.tail), file, Stream::Stdout).map(|buffer| (buffer, path))
}

fn install(buffer: LogBuffer, file: Option<Arc<Mutex<File>>>, stream: Stream) -> Option<LogBuffer> {
    let writer = buffer.clone();
    tracing_subscriber::fmt()
        .with_env_filter(filter())
        .with_target(true)
        .with_ansi(false)
        .with_writer(move || TeeWriter {
            buffer: writer.clone(),
            file: file.clone(),
            line: Vec::new(),
            stream,
        })
        .try_init()
        .ok()
        .map(|()| buffer)
}

/// Opens this run's log file in `dir`, first deleting the oldest so that `keep` remain with
/// it. Files are named by their start time, so their names sort oldest first.
fn open_run_file(dir: &Path, keep: usize, now: SystemTime) -> std::io::Result<(PathBuf, File)> {
    std::fs::create_dir_all(dir)?;
    let mut old: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "log"))
        .collect();
    old.sort();
    let excess = (old.len() + 1).saturating_sub(keep.max(1));
    for path in &old[..excess] {
        let _ = std::fs::remove_file(path);
    }
    let stamp = file_stamp(now);
    let mut path = dir.join(format!("{stamp}.log"));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{stamp}-{n}.log"));
        n += 1;
    }
    let file = File::create(&path)?;
    Ok((path, file))
}

/// A UTC time as a file name sorts: `2026-10-03T14-05-09Z`.
pub fn file_stamp(time: SystemTime) -> String {
    let (y, mo, d, h, mi, s) = utc(time);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}-{mi:02}-{s:02}Z")
}

/// A UTC time in RFC 3339: `2026-10-03T14:05:09Z`.
pub fn rfc3339(time: SystemTime) -> String {
    let (y, mo, d, h, mi, s) = utc(time);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// Year, month, day, hour, minute and second of a UTC time (times before 1970 read as 1970).
fn utc(time: SystemTime) -> (i64, u32, u32, u32, u32, u32) {
    let secs = time
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    // Days since 1970-01-01 to a civil date (Howard Hinnant's `civil_from_days`).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        year,
        month,
        day,
        (rest / 3_600) as u32,
        (rest / 60 % 60) as u32,
        (rest % 60) as u32,
    )
}

/// Which console stream a captured logger also prints to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stream {
    Stdout,
    Stderr,
}

/// The most recent log lines, shared between the logger and readers.
#[derive(Debug, Clone)]
pub struct LogBuffer {
    lines: Arc<Mutex<VecDeque<String>>>,
    capacity: usize,
}

impl LogBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            lines: Arc::new(Mutex::new(VecDeque::with_capacity(capacity.min(4096)))),
            capacity: capacity.max(1),
        }
    }

    pub fn push(&self, line: impl Into<String>) {
        let mut lines = self.lines.lock().unwrap_or_else(|e| e.into_inner());
        if lines.len() == self.capacity {
            lines.pop_front();
        }
        lines.push_back(line.into());
    }

    /// A copy of the buffered lines, oldest first.
    pub fn lines(&self) -> Vec<String> {
        let lines = self.lines.lock().unwrap_or_else(|e| e.into_inner());
        lines.iter().cloned().collect()
    }

    pub fn clear(&self) {
        self.lines.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

/// Writes one formatted event to the console and, when dropped, to the buffer and the file.
struct TeeWriter {
    buffer: LogBuffer,
    file: Option<Arc<Mutex<File>>>,
    line: Vec<u8>,
    stream: Stream,
}

impl Write for TeeWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.line.extend_from_slice(bytes);
        match self.stream {
            Stream::Stdout => std::io::stdout().write(bytes),
            Stream::Stderr => std::io::stderr().write(bytes),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self.stream {
            Stream::Stdout => std::io::stdout().flush(),
            Stream::Stderr => std::io::stderr().flush(),
        }
    }
}

impl Drop for TeeWriter {
    fn drop(&mut self) {
        let text = String::from_utf8_lossy(&self.line);
        let text = text.trim_end();
        if !text.is_empty() {
            // A whole event per write, so a line is never split by another thread's.
            if let Some(file) = &self.file {
                let mut file = file.lock().unwrap_or_else(|e| e.into_inner());
                let _ = writeln!(file, "{text}");
            }
            self.buffer.push(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::filter::LevelFilter;

    fn filter_with(vars: &[(&str, &str)]) -> EnvFilter {
        filter_from(|name| {
            vars.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.to_string())
        })
    }

    #[test]
    fn utc_times_read_as_the_calendar_does() {
        let at = |secs: u64| SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        assert_eq!(rfc3339(at(0)), "1970-01-01T00:00:00Z");
        // A leap day, and the second before a new year.
        assert_eq!(rfc3339(at(951_782_400)), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339(at(1_798_761_599)), "2026-12-31T23:59:59Z");
        assert_eq!(file_stamp(at(1_791_036_309)), "2026-10-03T14-05-09Z");
    }

    #[test]
    #[cfg_attr(miri, ignore = "writes files, which Miri's isolation refuses")]
    fn a_run_file_keeps_the_newest_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("ackee-log-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for day in 1..=12 {
            std::fs::write(dir.join(format!("2026-01-{day:02}T00-00-00Z.log")), "old").unwrap();
        }
        std::fs::write(dir.join("notes.txt"), "not a log").unwrap();
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_791_036_309);
        let (first, _) = open_run_file(&dir, 10, now).unwrap();
        let (second, _) = open_run_file(&dir, 10, now).unwrap();
        assert_ne!(first, second, "two runs in one second get two files");
        let mut logs: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".log"))
            .collect();
        logs.sort();
        assert_eq!(logs.len(), 10);
        assert_eq!(logs[0], "2026-01-05T00-00-00Z.log", "the oldest went first");
        assert!(dir.join("notes.txt").exists(), "only log files are deleted");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_filter_is_info_unless_a_variable_says_otherwise() {
        assert_eq!(filter_with(&[]).max_level_hint(), Some(LevelFilter::INFO));
        assert_eq!(
            filter_with(&[("RUST_LOG", "debug")]).max_level_hint(),
            Some(LevelFilter::DEBUG)
        );
        assert_eq!(
            filter_with(&[("ACKEE_LOG", "warn"), ("RUST_LOG", "trace")]).max_level_hint(),
            Some(LevelFilter::WARN)
        );
    }

    #[test]
    fn a_filter_that_does_not_parse_falls_through() {
        assert_eq!(
            filter_with(&[("ACKEE_LOG", "ackee_render=loud"), ("RUST_LOG", "error")])
                .max_level_hint(),
            Some(LevelFilter::ERROR)
        );
        assert_eq!(
            filter_with(&[("ACKEE_LOG", "ackee_render=loud")]).max_level_hint(),
            Some(LevelFilter::INFO)
        );
    }

    #[test]
    fn buffer_keeps_the_most_recent_lines() {
        let buffer = LogBuffer::new(2);
        buffer.push("a");
        buffer.push("b");
        buffer.push("c");
        assert_eq!(buffer.lines(), ["b", "c"]);
        buffer.clear();
        assert!(buffer.lines().is_empty());
    }

    #[test]
    #[cfg_attr(miri, ignore = "writes files, which Miri's isolation refuses")]
    fn tee_writer_captures_whole_events() {
        let buffer = LogBuffer::new(8);
        let path = std::env::temp_dir().join(format!("ackee-tee-{}.log", std::process::id()));
        let file = Arc::new(Mutex::new(File::create(&path).unwrap()));
        {
            let mut writer = TeeWriter {
                buffer: buffer.clone(),
                file: Some(file.clone()),
                line: Vec::new(),
                stream: Stream::Stderr,
            };
            writer.write_all(b"INFO first part").unwrap();
            writer.write_all(b", second part\n").unwrap();
        }
        assert_eq!(buffer.lines(), ["INFO first part, second part"]);
        drop(file);
        let written = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            written.lines().collect::<Vec<_>>(),
            ["INFO first part, second part"]
        );
        let _ = std::fs::remove_file(&path);
    }
}
