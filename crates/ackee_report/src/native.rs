//! Native crashes (Phase 29b): access violations, stack overflows, illegal instructions.
//!
//! A process that faulted is the worst place to write a report: its heap may be broken and
//! its stack gone. So the game starts a **monitor** — its own executable again, with
//! [`MONITOR_FLAG`] — and keeps it told what a report needs as the run goes (the context on
//! every change, the frame about once a second, the panic counts). On a fault, the crash
//! handler `crash-handler` installs sends the exception code and asks the monitor for a
//! minidump, which the monitor writes from outside (`minidumper`), with `report.json` beside
//! it. When the game exits, its connections close and the monitor exits with it.
//!
//! Two connections: the crash handler owns one and does nothing else with it, so a fault
//! while the other is in use cannot leave the handler waiting on it.
//!
//! An abort (`std::process::abort`, a panic while panicking) ends a process on Windows through
//! `__fastfail`, which no handler sees; Rust panics unwind and are reported by the panic hook.

/// The argument that makes an executable the crash monitor:
/// `<exe> --crash-monitor <socket> <crash dir>`.
pub const MONITOR_FLAG: &str = "--crash-monitor";

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use imp::{context_changed, frame_changed, panics_changed};
#[cfg(not(target_arch = "wasm32"))]
pub use imp::{run_monitor, start_monitor};

