//! `logging/setLevel` and the log notifications fed from the engine's `LogBuffer`.
//!
//! On stdio the protocol owns stdout, so the server installs a logger that prints to stderr
//! and keeps the lines in a buffer. After every call the dispatcher drains what is new into
//! `notifications/message`.

use ackee_core::log::LogBuffer;
use serde_json::json;

use crate::progress::Outbox;

/// MCP's log levels, which are syslog's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Debug,
    Info,
    Notice,
    Warning,
    Error,
    Critical,
    Alert,
    Emergency,
}

impl LogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            LogLevel::Debug => "debug",
            LogLevel::Info => "info",
            LogLevel::Notice => "notice",
            LogLevel::Warning => "warning",
            LogLevel::Error => "error",
            LogLevel::Critical => "critical",
            LogLevel::Alert => "alert",
            LogLevel::Emergency => "emergency",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "debug" => LogLevel::Debug,
            "info" => LogLevel::Info,
            "notice" => LogLevel::Notice,
            "warning" => LogLevel::Warning,
            "error" => LogLevel::Error,
            "critical" => LogLevel::Critical,
            "alert" => LogLevel::Alert,
            "emergency" => LogLevel::Emergency,
            _ => return None,
        })
    }

    /// The level of one formatted line, read from the word `tracing` printed.
    fn of_line(line: &str) -> Self {
        if line.contains(" ERROR ") {
            LogLevel::Error
        } else if line.contains(" WARN ") {
            LogLevel::Warning
        } else if line.contains(" DEBUG ") || line.contains(" TRACE ") {
            LogLevel::Debug
        } else {
            LogLevel::Info
        }
    }
}

/// Turns new lines in a [`LogBuffer`] into log notifications.
#[derive(Debug)]
pub struct LogPump {
    buffer: Option<LogBuffer>,
    /// The last snapshot, so the next one can be diffed against it.
    seen: Vec<String>,
    /// `None` until the client sends `logging/setLevel`; nothing is sent before that.
    level: Option<LogLevel>,
}

impl LogPump {
    pub fn new(buffer: Option<LogBuffer>) -> Self {
        Self {
            seen: buffer.as_ref().map(LogBuffer::lines).unwrap_or_default(),
            buffer,
            level: None,
        }
    }

    pub fn set_level(&mut self, level: LogLevel) {
        self.level = Some(level);
        // Lines from before the client asked are not replayed; `logs.read` returns those.
        if let Some(buffer) = &self.buffer {
            self.seen = buffer.lines();
        }
    }

    pub fn level(&self) -> Option<LogLevel> {
        self.level
    }

    /// Sends every line that appeared since the last drain and is at or above the level.
    pub fn drain(&mut self, outbox: &Outbox) {
        let Some(buffer) = &self.buffer else {
            return;
        };
        let now = buffer.lines();
        let fresh = new_lines(&self.seen, &now);
        if let Some(level) = self.level {
            for line in fresh {
                if LogLevel::of_line(line) >= level {
                    outbox.notify(
                        "notifications/message",
                        json!({
                            "level": LogLevel::of_line(line).as_str(),
                            "logger": "ackee",
                            "data": line,
                        }),
                    );
                }
            }
        }
        self.seen = now;
    }
}

/// The lines of `now` that were not in `before`.
///
/// The buffer is a ring, so `now` is `before` with lines appended and, once it is full, some
/// dropped from the front: the answer is what follows the longest suffix of `before` that
/// starts `now`. The usual case (nothing dropped) matches on the first try.
fn new_lines<'a>(before: &[String], now: &'a [String]) -> &'a [String] {
    for overlap in (0..=before.len().min(now.len())).rev() {
        if before[before.len() - overlap..] == now[..overlap] {
            return &now[overlap..];
        }
    }
    now
}

#[cfg(test)]
mod tests {
    use super::{LogLevel, new_lines};

    fn lines(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| (*text).to_string()).collect()
    }

    #[test]
    fn diffs_a_ring() {
        assert_eq!(
            new_lines(&lines(&["a", "b"]), &lines(&["a", "b", "c"])),
            ["c"]
        );
        // The buffer wrapped: "a" fell off the front.
        assert_eq!(new_lines(&lines(&["a", "b"]), &lines(&["b", "c"])), ["c"]);
        assert!(new_lines(&lines(&["a"]), &lines(&["a"])).is_empty());
        // Nothing in common (a clear, then new lines): everything is new.
        assert_eq!(new_lines(&lines(&["a"]), &lines(&["x", "y"])), ["x", "y"]);
    }

    #[test]
    fn reads_the_level_of_a_line() {
        assert_eq!(
            LogLevel::of_line("2026-09-16T00:00:00Z  WARN ackee: hmm"),
            LogLevel::Warning
        );
        assert_eq!(
            LogLevel::of_line("2026-09-16T00:00:00Z  INFO ackee: fine"),
            LogLevel::Info
        );
    }
}
