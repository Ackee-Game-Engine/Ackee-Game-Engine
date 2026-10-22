//! Building the project's gameplay module from the editor, in the background.
//!
//! The editor runs `ackee build <project>`; the running editor then hot-reloads the
//! rebuilt module like the player does.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildEvent {
    /// A line of compiler output.
    Line(String),
    /// The build ended; `true` on success.
    Finished(bool),
}

/// A build running in the background.
#[derive(Debug)]
pub struct BuildJob {
    events: Receiver<BuildEvent>,
    result: Option<bool>,
}

impl BuildJob {
    /// Starts `command`, forwarding its stdout and stderr lines.
    ///
    /// The lines are read as text -- the editor's output, and the diagnostics the MCP server
    /// picks file and line out of -- so colour is switched off whatever the environment asks
    /// for: `CARGO_TERM_COLOR=always` (GitHub's CI sets it) would wrap every path in escape codes.
    pub fn spawn(mut command: Command) -> std::io::Result<Self> {
        let mut child = command
            .env("CARGO_TERM_COLOR", "never")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null())
            .spawn()?;
        let (sender, events) = channel();
        let forward = |stream: Box<dyn std::io::Read + Send>,
                       sender: std::sync::mpsc::Sender<BuildEvent>| {
            std::thread::spawn(move || {
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    let _ = sender.send(BuildEvent::Line(line));
                }
            })
        };
        let stdout = forward(
            Box::new(child.stdout.take().expect("piped")),
            sender.clone(),
        );
        let stderr = forward(
            Box::new(child.stderr.take().expect("piped")),
            sender.clone(),
        );
        std::thread::spawn(move || {
            let success = child.wait().is_ok_and(|status| status.success());
            let _ = stdout.join();
            let _ = stderr.join();
            let _ = sender.send(BuildEvent::Finished(success));
        });
        Ok(Self {
            events,
            result: None,
        })
    }

    /// Runs `ackee build` for a project.
    pub fn build_project(ackee: &Path, project_dir: &Path) -> std::io::Result<Self> {
        let mut command = Command::new(ackee);
        command.arg("build").arg(project_dir);
        Self::spawn(command)
    }

    /// Runs `ackee package` for a project: a release build, cooked assets and the player,
    /// assembled in `<project>/dist/<name>/`.
    pub fn package_project(ackee: &Path, project_dir: &Path) -> std::io::Result<Self> {
        let mut command = Command::new(ackee);
        command.arg("package").arg(project_dir);
        Self::spawn(command)
    }

    /// Events since the last poll.
    pub fn poll(&mut self) -> Vec<BuildEvent> {
        let mut events = Vec::new();
        loop {
            match self.events.try_recv() {
                Ok(event) => {
                    if let BuildEvent::Finished(success) = event {
                        self.result = Some(success);
                    }
                    events.push(event);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.result.is_none() {
                        self.result = Some(false);
                        events.push(BuildEvent::Finished(false));
                    }
                    break;
                }
            }
        }
        events
    }

    /// `None` while running, then whether the build succeeded.
    pub fn result(&self) -> Option<bool> {
        self.result
    }
}

/// The `ackee` command-line tool next to the running executable, if present.
pub fn ackee_executable() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let cli = exe.with_file_name(format!("ackee{}", std::env::consts::EXE_SUFFIX));
    cli.is_file().then_some(cli)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(job: &mut BuildJob) -> Vec<BuildEvent> {
        let mut events = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while job.result().is_none() && std::time::Instant::now() < deadline {
            events.extend(job.poll());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        events
    }

    #[test]
    fn forwards_output_and_exit_status() {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let mut ok = Command::new(&cargo);
        ok.arg("--version");
        let mut job = BuildJob::spawn(ok).unwrap();
        let events = wait(&mut job);
        assert_eq!(job.result(), Some(true));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, BuildEvent::Line(l) if l.starts_with("cargo "))),
            "{events:?}"
        );
        assert_eq!(events.last(), Some(&BuildEvent::Finished(true)));

        let mut failing = Command::new(&cargo);
        failing.arg("definitely-not-a-cargo-command");
        let mut job = BuildJob::spawn(failing).unwrap();
        wait(&mut job);
        assert_eq!(job.result(), Some(false));
    }
}
