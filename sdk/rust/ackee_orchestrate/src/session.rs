//! A program's lifetime inside one Orchestrator component.

use std::path::PathBuf;
use std::time::Duration;

use ackee::{Context, LogLevel};
use tokio::runtime::Runtime;

use crate::{context, pin};

/// How to start a program, from the Orchestrator component's properties.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// Host-driven time for lifecycle and event hooks (`StartOptions::deterministic`).
    pub deterministic: bool,
    /// The Python interpreter for landlines; `None` uses `ORCH_PYTHON`, then `python3`.
    pub python: Option<PathBuf>,
    /// How long shutting down waits for landline processes (`StartOptions::shutdown_grace`).
    pub shutdown_grace: Duration,
}

/// The generated `scripts` crate's API. [`module!`](crate::module) implements it.
pub trait ScriptsHandle: Sized {
    fn start(runtime: &Runtime, settings: &Settings) -> Result<Self, String>;
    fn ready(&mut self, runtime: &Runtime) -> Result<(), String>;
    fn tick(&mut self, runtime: &Runtime, dt: f64) -> Result<(), String>;
    fn fixed_tick(&mut self, runtime: &Runtime, step: f64) -> Result<(), String>;
    fn stop_requested(&self) -> bool;
    fn send(&self, name: &str, payload: &str) -> Result<(), String>;
    fn shutdown(self, runtime: &Runtime) -> Result<(), String>;
}

enum State<H> {
    /// Not started: before play begins, or after hot reload recreated the component.
    Idle,
    Running {
        runtime: Runtime,
        scripts: H,
        grace: Duration,
    },
    /// Shut down, failed or stopped by the program; it doesn't start again.
    Stopped,
}

/// Starts, ticks and stops one program. Every call that can run program code takes the
/// callback's context, so `host engine` functions work during it.
pub struct Session<H: ScriptsHandle> {
    state: State<H>,
}

impl<H: ScriptsHandle> Default for Session<H> {
    fn default() -> Self {
        Self { state: State::Idle }
    }
}

impl<H: ScriptsHandle> std::fmt::Debug for Session<H> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.state {
            State::Idle => "Session(idle)",
            State::Running { .. } => "Session(running)",
            State::Stopped => "Session(stopped)",
        })
    }
}

fn log(level: LogLevel, message: &str) {
    ackee::log(level, message);
}

impl<H: ScriptsHandle> Session<H> {
    /// Starts the program if it hasn't started yet.
    pub fn begin(&mut self, ctx: &mut Context<'_>, settings: &Settings) {
        self.begin_in(Some(ctx), settings);
    }

    /// Runs the program's `on_tick` hooks and events, starting it first if needed (a component
    /// recreated by hot reload has already begun play, so it starts here).
    pub fn tick(&mut self, ctx: &mut Context<'_>, settings: &Settings, delta_seconds: f32) {
        self.tick_in(Some(ctx), settings, delta_seconds);
    }

    /// Runs the program's `on_fixed_tick` hooks and events, starting it first if needed.
    pub fn fixed_tick(&mut self, ctx: &mut Context<'_>, settings: &Settings, step_seconds: f32) {
        self.fixed_tick_in(Some(ctx), settings, step_seconds);
    }

