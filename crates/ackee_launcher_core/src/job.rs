//! A program the launcher starts and watches: `ackee edit` building a project's module, `cargo
//! build` building an engine, `ackee new` making a project.
//!
//! The launcher's window must never wait on one. A [`Job`] runs the program with its output
//! read on threads, keeps every line, and calls a waker when something changes so a window
//! that repaints only on events knows to repaint.

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

/// Called when a job has a new line or has ended. It runs on the job's threads.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// How a job stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Running,
    /// It ended by itself, with success or without.
    Finished {
        success: bool,
    },
    /// It was stopped by [`Job::cancel`].
    Cancelled,
}

/// One line a job printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    /// Whether it came from the program's error stream, where compilers write.
    pub error: bool,
}

#[derive(Debug)]
struct Shared {
    lines: Vec<Line>,
    state: JobState,
}

/// A running or finished program and everything it printed.
pub struct Job {
    /// What the job is for, for a heading: "Building my_game".
    pub title: String,
    shared: Arc<Mutex<Shared>>,
    child: Arc<Mutex<Child>>,
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Job")
            .field("title", &self.title)
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

/// More lines than this and the oldest are dropped: a build can print for a long time.
const MAX_LINES: usize = 20_000;

impl Job {
    /// Starts `command`. Its output is captured, it is given no input, and on Windows it opens
    /// no console window.
    pub fn start(title: &str, mut command: Command, waker: Waker) -> Result<Self, String> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        crate::probe::hide_console(&mut command);
        // A group of its own, which `kill_tree` ends whole.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.spawn().map_err(|e| {
            format!(
                "cannot start `{}`: {e}",
                command.get_program().to_string_lossy()
            )
        })?;
        let shared = Arc::new(Mutex::new(Shared {
            lines: Vec::new(),
            state: JobState::Running,
        }));
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let child = Arc::new(Mutex::new(child));

        let out = read_lines(stdout, false, shared.clone(), waker.clone());
        let err = read_lines(stderr, true, shared.clone(), waker.clone());
        {
            let (shared, child) = (shared.clone(), child.clone());
            std::thread::spawn(move || {
                // Both streams close when the program ends; then its status is there to take.
                let _ = out.join();
                let _ = err.join();
                let status = child.lock().expect("the child's lock").wait();
                let mut shared = shared.lock().expect("the job's lock");
                if shared.state == JobState::Running {
                    shared.state = JobState::Finished {
                        success: status.is_ok_and(|status| status.success()),
                    };
                }
                drop(shared);
                waker();
            });
        }
        Ok(Self {
            title: title.to_owned(),
            shared,
            child,
        })
    }

    pub fn state(&self) -> JobState {
        self.shared.lock().expect("the job's lock").state
    }

    pub fn is_running(&self) -> bool {
        self.state() == JobState::Running
    }

    /// How many lines it has printed so far (fewer than it printed, once that passes 20,000:
    /// the oldest are dropped).
    pub fn line_count(&self) -> usize {
        self.shared.lock().expect("the job's lock").lines.len()
    }

    /// The lines from `from` on. A window keeps the count it has drawn and asks for the rest.
    pub fn lines_from(&self, from: usize) -> Vec<Line> {
        let shared = self.shared.lock().expect("the job's lock");
        shared.lines.get(from..).unwrap_or_default().to_vec()
    }

    /// The lines in `range`, clipped to what there is: what a window that shows a screenful of
    /// a long output asks for.
    pub fn lines_in(&self, range: std::ops::Range<usize>) -> Vec<Line> {
        let shared = self.shared.lock().expect("the job's lock");
        let end = range.end.min(shared.lines.len());
        shared
            .lines
            .get(range.start.min(end)..end)
            .unwrap_or_default()
            .to_vec()
    }

    /// Every line, as one text.
    pub fn text(&self) -> String {
        let shared = self.shared.lock().expect("the job's lock");
        shared
            .lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Stops the program and the programs it started (a build is a tree of them). A job that
    /// has ended is left as it ended.
    pub fn cancel(&self) {
        {
            let mut shared = self.shared.lock().expect("the job's lock");
            if shared.state != JobState::Running {
                return;
            }
            shared.state = JobState::Cancelled;
        }
        let mut child = self.child.lock().expect("the child's lock");
        kill_tree(child.id());
        let _ = child.kill();
    }
}

fn read_lines(
    stream: impl Read + Send + 'static,
    error: bool,
    shared: Arc<Mutex<Shared>>,
    waker: Waker,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut bytes = Vec::new();
        // By bytes, not `lines()`: a compiler may print text that is not UTF-8, and one bad
        // line must not end the reading.
        while reader
            .read_until(b'\n', &mut bytes)
            .is_ok_and(|read| read > 0)
        {
            let text = String::from_utf8_lossy(&bytes)
                .trim_end_matches(['\r', '\n'])
                .to_owned();
            bytes.clear();
            let mut shared = shared.lock().expect("the job's lock");
            if shared.lines.len() >= MAX_LINES {
                shared.lines.drain(..MAX_LINES / 10);
            }
            shared.lines.push(Line { text, error });
            drop(shared);
            waker();
        }
    })
}

