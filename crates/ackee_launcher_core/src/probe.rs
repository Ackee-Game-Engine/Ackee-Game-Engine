//! Asking an engine about itself (Phase 93b).
//!
//! The launcher links no engine. Everything it wants to know about one, it asks that engine's
//! own `ackee` program, which answers in JSON:
//!
//! | Question | Command | Answer |
//! |---|---|---|
//! | what are you? | `ackee --version --json` | [`EngineInfo`] |
//! | what can you make? | `ackee new --templates --json` | [`TemplateList`] |
//! | what do you come with? | `ackee samples --json` | [`SampleList`] |
//! | what is this machine missing? | `ackee doctor --json` | [`DoctorReport`] |
//!
//! The types here are the answers. `ackee` writes them by serializing these same types, so what
//! is printed and what is read cannot drift apart inside one engine. Between engines they do:
//! every field but the few that make an answer what it is has a default, so an older engine's
//! shorter answer and a newer engine's longer one are both read. An engine from before this
//! phase answers `--version --json` with the plain `ackee 0.1.0`, which is read as an older
//! engine ([`EngineInfo::older`]) and not as an error.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// What `ackee --version --json` answers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineInfo {
    /// The engine's version, as `[project] engine` records it.
    pub version: String,
    /// The scripting ABI it loads modules of.
    #[serde(default)]
    pub abi: Abi,
    /// The commit it was built from, where it was built in a git checkout.
    #[serde(default)]
    pub commit: Option<String>,
    /// `debug` or `release`.
    #[serde(default)]
    pub profile: String,
    /// The Rust compiler it was built with, such as `1.98.1`.
    #[serde(default)]
    pub rustc: String,
    /// The oldest Rust that builds it and the modules it loads.
    #[serde(default)]
    pub rust_version: String,
    /// The source checkout it belongs to, where it knows.
    #[serde(default)]
    pub engine_root: Option<String>,
    /// Its programs, where each has been built.
    #[serde(default)]
    pub programs: Programs,
    /// Whether this was read from an engine that predates the JSON answers: only `version` is
    /// known. Never written.
    #[serde(skip)]
    pub older: bool,
}

/// The scripting ABI's version. A module built for a higher minor is refused.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Abi {
    pub major: u32,
    pub minor: u32,
}

/// Where an engine's programs are. One that has not been built is `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Programs {
    #[serde(default)]
    pub ackee: Option<String>,
    #[serde(default)]
    pub player: Option<String>,
    #[serde(default)]
    pub editor: Option<String>,
    #[serde(default)]
    pub launcher: Option<String>,
}

/// What `ackee new --templates --json` answers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateList {
    #[serde(default)]
    pub templates: Vec<TemplateInfo>,
    /// The graphics a new project can be given (`ackee new --graphics`). An engine from
    /// before there were any says nothing, and is asked for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graphics: Option<GraphicsChoices>,
}

/// The graphics switches `ackee new --graphics` takes, and its presets of them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphicsChoices {
    #[serde(default)]
    pub switches: Vec<GraphicsSwitchInfo>,
    #[serde(default)]
    pub presets: Vec<GraphicsPresetInfo>,
}

/// One graphics switch of a project's `[graphics]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphicsSwitchInfo {
    /// The name `--graphics name=value` takes.
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// The names of its values where it is a choice; empty for one that is `on` or `off`.
    #[serde(default)]
    pub choices: Vec<String>,
}

/// A named value for every switch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphicsPresetInfo {
    /// The name `--graphics` takes.
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// A value for each of the switches, in their order: 0 or 1, or a choice's index.
    #[serde(default)]
    pub values: Vec<u32>,
}

impl GraphicsChoices {
    /// What `--graphics` takes for a value of each switch: a preset's name where the values
    /// are one's, else `name=value` pairs.
    pub fn arg(&self, values: &[u32]) -> String {
        if let Some(preset) = self.presets.iter().find(|preset| preset.values == values) {
            return preset.name.clone();
        }
        self.switches
            .iter()
            .zip(values)
            .map(|(switch, value)| {
                let text = match switch.choices.get(*value as usize) {
                    Some(choice) => choice.as_str(),
                    None if *value != 0 => "on",
                    None => "off",
                };
                format!("{}={text}", switch.name)
            })
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// One thing `ackee new` can make.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateInfo {
    /// What `--template` takes. Empty for the blank project, which takes no `--template`.
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// What `--lang` takes for it: `cpp`, `rust`, `graph`.
    #[serde(default)]
    pub languages: Vec<String>,
    /// Its page in the book, relative to the book's `src`.
    #[serde(default)]
    pub book_page: Option<String>,
    /// A picture of it.
    #[serde(default)]
    pub preview: Option<String>,
}

/// What `ackee samples --json` answers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SampleList {
    #[serde(default)]
    pub samples: Vec<SampleInfo>,
}

