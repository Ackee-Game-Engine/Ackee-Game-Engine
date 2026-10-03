//! Logging. Engine code uses the re-exported `tracing` macros.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Arc, Mutex};

pub use tracing::{debug, error, info, trace, warn};

use tracing_subscriber::EnvFilter;

/// The variables a log filter is read from, the first set one winning.
const FILTER_VARIABLES: [&str; 2] = ["ACKEE_LOG", "RUST_LOG"];

/// What is logged: `ACKEE_LOG`, else `RUST_LOG`, in `tracing`'s directive syntax
/// (`warn,ackee_render=debug`), else `info`. A filter that does not parse is reported on
/// stderr and the next one is tried, so a typo never silences the log.
fn filter() -> EnvFilter {
    filter_from(|name| std::env::var(name).ok())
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
    EnvFilter::new("info")
}

/// Installs the default console logger, filtered as [`filter`] says. Safe to call more than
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
    let buffer = LogBuffer::new(capacity);
    let writer = buffer.clone();
    tracing_subscriber::fmt()
        .with_env_filter(filter())
        .with_target(true)
        .with_ansi(false)
        .with_writer(move || TeeWriter {
            buffer: writer.clone(),
            line: Vec::new(),
            stream,
        })
        .try_init()
        .ok()
        .map(|()| buffer)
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

/// Writes one formatted event to the console and, when dropped, to the buffer.
struct TeeWriter {
    buffer: LogBuffer,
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
    fn tee_writer_captures_whole_events() {
        let buffer = LogBuffer::new(8);
        {
            let mut writer = TeeWriter {
                buffer: buffer.clone(),
                line: Vec::new(),
                stream: Stream::Stderr,
            };
            writer.write_all(b"INFO first part").unwrap();
            writer.write_all(b", second part\n").unwrap();
        }
        assert_eq!(buffer.lines(), ["INFO first part, second part"]);
    }
}
