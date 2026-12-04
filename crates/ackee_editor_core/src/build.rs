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
    /// The process, and whether it leads a process group of its own (a device run, whose
    /// `xcrun` stops with it).
    pid: u32,
    group: bool,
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
        let pid = child.id();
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
            pid,
            group: false,
        })
    }

    /// Runs `ackee run --device=<udid>` (Phase 100A8): the game built for an iPhone, an iPad or
    /// the Simulator, installed, launched and its log streamed back. The run leads a process
    /// group of its own, so [`BuildJob::stop`] stops the launch it is streaming from too.
    pub fn run_on_device(
        ackee: &Path,
        project_dir: &Path,
        device: Option<&str>,
    ) -> std::io::Result<Self> {
        let mut command = Command::new(ackee);
        command.arg("run").arg(project_dir);
        command.arg(match device {
            Some(udid) => format!("--device={udid}"),
            None => "--device".to_owned(),
        });
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut job = Self::spawn(command)?;
        job.group = cfg!(unix);
        Ok(job)
    }

    /// Stops the job if it is still running. Its end comes through [`BuildJob::poll`] as a
    /// failure.
    pub fn stop(&self) {
        if self.result.is_some() {
            return;
        }
        #[cfg(unix)]
        let _ = Command::new("kill")
            .arg("-TERM")
            .arg(match self.group {
                // The whole group: `ackee` and the `xcrun` launch it streams from.
                true => format!("-{}", self.pid),
                false => self.pid.to_string(),
            })
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        #[cfg(windows)]
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &self.pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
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

/// A device `ackee devices --json` lists (Phase 100A8).
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct DeviceEntry {
    pub name: String,
    pub udid: String,
    /// `device` or `simulator`.
    pub kind: String,
    pub model: String,
    pub os: String,
    /// A connected device, or a booted simulator.
    pub ready: bool,
    pub state: String,
}

impl DeviceEntry {
    pub fn is_simulator(&self) -> bool {
        self.kind == "simulator"
    }

    /// Whether a run can be started on it: a device has to be connected; a simulator is
    /// booted for the run.
    pub fn can_run(&self) -> bool {
        self.ready || self.is_simulator()
    }

    /// "iPhone (3) — iOS 27.2.1, connected over the network".
    pub fn label(&self) -> String {
        format!("{} \u{2014} {}, {}", self.name, self.os, self.state)
    }
}

/// `ackee devices --json` running in the background: listing devices takes a second or two.
#[derive(Debug)]
pub struct DeviceScan {
    result: Receiver<Result<Vec<DeviceEntry>, String>>,
}

impl DeviceScan {
    pub fn start(ackee: &Path) -> Self {
        let ackee = ackee.to_owned();
        let (sender, result) = channel();
        std::thread::spawn(move || {
            let listed = Command::new(&ackee)
                .args(["devices", "--json"])
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("cannot run `ackee devices`: {e}"))
                .and_then(|output| match output.status.success() {
                    true => parse_devices(&String::from_utf8_lossy(&output.stdout)),
                    false => Err(String::from_utf8_lossy(&output.stderr).trim().to_owned()),
                });
            let _ = sender.send(listed);
        });
        Self { result }
    }

    /// The devices once the scan is done.
    pub fn poll(&self) -> Option<Result<Vec<DeviceEntry>, String>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("the device scan stopped".into())),
        }
    }
}

/// The JSON `ackee devices --json` prints.
pub fn parse_devices(json: &str) -> Result<Vec<DeviceEntry>, String> {
    serde_json::from_str(json).map_err(|e| format!("`ackee devices --json` printed no list: {e}"))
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

    #[test]
    fn the_device_list_from_ackee_devices() {
        let devices = parse_devices(
            r#"[{"name":"iPhone (3)","udid":"00008110-00194D403AB8401E","kind":"device",
                 "model":"iPhone 14","os":"iOS 27.2.1","ready":true,
                 "state":"connected over the network"},
                {"name":"iPhone 18 Pro","udid":"C5A6","kind":"simulator",
                 "model":"iPhone 18 Pro","os":"iOS 27.2","ready":false,"state":"shut down"},
                {"name":"iPad","udid":"0002","kind":"device","model":"iPad Air","os":"iOS 27.1",
                 "ready":false,"state":"not connected"}]"#,
        )
        .unwrap();
        assert_eq!(devices.len(), 3);
        assert!(devices[0].can_run() && !devices[0].is_simulator());
        assert_eq!(
            devices[0].label(),
            "iPhone (3) \u{2014} iOS 27.2.1, connected over the network"
        );
        assert!(
            devices[1].can_run(),
            "a simulator that is shut down is booted for the run"
        );
        assert!(
            !devices[2].can_run(),
            "a device that is not connected takes no build"
        );
        assert!(parse_devices("error").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_stopped_job_ends_as_a_failure() {
        let mut sleep = Command::new("sleep");
        sleep.arg("30");
        let mut job = BuildJob::spawn(sleep).unwrap();
        job.stop();
        let events = wait(&mut job);
        assert_eq!(job.result(), Some(false), "{events:?}");
    }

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