    /// Queues a message for the program's `on message` handlers; false if it isn't running.
    pub fn send(&self, name: &str, payload: &str) -> bool {
        match &self.state {
            State::Running { scripts, .. } => match scripts.send(name, payload) {
                Ok(()) => true,
                Err(error) => {
                    log(
                        LogLevel::Warn,
                        &format!("OrchestrateLang message not sent: {error}"),
                    );
                    false
                }
            },
            _ => false,
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(self.state, State::Running { .. })
    }

    /// Shuts the program down (its `on_stop` hooks run with the context).
    pub fn end(&mut self, ctx: &mut Context<'_>) {
        self.stop_in(Some(ctx));
    }

    fn begin_in(&mut self, ctx: Option<&mut Context<'_>>, settings: &Settings) {
        if !matches!(self.state, State::Idle) {
            return;
        }
        pin::pin_this_library();
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                log(
                    LogLevel::Error,
                    &format!("cannot create the OrchestrateLang runtime: {error}"),
                );
                self.state = State::Stopped;
                return;
            }
        };
        let started = context::scope(ctx, || {
            let mut scripts = H::start(&runtime, settings)?;
            scripts.ready(&runtime)?;
            Ok::<_, String>(scripts)
        });
        match started {
            Ok(scripts) => {
                self.state = State::Running {
                    runtime,
                    scripts,
                    grace: settings.shutdown_grace,
                };
            }
            Err(error) => {
                log(
                    LogLevel::Error,
                    &format!("the OrchestrateLang program failed to start: {error}"),
                );
                runtime.shutdown_timeout(settings.shutdown_grace);
                self.state = State::Stopped;
            }
        }
    }

    fn tick_in(&mut self, mut ctx: Option<&mut Context<'_>>, settings: &Settings, dt: f32) {
        self.begin_in(ctx.as_deref_mut(), settings);
        self.step(ctx, "tick", |scripts, runtime| {
            scripts.tick(runtime, f64::from(dt))
        });
    }

    fn fixed_tick_in(&mut self, mut ctx: Option<&mut Context<'_>>, settings: &Settings, step: f32) {
        self.begin_in(ctx.as_deref_mut(), settings);
        self.step(ctx, "fixed tick", |scripts, runtime| {
            scripts.fixed_tick(runtime, f64::from(step))
        });
    }

    fn step(
        &mut self,
        mut ctx: Option<&mut Context<'_>>,
        what: &str,
        run: impl FnOnce(&mut H, &Runtime) -> Result<(), String>,
    ) {
        let State::Running {
            runtime, scripts, ..
        } = &mut self.state
        else {
            return;
        };
        let stop = match context::scope(ctx.as_deref_mut(), || run(scripts, runtime)) {
            Err(error) => {
                log(
                    LogLevel::Error,
                    &format!("the OrchestrateLang {what} failed: {error}; stopping the program"),
                );
                true
            }
            Ok(()) if scripts.stop_requested() => {
                log(
                    LogLevel::Info,
                    "the OrchestrateLang program called stop_orch(); stopping it",
                );
                true
            }
            Ok(()) => false,
        };
        if stop {
            self.stop_in(ctx);
        }
    }

    fn stop_in(&mut self, ctx: Option<&mut Context<'_>>) {
        let State::Running {
            runtime,
            scripts,
            grace,
        } = std::mem::replace(&mut self.state, State::Stopped)
        else {
            return;
        };
        if let Err(error) = context::scope(ctx, || scripts.shutdown(&runtime)) {
            log(
                LogLevel::Warn,
                &format!("the OrchestrateLang program didn't shut down cleanly: {error}"),
            );
        }
        runtime.shutdown_timeout(grace);
    }
}

