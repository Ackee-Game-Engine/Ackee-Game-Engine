//! Compiler output, read into something an assistant can act on.
//!
//! `ackee build` forwards whatever the toolchain printed. A Rust project's lines come from
//! cargo and rustc, a C++ project's from MSVC, GCC or Clang, and a graph project's from the
//! graph compiler. All four say the same things — a file, a line, how bad it is and why — so
//! they are read into one shape.

use serde_json::{Value, json};

/// How bad a diagnostic is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Note,
    Warning,
    Error,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Note => "note",
            Severity::Warning => "warning",
            Severity::Error => "error",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        Some(match word.trim() {
            "error" | "fatal error" => Severity::Error,
            "warning" => Severity::Warning,
            "note" | "help" | "info" => Severity::Note,
            _ => return None,
        })
    }
}

/// One thing the compiler had to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    /// The compiler's own code, such as `E0308` or `C2065`.
    pub code: Option<String>,
    pub message: String,
}

impl Diagnostic {
    pub fn to_value(&self) -> Value {
        let mut object = serde_json::Map::new();
        object.insert("severity".into(), json!(self.severity.as_str()));
        object.insert("message".into(), json!(self.message));
        for (key, value) in [
            ("file", self.file.clone().map(Value::from)),
            ("line", self.line.map(Value::from)),
            ("column", self.column.map(Value::from)),
            ("code", self.code.clone().map(Value::from)),
        ] {
            if let Some(value) = value {
                object.insert(key.into(), value);
            }
        }
        Value::Object(object)
    }
}

/// Reads every diagnostic out of a build's output.
///
/// rustc prints the message and the place on separate lines, so a message waits for the
/// `-->` that may follow it; the other compilers put both on one line.
pub fn parse(lines: &[String]) -> Vec<Diagnostic> {
    let mut found: Vec<Diagnostic> = Vec::new();
    for line in lines {
        let text = line.trim_end();
        if let Some(diagnostic) = from_cargo_json(text) {
            found.push(diagnostic);
            continue;
        }
        // rustc's `  --> src/lib.rs:12:5` belongs to the message just above it.
        if let Some(rest) = text.trim_start().strip_prefix("--> ")
            && let Some(last) = found.last_mut()
            && last.file.is_none()
        {
            let (file, line, column) = split_place(rest.trim());
            last.file = Some(file);
            last.line = line;
            last.column = column;
            continue;
        }
        if let Some(diagnostic) = from_rustc(text) {
            found.push(diagnostic);
        } else if let Some(diagnostic) = from_msvc(text) {
            found.push(diagnostic);
        } else if let Some(diagnostic) = from_gcc(text) {
            found.push(diagnostic);
        } else if let Some(diagnostic) = from_linker(text) {
            found.push(diagnostic);
        }
    }
    found
}

/// How many of each severity, for a summary.
pub fn counts(diagnostics: &[Diagnostic]) -> (usize, usize) {
    let errors = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .count();
    let warnings = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Warning)
        .count();
    (errors, warnings)
}