/// One of the engine's samples.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SampleInfo {
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub languages: Vec<SampleLanguage>,
    #[serde(default)]
    pub picture: Option<String>,
}

/// A sample in one language: the project folder to run, open or copy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SampleLanguage {
    pub language: String,
    pub dir: String,
}

/// What `ackee doctor --json` answers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorReport {
    /// Whether nothing that is needed is missing. Warnings do not make it false.
    pub ok: bool,
    #[serde(default)]
    pub findings: Vec<Finding>,
}

/// How one thing the doctor looked at turned out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// There and good enough.
    Ok,
    /// Something optional is absent, or something could not be measured. Work goes on.
    #[default]
    Warning,
    /// Something needed is absent or too old.
    Missing,
}

/// One thing the doctor looked at.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// A stable name for it: `rust`, `cargo`, `msvc`, `cmake`, `programs`, `dxc`, `gpu`, ...
    pub id: String,
    /// What it is, for a heading.
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub status: Status,
    /// What was found.
    #[serde(default)]
    pub detail: String,
    /// One line on how to fix it; empty where there is nothing to fix.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fix: String,
}

impl DoctorReport {
    /// A report of `findings`, `ok` where none of them is missing.
    pub fn new(findings: Vec<Finding>) -> Self {
        Self {
            ok: findings
                .iter()
                .all(|finding| finding.status != Status::Missing),
            findings,
        }
    }

    pub fn find(&self, id: &str) -> Option<&Finding> {
        self.findings.iter().find(|finding| finding.id == id)
    }
}

/// What a program printed and how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    /// Whether it exited with success.
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `program` with `args` and waits for it, no longer than `timeout`; a program still
/// running then is stopped, and that is an error. Nothing is shown: on Windows no console
/// window opens, which matters to a launcher that is not a console program.
pub fn run(program: &Path, args: &[&str], timeout: Duration) -> Result<Captured, String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(path) = crate::tool_path::tool_path() {
        command.env("PATH", path);
    }
    hide_console(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| format!("cannot start `{}`: {e}", program.display()))?;

    // Read both pipes on threads of their own, so a program that prints more than a pipe
    // holds never waits on a reader that is waiting on it.
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let read_out = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stdout.read_to_end(&mut text);
        text
    });
    let read_err = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stderr.read_to_end(&mut text);
        text
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "`{}` did not finish in {} s",
                    program.display(),
                    timeout.as_secs()
                ));
            }
            Err(e) => return Err(format!("`{}`: {e}", program.display())),
        }
    };
    let text = |reader: std::thread::JoinHandle<Vec<u8>>| {
        String::from_utf8_lossy(&reader.join().unwrap_or_default()).into_owned()
    };
    Ok(Captured {
        success: status.success(),
        stdout: text(read_out),
        stderr: text(read_err),
    })
}

/// Keeps a console program started by a windowed one from opening a console of its own.
#[cfg(windows)]
pub fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    /// `CREATE_NO_WINDOW`.
    const NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(NO_WINDOW);
}

/// Keeps a console program started by a windowed one from opening a console of its own.
#[cfg(not(windows))]
pub fn hide_console(_command: &mut Command) {}

/// How long an engine has to answer a question about itself. `ackee` answers the first three
/// at once; the limit is for a program that is not `ackee` at all.
const ANSWER: Duration = Duration::from_secs(20);
/// The doctor runs compilers and looks for a GPU, which on D3D12 alone takes seconds.
const DOCTOR: Duration = Duration::from_secs(120);