/// Stops the programs `pid` started, which killing `pid` alone leaves running on Windows.
#[cfg(windows)]
fn kill_tree(pid: u32) {
    let mut command = Command::new("taskkill");
    command
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::probe::hide_console(&mut command);
    let _ = command.status();
}

/// Stops the process group `pid` leads ([`Job::start`] gives each job its own), so the
/// compilers and linkers a build started stop with it rather than when their pipes close.
#[cfg(unix)]
fn kill_tree(pid: u32) {
    let _ = Command::new("kill")
        .args(["-TERM", "--", &format!("-{pid}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(any(windows, unix)))]
fn kill_tree(_pid: u32) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    /// Set for the child process of the cancelling test: it waits to be stopped.
    const WAITER: &str = "ACKEE_LAUNCHER_CORE_JOB_WAITER";

    fn wait_until(job: &Job, what: impl Fn(&Job) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !what(job) {
            assert!(
                Instant::now() < deadline,
                "the job did not get there: {job:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_job_keeps_what_the_program_prints_and_wakes_the_window() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let waker: Waker = {
            let wakes = wakes.clone();
            Arc::new(move || {
                wakes.fetch_add(1, Ordering::SeqCst);
            })
        };
        // The test program lists its own tests: several lines, then success.
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.arg("--list");
        let job = Job::start("Listing tests", command, waker).unwrap();
        wait_until(&job, |job| !job.is_running());
        assert_eq!(job.state(), JobState::Finished { success: true });
        assert!(job.text().contains("a_job_keeps_what_the_program_prints"));
        let count = job.line_count();
        assert!(count > 3, "{count} lines");
        assert_eq!(job.lines_from(count - 1).len(), 1);
        assert!(job.lines_from(count + 10).is_empty());
        assert_eq!(job.lines_in(0..2).len(), 2);
        assert_eq!(job.lines_in(count - 1..count + 50).len(), 1);
        assert!(job.lines_in(count + 5..count + 9).is_empty());
        assert!(
            wakes.load(Ordering::SeqCst) > count,
            "a wake for every line and one for the end"
        );
        job.cancel();
        assert_eq!(
            job.state(),
            JobState::Finished { success: true },
            "cancelling what has ended changes nothing"
        );

        // A program that fails says so, and one that is not there is an error at once.
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.arg("--no-such-option-anywhere");
        let failing = Job::start("Failing", command, Arc::new(|| {})).unwrap();
        wait_until(&failing, |job| !job.is_running());
        assert_eq!(failing.state(), JobState::Finished { success: false });
        assert!(
            failing.lines_from(0).iter().any(|line| line.error),
            "its complaint came on the error stream"
        );
        let missing = Job::start(
            "Missing",
            Command::new("no_such_program_anywhere"),
            Arc::new(|| {}),
        );
        assert!(missing.unwrap_err().contains("cannot start"));
    }

    /// What the cancelled job runs: a program that prints a line and then waits far longer
    /// than the test does.
    #[test]
    fn waits_to_be_stopped() {
        if std::env::var_os(WAITER).is_none() {
            return;
        }
        println!("waiting");
        std::thread::sleep(Duration::from_secs(600));
    }

    #[test]
    fn a_running_job_can_be_cancelled() {
        if std::env::var_os(WAITER).is_some() {
            return;
        }
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["job::tests::waits_to_be_stopped", "--exact", "--nocapture"])
            .env(WAITER, "1");
        let job = Job::start("Waiting", command, Arc::new(|| {})).unwrap();
        wait_until(&job, |job| job.text().contains("waiting"));
        assert!(job.is_running());
        let started = Instant::now();
        job.cancel();
        assert_eq!(job.state(), JobState::Cancelled);
        // Its streams close, which is how the job knows it is gone.
        wait_until(&job, |job| {
            job.lines_from(0).len() < MAX_LINES && job.state() == JobState::Cancelled
        });
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "cancelling does not wait for the program"
        );
    }

    /// A build is a tree: cargo starts rustc, which starts the linker. Stopping the job stops a
    /// grandchild too, which on Unix would otherwise outlive it.
    #[cfg(unix)]
    #[test]
    fn cancelling_stops_what_the_job_started() {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 300 & echo grandchild $!; wait"]);
        let job = Job::start("Tree", command, Arc::new(|| {})).unwrap();
        wait_until(&job, |job| job.text().contains("grandchild "));
        let pid: u32 = job
            .text()
            .split_whitespace()
            .skip_while(|word| *word != "grandchild")
            .nth(1)
            .and_then(|pid| pid.parse().ok())
            .expect("the shell printed its child's id");
        let alive = |pid: u32| {
            Command::new("kill")
                .args(["-0", &pid.to_string()])
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        };
        assert!(alive(pid));
        job.cancel();
        let deadline = Instant::now() + Duration::from_secs(10);
        while alive(pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            !alive(pid),
            "the grandchild {pid} outlived the cancelled job"
        );
    }
}