/// `src/lib.rs:12:5` into its parts. A Windows path keeps its drive letter.
fn split_place(text: &str) -> (String, Option<u32>, Option<u32>) {
    let parts: Vec<&str> = text.rsplitn(3, ':').collect();
    match parts.as_slice() {
        [column, line, file] if is_number(column) && is_number(line) => {
            ((*file).to_string(), line.parse().ok(), column.parse().ok())
        }
        [line, file] if is_number(line) => ((*file).to_string(), line.parse().ok(), None),
        _ => (text.to_string(), None, None),
    }
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// `error[E0308]: mismatched types`, or `warning: unused variable: `x``.
fn from_rustc(line: &str) -> Option<Diagnostic> {
    let (head, message) = line.split_once(": ")?;
    let head = head.trim();
    // Anything indented is the body of a message, not a new one.
    if line.starts_with(char::is_whitespace) {
        return None;
    }
    let (word, code) = match head.split_once('[') {
        Some((word, rest)) => (word, rest.strip_suffix(']').map(str::to_string)),
        None => (head, None),
    };
    Some(Diagnostic {
        severity: Severity::parse(word)?,
        file: None,
        line: None,
        column: None,
        code,
        message: message.trim().to_string(),
    })
}

/// `src\thing.cpp(12,5): error C2065: 'x': undeclared identifier`.
fn from_msvc(line: &str) -> Option<Diagnostic> {
    let open = line.find('(')?;
    let close = line[open..].find(')')? + open;
    let place = &line[open + 1..close];
    let rest = line[close + 1..].strip_prefix(": ")?;
    let (severity, code, message) = split_severity(rest)?;
    let mut numbers = place.split(',');
    let line_number = numbers.next().and_then(|value| value.trim().parse().ok());
    let column = numbers.next().and_then(|value| value.trim().parse().ok());
    Some(Diagnostic {
        severity,
        file: Some(line[..open].trim().to_string()),
        line: line_number,
        column,
        code,
        message: message.trim().to_string(),
    })
}

/// `src/thing.cpp:12:5: error: 'x' was not declared in this scope`.
fn from_gcc(line: &str) -> Option<Diagnostic> {
    let (place, rest) = line.split_once(": ")?;
    let (file, line_number, column) = split_place(place);
    line_number?;
    let (severity, code, message) = split_severity(rest)?;
    Some(Diagnostic {
        severity,
        file: Some(file),
        line: line_number,
        column,
        code,
        message: message.trim().to_string(),
    })
}

/// `LINK : fatal error LNK1104: cannot open file 'ackee.lib'`: no file, no line, but still
/// the thing that stopped the build.
fn from_linker(line: &str) -> Option<Diagnostic> {
    let (_, rest) = line.split_once(" : ")?;
    let (severity, code, message) = split_severity(rest)?;
    Some(Diagnostic {
        severity,
        file: None,
        line: None,
        column: None,
        code,
        message: message.trim().to_string(),
    })
}

/// `error C2065: message` or `warning: message` into its parts.
fn split_severity(rest: &str) -> Option<(Severity, Option<String>, String)> {
    let (head, message) = rest.split_once(": ")?;
    let mut words = head.split_whitespace();
    let first = words.next()?;
    let (severity, code) = match Severity::parse(first) {
        Some(severity) => (severity, words.next().map(str::to_string)),
        // MSVC writes "fatal error C1083".
        None => {
            let second = words.next()?;
            (
                Severity::parse(&format!("{first} {second}"))?,
                words.next().map(str::to_string),
            )
        }
    };
    Some((severity, code, message.to_string()))
}

/// One line of cargo's `--message-format=json`, when that is what a project's build emits.
fn from_cargo_json(line: &str) -> Option<Diagnostic> {
    if !line.starts_with('{') {
        return None;
    }
    let value: Value = serde_json::from_str(line).ok()?;
    let message = value.get("message")?;
    let severity = Severity::parse(message.get("level")?.as_str()?)?;
    let span = message
        .get("spans")
        .and_then(Value::as_array)
        .and_then(|spans| spans.iter().find(|span| span["is_primary"] == true));
    Some(Diagnostic {
        severity,
        file: span
            .and_then(|span| span["file_name"].as_str())
            .map(str::to_string),
        line: span
            .and_then(|span| span["line_start"].as_u64())
            .map(|v| v as u32),
        column: span
            .and_then(|span| span["column_start"].as_u64())
            .map(|v| v as u32),
        code: message
            .get("code")
            .and_then(|code| code["code"].as_str())
            .map(str::to_string),
        message: message.get("message")?.as_str()?.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::{Severity, counts, parse};

    fn lines(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| (*text).to_string()).collect()
    }

    #[test]
    fn reads_rustc() {
        let found = parse(&lines(&[
            "   Compiling demo_rust v0.1.0",
            "error[E0308]: mismatched types",
            "  --> src/lib.rs:12:5",
            "   |",
            "12 |     let x: i32 = \"text\";",
            "   |            ---   ^^^^^^ expected `i32`",
            "warning: unused variable: `y`",
            "  --> src/lib.rs:20:9",
        ]));
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].severity, Severity::Error);
        assert_eq!(found[0].code.as_deref(), Some("E0308"));
        assert_eq!(found[0].file.as_deref(), Some("src/lib.rs"));
        assert_eq!(found[0].line, Some(12));
        assert_eq!(found[0].column, Some(5));
        assert_eq!(found[0].message, "mismatched types");
        assert_eq!(found[1].severity, Severity::Warning);
        assert_eq!(found[1].line, Some(20));
        assert_eq!(counts(&found), (1, 1));
    }

    #[test]
    fn reads_msvc() {
        let found = parse(&lines(&[
            "rotator.cpp",
            "D:\\game\\src\\rotator.cpp(12,5): error C2065: 'speed': undeclared identifier",
            "D:\\game\\src\\rotator.cpp(20): warning C4244: conversion, possible loss of data",
            "LINK : fatal error LNK1104: cannot open file 'ackee.lib'",
        ]));
        assert_eq!(found.len(), 3, "{found:?}");
        assert_eq!(found[0].severity, Severity::Error);
        assert_eq!(found[0].file.as_deref(), Some("D:\\game\\src\\rotator.cpp"));
        assert_eq!(found[0].line, Some(12));
        assert_eq!(found[0].column, Some(5));
        assert_eq!(found[0].code.as_deref(), Some("C2065"));
        assert_eq!(found[1].line, Some(20));
        assert_eq!(found[1].column, None);
        assert_eq!(found[2].severity, Severity::Error);
        assert_eq!(found[2].code.as_deref(), Some("LNK1104"));
    }

    #[test]
    fn reads_gcc_and_clang() {
        let found = parse(&lines(&[
            "src/rotator.cpp:12:5: error: 'speed' was not declared in this scope",
            "src/rotator.cpp:20:9: warning: unused variable 'x' [-Wunused-variable]",
            "src/rotator.cpp:20:9: note: in expansion of macro 'ACKEE_PROPERTY'",
        ]));
        assert_eq!(found.len(), 3, "{found:?}");
        assert_eq!(found[0].file.as_deref(), Some("src/rotator.cpp"));
        assert_eq!(found[0].line, Some(12));
        assert_eq!(found[0].column, Some(5));
        assert_eq!(found[0].message, "'speed' was not declared in this scope");
        assert_eq!(found[2].severity, Severity::Note);
    }

    #[test]
    fn reads_cargos_json() {
        let found = parse(&lines(&[
            r#"{"reason":"compiler-message","message":{"level":"error","message":"cannot find value `x`","code":{"code":"E0425"},"spans":[{"file_name":"src/lib.rs","line_start":7,"column_start":13,"is_primary":true}]}}"#,
            r#"{"reason":"compiler-artifact","target":{"name":"demo"}}"#,
        ]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].code.as_deref(), Some("E0425"));
        assert_eq!(found[0].file.as_deref(), Some("src/lib.rs"));
        assert_eq!(found[0].line, Some(7));
    }

    #[test]
    fn ignores_ordinary_output() {
        let found = parse(&lines(&[
            "   Compiling ackee v0.1.0",
            "    Finished `dev` profile in 3.21s",
            "built demo_rust -> target/debug/demo_rust.dll",
            "",
            "-- Configuring done",
            "[1/2] Building CXX object src/rotator.cpp.obj",
        ]));
        assert!(found.is_empty(), "{found:?}");
    }
}