impl<H: ScriptsHandle> Drop for Session<H> {
    /// A component destroyed without `on_end_play` (hot reload, unloading) still shuts its
    /// program down; host functions called from its `on_stop` hooks do nothing.
    fn drop(&mut self) {
        self.stop_in(None);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    type Log = Arc<Mutex<Vec<String>>>;

    thread_local! {
        static SCRIPT: std::cell::RefCell<Option<Fake>> = const { std::cell::RefCell::new(None) };
    }

    /// What the next started fake does, and where it records calls.
    #[derive(Clone, Default)]
    struct Fake {
        log: Log,
        fail_start: bool,
        fail_tick_at: Option<usize>,
        stop_after_ticks: Option<usize>,
    }

    struct FakeScripts {
        fake: Fake,
        ticks: usize,
    }

    impl FakeScripts {
        fn record(&self, event: impl Into<String>) {
            self.fake.log.lock().unwrap().push(event.into());
        }
    }

    impl ScriptsHandle for FakeScripts {
        fn start(_: &Runtime, settings: &Settings) -> Result<Self, String> {
            let fake = SCRIPT.with(|s| s.borrow().clone()).expect("a fake is set");
            fake.log
                .lock()
                .unwrap()
                .push(format!("start deterministic={}", settings.deterministic));
            if fake.fail_start {
                return Err("bad program".into());
            }
            Ok(Self { fake, ticks: 0 })
        }
        fn ready(&mut self, _: &Runtime) -> Result<(), String> {
            self.record("ready");
            Ok(())
        }
        fn tick(&mut self, _: &Runtime, dt: f64) -> Result<(), String> {
            self.ticks += 1;
            self.record(format!("tick {dt}"));
            if self.fake.fail_tick_at == Some(self.ticks) {
                return Err("tick exploded".into());
            }
            Ok(())
        }
        fn fixed_tick(&mut self, _: &Runtime, step: f64) -> Result<(), String> {
            self.record(format!("fixed {step}"));
            Ok(())
        }
        fn stop_requested(&self) -> bool {
            self.fake.stop_after_ticks.is_some_and(|n| self.ticks >= n)
        }
        fn send(&self, name: &str, payload: &str) -> Result<(), String> {
            self.record(format!("send {name} {payload}"));
            Ok(())
        }
        fn shutdown(self, _: &Runtime) -> Result<(), String> {
            self.record("shutdown");
            Ok(())
        }
    }

    fn fake(fake: Fake) -> Log {
        let log = fake.log.clone();
        SCRIPT.with(|s| *s.borrow_mut() = Some(fake));
        log
    }

    fn events(log: &Log) -> Vec<String> {
        log.lock().unwrap().clone()
    }

    #[test]
    fn starts_on_first_tick_runs_and_shuts_down_once() {
        let log = fake(Fake::default());
        let settings = Settings {
            deterministic: true,
            ..Settings::default()
        };
        let mut session = Session::<FakeScripts>::default();
        assert!(!session.send("hello", "x"), "not running yet");
        // A component recreated by hot reload never sees on_begin_play: ticking starts it.
        session.tick_in(None, &settings, 0.5);
        session.fixed_tick_in(None, &settings, 0.25);
        assert!(session.is_running());
        assert!(session.send("hello", "world"));
        session.begin_in(None, &settings);
        session.stop_in(None);
        session.tick_in(None, &settings, 0.5);
        assert!(!session.is_running());
        drop(session);
        assert_eq!(
            events(&log),
            [
                "start deterministic=true",
                "ready",
                "tick 0.5",
                "fixed 0.25",
                "send hello world",
                "shutdown",
            ],
            "starts once, and a stopped program doesn't start again"
        );
    }

    #[test]
    fn a_failed_start_or_tick_stops_the_program() {
        let log = fake(Fake {
            fail_start: true,
            ..Fake::default()
        });
        let mut session = Session::<FakeScripts>::default();
        session.tick_in(None, &Settings::default(), 0.25);
        session.tick_in(None, &Settings::default(), 0.25);
        assert!(!session.is_running());
        assert_eq!(events(&log), ["start deterministic=false"]);

        let log = fake(Fake {
            fail_tick_at: Some(2),
            ..Fake::default()
        });
        let mut session = Session::<FakeScripts>::default();
        for _ in 0..4 {
            session.tick_in(None, &Settings::default(), 0.25);
        }
        assert_eq!(
            events(&log),
            [
                "start deterministic=false",
                "ready",
                "tick 0.25",
                "tick 0.25",
                "shutdown"
            ]
        );
    }

    #[test]
    fn stop_orch_stops_the_program_and_dropping_shuts_it_down() {
        let log = fake(Fake {
            stop_after_ticks: Some(1),
            ..Fake::default()
        });
        let mut session = Session::<FakeScripts>::default();
        session.tick_in(None, &Settings::default(), 0.25);
        session.tick_in(None, &Settings::default(), 0.25);
        assert_eq!(
            events(&log),
            [
                "start deterministic=false",
                "ready",
                "tick 0.25",
                "shutdown"
            ]
        );

        let log = fake(Fake::default());
        let mut session = Session::<FakeScripts>::default();
        session.tick_in(None, &Settings::default(), 0.25);
        drop(session);
        assert_eq!(events(&log).last().map(String::as_str), Some("shutdown"));
    }
}