#[cfg(target_arch = "wasm32")]
pub(crate) fn context_changed() {}
#[cfg(target_arch = "wasm32")]
pub(crate) fn frame_changed(_frame: u64, _uptime_secs: f64) {}
#[cfg(target_arch = "wasm32")]
pub(crate) fn panics_changed(_count: u64, _recent: &[String]) {}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use std::path::{Path, PathBuf};
    use std::process::Child;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Mutex, MutexGuard, OnceLock};
    use std::time::{Duration, Instant, SystemTime};

    use minidumper::{Client, LoopAction, MinidumpBinary, Server, ServerHandler, SocketName};

    use super::MONITOR_FLAG;
    use crate::compose::{compose, crash_dir, log_file_tail, write_into};
    use crate::context::Snapshot;
    use crate::report::ReportKind;

    /// Message kinds from the game to the monitor.
    const CONTEXT: u32 = 1;
    const FRAME: u32 = 2;
    const EXCEPTION: u32 = 3;
    const PANICS: u32 = 4;

    /// How long the game waits for its monitor to come up.
    const CONNECT_WITHIN: Duration = Duration::from_secs(3);

    /// How many log lines a native report carries.
    const LOG_TAIL: usize = 500;

    struct Monitor {
        /// Context, frames and panic counts.
        messages: Mutex<Client>,
        _handler: crash_handler::CrashHandler,
        _process: Child,
    }

    static MONITOR: OnceLock<Monitor> = OnceLock::new();

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn socket_path() -> PathBuf {
        std::env::temp_dir().join(format!("ackee-crash-{}", std::process::id()))
    }

    fn connect(socket: &Path) -> Result<Client, String> {
        let started = Instant::now();
        loop {
            match Client::with_name(SocketName::Path(socket)) {
                Ok(client) => return Ok(client),
                Err(error) if started.elapsed() > CONNECT_WITHIN => {
                    return Err(format!("the crash monitor did not answer: {error}"));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    /// Starts the crash monitor for this process: `exe` (normally this executable) run with
    /// [`MONITOR_FLAG`], writing into the crash directory [`crate::install`] was given. Once
    /// per process; fails, and leaves panics the only thing reported, if the hook is not
    /// installed or the monitor does not come up.
    #[expect(
        unsafe_code,
        reason = "the crash handler's event is installed through an unsafe constructor"
    )]
    pub fn start_monitor(exe: &Path) -> Result<(), String> {
        if MONITOR.get().is_some() {
            return Ok(());
        }
        let settings = crate::hook::settings().ok_or("crash reports are not set up")?;
        let socket = socket_path();
        let _ = std::fs::remove_file(&socket);
        let process = std::process::Command::new(exe)
            .arg(MONITOR_FLAG)
            .arg(&socket)
            .arg(&settings.dir)
            .stdin(std::process::Stdio::null())
            .spawn()
            .map_err(|error| format!("cannot start the crash monitor: {error}"))?;
        let crashes = connect(&socket)?;
        let messages = connect(&socket)?;
        let event = move |context: &crash_handler::CrashContext| {
            // Nothing here may allocate: the heap may be what failed. The code goes from the
            // stack, and the dump request waits for the monitor to finish.
            #[cfg(windows)]
            let _ = crashes.send_message(EXCEPTION, context.exception_code.to_le_bytes());
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let _ = crashes.send_message(EXCEPTION, context.siginfo.ssi_signo.to_le_bytes());
            // The Mach exception's kind (`EXC_BAD_ACCESS`...), or 0 where there is none.
            #[cfg(target_os = "macos")]
            let _ = crashes.send_message(
                EXCEPTION,
                context
                    .exception
                    .map_or(0, |exception| exception.kind)
                    .to_le_bytes(),
            );
            let _ = crashes.ping();
            crash_handler::CrashEventResult::Handled(crashes.request_dump(context).is_ok())
        };
        // SAFETY: the event runs in a crashed process. It touches only the connection it
        // owns and values on its own stack, and allocates nothing, as `make_crash_event`
        // requires.
        let handler =
            crash_handler::CrashHandler::attach(unsafe { crash_handler::make_crash_event(event) })
                .map_err(|error| format!("cannot install the crash handler: {error}"))?;
        #[cfg(any(target_os = "linux", target_os = "android"))]
        handler.set_ptracer(Some(process.id()));
        let _ = MONITOR.set(Monitor {
            messages: Mutex::new(messages),
            _handler: handler,
            _process: process,
        });
        context_changed();
        Ok(())
    }

    fn send(kind: u32, message: &[u8]) {
        if let Some(monitor) = MONITOR.get() {
            let _ = lock(&monitor.messages).send_message(kind, message);
        }
    }

    pub(crate) fn context_changed() {
        if MONITOR.get().is_some()
            && let Ok(json) = serde_json::to_vec(&crate::context::snapshot())
        {
            send(CONTEXT, &json);
        }
    }

    pub(crate) fn frame_changed(frame: u64, uptime_secs: f64) {
        let mut message = [0; 16];
        message[..8].copy_from_slice(&frame.to_le_bytes());
        message[8..].copy_from_slice(&uptime_secs.to_le_bytes());
        send(FRAME, &message);
    }

    pub(crate) fn panics_changed(count: u64, recent: &[String]) {
        if MONITOR.get().is_some()
            && let Ok(json) = serde_json::to_vec(&(count, recent))
        {
            send(PANICS, &json);
        }
    }

    /// What the monitor has heard.
    struct Handler {
        root: PathBuf,
        run: Mutex<Snapshot>,
        code: Mutex<Option<u32>>,
        dir: Mutex<Option<PathBuf>>,
    }

    impl ServerHandler for Handler {
        fn create_minidump_file(&self) -> std::io::Result<(std::fs::File, PathBuf)> {
            let dir = crash_dir(&self.root, SystemTime::now())?;
            let path = dir.join(crate::MINIDUMP_FILE);
            let file = std::fs::File::create(&path)?;
            *lock(&self.dir) = Some(dir);
            Ok((file, path))
        }

        fn on_minidump_created(
            &self,
            result: Result<MinidumpBinary, minidumper::Error>,
        ) -> LoopAction {
            let written = result.map_err(|error| error.to_string());
            let run = lock(&self.run).clone();
            let log_tail = run
                .log_file
                .as_deref()
                .map(|file| log_file_tail(file, LOG_TAIL))
                .unwrap_or_default();
            let mut detail = describe(*lock(&self.code));
            if let Err(error) = &written {
                detail = format!("{detail}; the minidump could not be written: {error}");
            }
            let report = compose(
                ReportKind::Native,
                run,
                None,
                Some(detail),
                &log_tail,
                SystemTime::now(),
            );
            let dir = lock(&self.dir).clone();
            let dir = match dir {
                Some(dir) => Ok(dir),
                None => crash_dir(&self.root, SystemTime::now()),
            };
            if let Err(error) = dir.and_then(|dir| write_into(&dir, &report)) {
                eprintln!("the crash monitor could not write a report: {error}");
            }
            LoopAction::Exit
        }

        fn on_message(&self, kind: u32, buffer: Vec<u8>) {
            match kind {
                CONTEXT => {
                    if let Ok(run) = serde_json::from_slice::<Snapshot>(&buffer) {
                        *lock(&self.run) = run;
                    }
                }
                FRAME if buffer.len() == 16 => {
                    let mut frame = [0; 8];
                    let mut uptime = [0; 8];
                    frame.copy_from_slice(&buffer[..8]);
                    uptime.copy_from_slice(&buffer[8..]);
                    let mut run = lock(&self.run);
                    run.frame = u64::from_le_bytes(frame);
                    run.uptime_secs = f64::from_le_bytes(uptime);
                }
                EXCEPTION if buffer.len() == 4 => {
                    let mut code = [0; 4];
                    code.copy_from_slice(&buffer);
                    *lock(&self.code) = Some(u32::from_le_bytes(code));
                }
                PANICS => {
                    if let Ok((count, recent)) =
                        serde_json::from_slice::<(u64, Vec<String>)>(&buffer)
                    {
                        let mut run = lock(&self.run);
                        run.caught_panics = count;
                        run.recent_panics = recent;
                    }
                }
                _ => {}
            }
        }

        fn on_client_disconnected(&self, connected: usize) -> LoopAction {
            // The game closed both connections: it exited, normally or not.
            match connected {
                0 => LoopAction::Exit,
                _ => LoopAction::Continue,
            }
        }
    }

    /// A fault's code, and what it means where it is a common one.
    fn describe(code: Option<u32>) -> String {
        let Some(code) = code else {
            return "a native crash".to_owned();
        };
        if cfg!(target_os = "macos") {
            // Mach exception kinds, from <mach/exception_types.h>.
            let name = match code {
                1 => Some("EXC_BAD_ACCESS"),
                2 => Some("EXC_BAD_INSTRUCTION"),
                3 => Some("EXC_ARITHMETIC"),
                5 => Some("EXC_SOFTWARE"),
                6 => Some("EXC_BREAKPOINT"),
                10 => Some("EXC_CRASH"),
                11 => Some("EXC_RESOURCE"),
                12 => Some("EXC_GUARD"),
                _ => None,
            };
            return match name {
                Some(name) => format!("Mach exception {code} ({name})"),
                None => format!("Mach exception {code}"),
            };
        }
        let meaning = if cfg!(windows) {
            match code {
                0xC000_0005 => Some("access violation"),
                0xC000_00FD => Some("stack overflow"),
                0xC000_001D => Some("illegal instruction"),
                0xC000_0094 => Some("integer division by zero"),
                0xC000_0409 => Some("stack buffer overrun"),
                0xC000_0374 => Some("heap corruption"),
                0x8000_0003 => Some("breakpoint"),
                0xE06D_7363 => Some("an uncaught C++ exception"),
                _ => None,
            }
        } else {
            match code {
                4 => Some("SIGILL"),
                6 => Some("SIGABRT"),
                7 => Some("SIGBUS"),
                8 => Some("SIGFPE"),
                11 => Some("SIGSEGV"),
                _ => None,
            }
        };
        match (cfg!(windows), meaning) {
            (true, Some(meaning)) => format!("exception 0x{code:08X} ({meaning})"),
            (true, None) => format!("exception 0x{code:08X}"),
            (false, Some(meaning)) => format!("signal {code} ({meaning})"),
            (false, None) => format!("signal {code}"),
        }
    }

    /// Runs the crash monitor until the game it serves exits or crashes. `args` are what
    /// followed [`MONITOR_FLAG`]: the socket and the crash directory.
    pub fn run_monitor(args: &[String]) -> Result<(), String> {
        let [socket, root] = args else {
            return Err(format!("usage: {MONITOR_FLAG} <socket> <crash dir>"));
        };
        let socket = PathBuf::from(socket);
        let mut server = Server::with_name(SocketName::Path(&socket))
            .map_err(|error| format!("the crash monitor cannot listen: {error}"))?;
        let handler = Handler {
            root: PathBuf::from(root),
            run: Mutex::new(Snapshot::default()),
            code: Mutex::new(None),
            dir: Mutex::new(None),
        };
        let stop = AtomicBool::new(false);
        let served = server.run(Box::new(handler), &stop, None);
        drop(server);
        let _ = std::fs::remove_file(&socket);
        served.map_err(|error| format!("the crash monitor stopped: {error}"))
    }

    #[cfg(test)]
    mod tests {
        use super::describe;

        #[test]
        fn codes_are_named() {
            assert_eq!(describe(None), "a native crash");
            if cfg!(windows) {
                assert_eq!(
                    describe(Some(0xC000_0005)),
                    "exception 0xC0000005 (access violation)"
                );
                assert_eq!(describe(Some(0x1234)), "exception 0x00001234");
            } else if cfg!(target_os = "macos") {
                assert_eq!(describe(Some(1)), "Mach exception 1 (EXC_BAD_ACCESS)");
                assert_eq!(describe(Some(99)), "Mach exception 99");
            } else {
                assert_eq!(describe(Some(11)), "signal 11 (SIGSEGV)");
            }
        }
    }
}