/// The JSON a command printed, as `T`. The command failing is the error it printed.
fn answer<T: serde::de::DeserializeOwned>(ackee: &Path, args: &[&str]) -> Result<T, String> {
    let captured = run(ackee, args, ANSWER)?;
    if !captured.success {
        return Err(first_line(&captured.stderr, &captured.stdout));
    }
    serde_json::from_str(&captured.stdout).map_err(|e| {
        format!(
            "`{} {}` did not answer in JSON ({e}): this engine is older than the launcher",
            ackee.display(),
            args.join(" ")
        )
    })
}

fn first_line(preferred: &str, otherwise: &str) -> String {
    let text = if preferred.trim().is_empty() {
        otherwise
    } else {
        preferred
    };
    text.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("it printed nothing")
        .trim()
        .trim_start_matches("error: ")
        .to_owned()
}

impl EngineInfo {
    /// Asks the engine whose `ackee` program is at `ackee` what it is.
    pub fn ask(ackee: &Path) -> Result<Self, String> {
        let captured = run(ackee, &["--version", "--json"], ANSWER)?;
        if !captured.success {
            return Err(first_line(&captured.stderr, &captured.stdout));
        }
        Self::read(&captured.stdout)
            .ok_or_else(|| format!("`{}` is not an Ackee engine's `ackee`", ackee.display()))
    }

    /// Reads what `ackee --version --json` printed: the JSON, or an older engine's
    /// `ackee 0.1.0`. Anything else is not an engine's answer.
    pub fn read(text: &str) -> Option<Self> {
        if let Ok(info) = serde_json::from_str::<Self>(text) {
            return Some(info);
        }
        let mut words = text.split_whitespace();
        let (Some("ackee"), Some(version), None) = (words.next(), words.next(), words.next())
        else {
            return None;
        };
        version
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit())
            .then(|| Self {
                version: version.to_owned(),
                older: true,
                ..Self::default()
            })
    }
}

impl TemplateList {
    /// Asks an engine what `ackee new` can make.
    pub fn ask(ackee: &Path) -> Result<Self, String> {
        answer(ackee, &["new", "--templates", "--json"])
    }
}

impl SampleList {
    /// Asks an engine which samples it comes with.
    pub fn ask(ackee: &Path) -> Result<Self, String> {
        answer(ackee, &["samples", "--json"])
    }
}

impl DoctorReport {
    /// Asks an engine what this machine is missing for it. The doctor exits with failure when
    /// something is, and still prints its report, so the report is read either way.
    pub fn ask(ackee: &Path) -> Result<Self, String> {
        let captured = run(ackee, &["doctor", "--json"], DOCTOR)?;
        serde_json::from_str(&captured.stdout).map_err(|e| {
            if captured.success {
                format!("`ackee doctor --json` did not answer in JSON ({e})")
            } else {
                first_line(&captured.stderr, &captured.stdout)
            }
        })
    }
}

/// A version as numbers, for comparing: `1.97.1`, `3.28`, `19.38.33130`. What follows the
/// numbers (`-nightly`, ` (abc 2026-09-01)`) is not part of it.
pub fn version_numbers(text: &str) -> Vec<u64> {
    text.trim()
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .next()
        .unwrap_or_default()
        .split('.')
        .map_while(|part| part.parse().ok())
        .collect()
}

/// Whether version `have` is at least version `need`, part by part; a part left out counts as
/// zero, so `3.28` is at least `3.28.0`.
pub fn version_at_least(have: &str, need: &str) -> bool {
    let (have, need) = (version_numbers(have), version_numbers(need));
    for index in 0..have.len().max(need.len()) {
        let (a, b) = (
            have.get(index).copied().unwrap_or(0),
            need.get(index).copied().unwrap_or(0),
        );
        if a != b {
            return a > b;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_engines_answer_is_read_whether_new_or_old() {
        let info = EngineInfo::read(
            r#"{"version":"0.1.0","abi":{"major":1,"minor":51},"commit":"bf21bb81",
                "profile":"debug","rustc":"1.98.1","rust_version":"1.97.1",
                "engine_root":"D:/engine","programs":{"ackee":"D:/engine/target/debug/ackee.exe",
                "player":null,"editor":null,"launcher":null}}"#,
        )
        .unwrap();
        assert_eq!(info.version, "0.1.0");
        assert_eq!(
            info.abi,
            Abi {
                major: 1,
                minor: 51
            }
        );
        assert_eq!(info.commit.as_deref(), Some("bf21bb81"));
        assert!(!info.older);
        assert!(info.programs.ackee.is_some() && info.programs.player.is_none());

        // An engine from before the JSON answers.
        let older = EngineInfo::read("ackee 0.1.0\n").unwrap();
        assert!(older.older);
        assert_eq!(older.version, "0.1.0");
        assert_eq!(older.abi, Abi::default());

        // A newer engine that says more, and one that says less.
        let newer = EngineInfo::read(
            r#"{"version":"2.0.0","abi":{"major":2,"minor":3,"patch":1},"weather":"fine"}"#,
        )
        .unwrap();
        assert_eq!(newer.abi.major, 2);
        assert_eq!(
            EngineInfo::read(r#"{"version":"0.2.0"}"#).unwrap().profile,
            ""
        );

        for not_an_engine in ["", "rustc 1.98.1 (abc)", "ackee", "ackee is a fruit", "{}"] {
            assert!(EngineInfo::read(not_an_engine).is_none(), "{not_an_engine}");
        }
    }

    #[test]
    fn what_is_written_is_what_is_read() {
        let info = EngineInfo {
            version: "0.1.0".into(),
            abi: Abi {
                major: 1,
                minor: 51,
            },
            commit: None,
            profile: "release".into(),
            rustc: "1.98.1".into(),
            rust_version: "1.97.1".into(),
            engine_root: Some("D:/engine".into()),
            programs: Programs {
                ackee: Some("D:/engine/target/release/ackee.exe".into()),
                ..Programs::default()
            },
            older: false,
        };
        let text = serde_json::to_string(&info).unwrap();
        assert!(!text.contains("older"), "{text}");
        assert_eq!(EngineInfo::read(&text).unwrap(), info);

        let report = DoctorReport::new(vec![
            Finding {
                id: "rust".into(),
                title: "Rust".into(),
                status: Status::Ok,
                detail: "1.98.1".into(),
                fix: String::new(),
            },
            Finding {
                id: "cmake".into(),
                title: "CMake".into(),
                status: Status::Missing,
                detail: "not found".into(),
                fix: "install CMake 3.28".into(),
            },
        ]);
        assert!(!report.ok, "something needed is missing");
        let text = serde_json::to_string(&report).unwrap();
        assert!(text.contains(r#""status":"missing""#), "{text}");
        assert_eq!(serde_json::from_str::<DoctorReport>(&text).unwrap(), report);
        assert_eq!(report.find("cmake").unwrap().fix, "install CMake 3.28");
        assert!(report.find("gpu").is_none());
        assert!(
            DoctorReport::new(vec![Finding {
                status: Status::Warning,
                ..Finding::default()
            }])
            .ok,
            "a warning stops nothing"
        );
    }

    #[test]
    fn versions_compare_by_their_numbers() {
        assert_eq!(version_numbers("1.97.1"), [1, 97, 1]);
        assert_eq!(
            version_numbers("1.99.0-nightly (abc 2026-09-01)"),
            [1, 99, 0]
        );
        assert_eq!(version_numbers("3.28"), [3, 28]);
        assert!(version_numbers("unknown").is_empty());
        assert!(version_at_least("1.98.1", "1.97.1"));
        assert!(version_at_least("1.97.1", "1.97.1"));
        assert!(!version_at_least("1.96.0", "1.97.1"));
        assert!(version_at_least("3.28", "3.28.0"));
        assert!(!version_at_least("3.27.9", "3.28"));
        assert!(version_at_least("19.40.33811", "19.38"));
        assert!(!version_at_least("", "1.0"), "no version is no version");
    }

    #[test]
    fn a_program_is_run_and_read_and_a_missing_one_is_an_error() {
        let me = std::env::current_exe().unwrap();
        // The test program lists its tests: output on stdout, and success.
        let captured = run(&me, &["--list"], Duration::from_secs(60)).unwrap();
        assert!(captured.success);
        assert!(
            captured
                .stdout
                .contains("versions_compare_by_their_numbers"),
            "{}",
            captured.stdout
        );
        let error = run(
            Path::new("no_such_program_anywhere"),
            &[],
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(error.contains("cannot start"), "{error}");
        // A program that is not `ackee` is refused as one.
        assert!(EngineInfo::ask(Path::new("no_such_program_anywhere")).is_err());
    }
}
