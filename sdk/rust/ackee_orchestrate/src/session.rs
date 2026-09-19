//! A program's lifetime inside one Orchestrator component.

use std::path::PathBuf;
use std::time::Duration;

use ackee::{Context, Entity, LogLevel};
use tokio::runtime::Runtime;

use crate::registry::{self, Claim, WorldId};
use crate::{context, pin};

/// How to start a program, from the Orchestrator component's properties.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The generated module's name, for messages that have to say which program is meant.
    /// [`module!`](crate::module) fills it in.
    pub module: &'static str,
    /// Host-driven time for lifecycle and event hooks (`StartOptions::deterministic`).
    pub deterministic: bool,
    /// The Python interpreter for landlines; `None` uses `ORCH_PYTHON`, then `python3`.
    pub python: Option<PathBuf>,
    /// How long shutting down waits for landline processes (`StartOptions::shutdown_grace`).
    pub shutdown_grace: Duration,
    /// Whether the runtime gets Tokio's IO driver, which is what child processes (landline
    /// serverlets) are built on.
    ///
    /// Off for a program that only ticks and handles events, and that is worth a great deal:
    /// with the IO driver on, a tick that has to park does so through the operating system's
    /// poller, about 12.7 us a frame on an M2 -- more than ten times everything else an update
    /// does. Off, it parks on a condvar; and since OrchestrateLang 0.7 a tick whose body never
    /// waits runs on the calling thread and parks nowhere at all.
    ///
    /// [`module!`](crate::module) sets it from the generated crate's `NEEDS_IO_DRIVER` (the
    /// compiler's answer, covering imported modules) or from `[orchestrate] io_driver = true`
    /// in `ackee.toml`, which forces it on. Starting a program on a runtime that lacks a driver
    /// it needs is an error the generated crate reports, never a hang.
    pub io_driver: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            module: "",
            deterministic: false,
            python: None,
            shutdown_grace: Duration::ZERO,
            io_driver: true,
        }
    }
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
    /// Another Orchestrator in this world already owns the program. This one never starts one
    /// of its own, and says so once rather than every frame.
    Duplicate,
    /// Shut down, failed or stopped by the program; it doesn't start again.
    Stopped,
}

/// The world's program, claimed while this session runs it.
#[derive(Debug, Clone, Copy)]
struct Owned {
    world: WorldId,
    entity: Entity,
}

/// Starts, ticks and stops one program. Every call that can run program code takes the
/// callback's context, so `host engine` functions work during it.
pub struct Session<H: ScriptsHandle> {
    state: State<H>,
    /// Set while this session holds the world's program, so every path that stops it -- end of
    /// play, a failure, `stop_orch()`, being dropped by hot reload -- can release the claim
    /// exactly once, including `Drop`, which has no context to ask the world about.
    owned: Option<Owned>,
    /// The module's name, kept from the settings that started the program so that shutting
    /// down can name it too (`Drop` has no settings).
    module: &'static str,
}

impl<H: ScriptsHandle> Default for Session<H> {
    fn default() -> Self {
        Self {
            state: State::Idle,
            owned: None,
            module: "",
        }
    }
}

impl<H: ScriptsHandle> std::fmt::Debug for Session<H> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.state {
            State::Idle => "Session(idle)",
            State::Running { .. } => "Session(running)",
            State::Duplicate => "Session(duplicate)",
            State::Stopped => "Session(stopped)",
        })
    }
}

fn log(level: LogLevel, message: &str) {
    ackee::log(level, message);
}

/// The module's name for messages, or a stand-in when nothing filled it in.
fn module_name(settings: &Settings) -> &str {
    if settings.module.is_empty() {
        "this OrchestrateLang module"
    } else {
        settings.module
    }
}

impl<H: ScriptsHandle> Session<H> {
    /// Starts the program if it hasn't started yet, unless another Orchestrator in this world
    /// already owns it.
    ///
    /// `settings` is asked for only when the program actually starts, so a running session's
    /// callbacks build nothing per frame.
    pub fn begin(&mut self, ctx: &mut Context<'_>, settings: impl FnOnce() -> Settings) {
        let owner = self.owner_if_starting(ctx);
        self.begin_in(Some(ctx), owner, settings);
    }

    /// Runs the program's `on_tick` hooks and events, starting it first if needed (a component
    /// recreated by hot reload has already begun play, so it starts here).
    pub fn tick(
        &mut self,
        ctx: &mut Context<'_>,
        settings: impl FnOnce() -> Settings,
        delta_seconds: f32,
    ) {
        let owner = self.owner_if_starting(ctx);
        self.tick_in(Some(ctx), owner, settings, delta_seconds);
    }

    /// Runs the program's `on_fixed_tick` hooks and events, starting it first if needed.
    pub fn fixed_tick(
        &mut self,
        ctx: &mut Context<'_>,
        settings: impl FnOnce() -> Settings,
        step_seconds: f32,
    ) {
        let owner = self.owner_if_starting(ctx);
        self.fixed_tick_in(Some(ctx), owner, settings, step_seconds);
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

    /// Whether this component was refused because another Orchestrator in the same world
    /// already owns the program.
    pub fn is_duplicate(&self) -> bool {
        matches!(self.state, State::Duplicate)
    }

    /// The world and entity a callback's context names, but only when this session might be
    /// about to claim the world's program.
    ///
    /// Asking the engine which world it is crosses the C ABI, and the answer is only ever read
    /// by `begin_in`, which does nothing once the program is running. A game ticks far more
    /// often than it starts, so a running session asks nothing.
    fn owner_if_starting(&self, ctx: &Context<'_>) -> Option<Owned> {
        if !matches!(self.state, State::Idle) {
            return None;
        }
        Some(Owned {
            world: ctx.world_id(),
            entity: ctx.entity(),
        })
    }

    /// Shuts the program down (its `on_stop` hooks run with the context).
    pub fn end(&mut self, ctx: &mut Context<'_>) {
        self.stop_in(Some(ctx));
    }

    /// Starts the program, claiming the world's one program first.
    ///
    /// `owner` is the world and entity from the callback's context; `None` skips claiming and
    /// is only used by this module's own tests, which have no world.
    fn begin_in(
        &mut self,
        ctx: Option<&mut Context<'_>>,
        owner: Option<Owned>,
        settings: impl FnOnce() -> Settings,
    ) {
        if !matches!(self.state, State::Idle) {
            return;
        }
        let settings = settings();
        let settings = &settings;
        // One program, one runtime, per module per world. A second Orchestrator says so once
        // and stays out of the way rather than quietly starting a runtime of its own.
        if let Some(owner) = owner {
            match registry::claim(owner.world, owner.entity) {
                Claim::Granted => self.owned = Some(owner),
                Claim::Taken { owner: holder } => {
                    log(
                        LogLevel::Error,
                        &format!(
                            "`{module}` already runs its OrchestrateLang program on entity {holder} \
                             in this world; the Orchestrator on entity {mine} will not start a \
                             second one. One Orchestrator runs the whole program: put workers, \
                             events and tasks inside it instead of adding components.",
                            module = module_name(settings),
                            holder = holder.index(),
                            mine = owner.entity.index(),
                        ),
                    );
                    self.state = State::Duplicate;
                    return;
                }
            }
        }
        pin::pin_this_library();
        let mut builder = tokio::runtime::Builder::new_current_thread();
        // Time always: `sleep` and landline budgets need it, and it costs nothing per tick.
        // The IO driver only when the program can start a process, because enabling it makes
        // every tick's park a system call.
        if settings.io_driver {
            builder.enable_all();
        } else {
            builder.enable_time();
        }
        let runtime = match builder.build() {
            Ok(runtime) => runtime,
            Err(error) => {
                log(
                    LogLevel::Error,
                    &format!("cannot create the OrchestrateLang runtime: {error}"),
                );
                self.state = State::Stopped;
                self.release();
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
                self.module = settings.module;
                log(
                    LogLevel::Info,
                    &format!(
                        "`{}` started its OrchestrateLang program",
                        module_name(settings)
                    ),
                );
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
                self.release();
            }
        }
    }

    fn tick_in(
        &mut self,
        mut ctx: Option<&mut Context<'_>>,
        owner: Option<Owned>,
        settings: impl FnOnce() -> Settings,
        dt: f32,
    ) {
        self.begin_in(ctx.as_deref_mut(), owner, settings);
        self.step(ctx, "tick", |scripts, runtime| {
            scripts.tick(runtime, f64::from(dt))
        });
    }

    fn fixed_tick_in(
        &mut self,
        mut ctx: Option<&mut Context<'_>>,
        owner: Option<Owned>,
        settings: impl FnOnce() -> Settings,
        step: f32,
    ) {
        self.begin_in(ctx.as_deref_mut(), owner, settings);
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
        let running = std::mem::replace(&mut self.state, State::Stopped);
        // Releasing before the early return matters: a session that claimed the world but never
        // reached `Running` must not keep the world's program to itself.
        let State::Running {
            runtime,
            scripts,
            grace,
        } = running
        else {
            self.release();
            return;
        };
        if let Err(error) = context::scope(ctx, || scripts.shutdown(&runtime)) {
            log(
                LogLevel::Warn,
                &format!("the OrchestrateLang program didn't shut down cleanly: {error}"),
            );
        }
        runtime.shutdown_timeout(grace);
        let module = if self.module.is_empty() {
            "the OrchestrateLang module"
        } else {
            self.module
        };
        log(
            LogLevel::Info,
            &format!("`{module}` shut its OrchestrateLang program down"),
        );
        self.release();
    }

    /// Gives up this session's claim on the world's program, if it holds one. Taking the claim
    /// out makes this exactly once, however many stop paths run.
    fn release(&mut self) {
        if let Some(owned) = self.owned.take() {
            registry::release(owned.world, owned.entity);
        }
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
        session.tick_in(None, None, || settings.clone(), 0.5);
        session.fixed_tick_in(None, None, || settings.clone(), 0.25);
        assert!(session.is_running());
        assert!(session.send("hello", "world"));
        session.begin_in(None, None, || settings.clone());
        session.stop_in(None);
        session.tick_in(None, None, || settings.clone(), 0.5);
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
        session.tick_in(None, None, Settings::default, 0.25);
        session.tick_in(None, None, Settings::default, 0.25);
        assert!(!session.is_running());
        assert_eq!(events(&log), ["start deterministic=false"]);

        let log = fake(Fake {
            fail_tick_at: Some(2),
            ..Fake::default()
        });
        let mut session = Session::<FakeScripts>::default();
        for _ in 0..4 {
            session.tick_in(None, None, Settings::default, 0.25);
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

    /// Worlds are numbered by the engine per process; these take their own range.
    fn owned(world: u64, entity: u64) -> Option<Owned> {
        Some(Owned {
            world: 2_000_000 + world,
            entity: Entity::from_bits(entity),
        })
    }

    fn settings() -> Settings {
        Settings {
            module: "demo_orch",
            ..Settings::default()
        }
    }

    #[test]
    fn a_second_orchestrator_in_the_same_world_never_starts_a_second_program() {
        let log = fake(Fake::default());
        let first = owned(1, 10);
        let second = owned(1, 20);

        let mut owner = Session::<FakeScripts>::default();
        owner.begin_in(None, first, settings);
        assert!(owner.is_running());

        // The duplicate must not build a runtime, and must not look running to gameplay code.
        let mut duplicate = Session::<FakeScripts>::default();
        duplicate.begin_in(None, second, settings);
        assert!(duplicate.is_duplicate() && !duplicate.is_running());
        // Ticking it again changes nothing: it stays out of the way and stays quiet.
        duplicate.tick_in(None, second, settings, 0.25);
        assert!(duplicate.is_duplicate() && !duplicate.is_running());
        assert!(
            !duplicate.send("hello", "x"),
            "a duplicate takes no messages"
        );

        assert_eq!(
            events(&log),
            ["start deterministic=false", "ready"],
            "exactly one program started"
        );

        // Dropping the duplicate must not disturb the program the other session owns.
        drop(duplicate);
        assert!(owner.is_running());
        assert_eq!(
            registry::owner(first.unwrap().world),
            Some(first.unwrap().entity)
        );
        drop(owner);
    }

    #[test]
    fn ending_the_owner_lets_another_orchestrator_take_the_world() {
        let log = fake(Fake::default());
        let (first, second) = (owned(2, 10), owned(2, 20));

        let mut owner = Session::<FakeScripts>::default();
        owner.begin_in(None, first, settings);
        owner.stop_in(None);
        assert_eq!(
            registry::owner(first.unwrap().world),
            None,
            "ending the program releases the world"
        );

        // What would have been refused a moment ago now owns the world's program.
        let mut next = Session::<FakeScripts>::default();
        next.begin_in(None, second, settings);
        assert!(next.is_running() && !next.is_duplicate());
        assert_eq!(
            events(&log),
            [
                "start deterministic=false",
                "ready",
                "shutdown",
                "start deterministic=false",
                "ready"
            ]
        );
        drop(next);
        assert_eq!(registry::owner(second.unwrap().world), None);
    }

    #[test]
    fn two_worlds_each_run_their_own_program() {
        let log = fake(Fake::default());
        let (in_a, in_b) = (owned(3, 1), owned(4, 1));

        let mut a = Session::<FakeScripts>::default();
        let mut b = Session::<FakeScripts>::default();
        a.begin_in(None, in_a, settings);
        // The same entity id in another world is a different claim, not a duplicate.
        b.begin_in(None, in_b, settings);
        assert!(a.is_running() && b.is_running());
        assert!(!a.is_duplicate() && !b.is_duplicate());
        assert_eq!(
            events(&log)
                .iter()
                .filter(|e| e.starts_with("start"))
                .count(),
            2,
            "one program per world"
        );

        // Ending one world leaves the other running.
        a.stop_in(None);
        assert!(!a.is_running() && b.is_running());
        assert_eq!(registry::owner(in_a.unwrap().world), None);
        assert_eq!(
            registry::owner(in_b.unwrap().world),
            Some(in_b.unwrap().entity)
        );
        drop(b);
        assert_eq!(registry::owner(in_b.unwrap().world), None);
    }

    /// Hot reload destroys the component and builds a new one; the world is the same. The old
    /// session's `Drop` shuts its program down and frees the world, so the new one starts
    /// exactly one program in its place.
    #[test]
    fn hot_reload_recreates_exactly_one_program() {
        let log = fake(Fake::default());
        let here = owned(5, 42);

        let mut before = Session::<FakeScripts>::default();
        before.tick_in(None, here, settings, 0.25);
        assert!(before.is_running());
        drop(before);
        assert_eq!(registry::owner(here.unwrap().world), None);

        // The recreated component never sees on_begin_play; its first tick starts it.
        let mut after = Session::<FakeScripts>::default();
        after.tick_in(None, here, settings, 0.25);
        assert!(after.is_running() && !after.is_duplicate());
        assert_eq!(
            events(&log),
            [
                "start deterministic=false",
                "ready",
                "tick 0.25",
                "shutdown",
                "start deterministic=false",
                "ready",
                "tick 0.25"
            ],
            "one program before the reload and one after, each shut down once"
        );
        drop(after);
    }

    /// Every way a program can end has to give the world back, or nothing could run there
    /// again.
    #[test]
    fn every_shutdown_path_releases_the_world_exactly_once() {
        // A failed start.
        fake(Fake {
            fail_start: true,
            ..Fake::default()
        });
        let here = owned(6, 1);
        let mut session = Session::<FakeScripts>::default();
        session.begin_in(None, here, settings);
        assert!(!session.is_running());
        assert_eq!(registry::owner(here.unwrap().world), None, "a failed start");

        // A failed tick.
        fake(Fake {
            fail_tick_at: Some(1),
            ..Fake::default()
        });
        let here = owned(7, 1);
        let mut session = Session::<FakeScripts>::default();
        session.tick_in(None, here, settings, 0.25);
        assert_eq!(registry::owner(here.unwrap().world), None, "a failed tick");

        // stop_orch().
        fake(Fake {
            stop_after_ticks: Some(1),
            ..Fake::default()
        });
        let here = owned(8, 1);
        let mut session = Session::<FakeScripts>::default();
        session.tick_in(None, here, settings, 0.25);
        assert_eq!(registry::owner(here.unwrap().world), None, "stop_orch()");

        // End of play, then dropping the component afterwards.
        let log = fake(Fake::default());
        let here = owned(9, 1);
        let mut session = Session::<FakeScripts>::default();
        session.begin_in(None, here, settings);
        session.stop_in(None);
        assert_eq!(registry::owner(here.unwrap().world), None, "end of play");
        drop(session);
        assert_eq!(
            events(&log).iter().filter(|e| *e == "shutdown").count(),
            1,
            "ending play and then dropping shuts the program down once, not twice"
        );
    }

    #[test]
    fn stop_orch_stops_the_program_and_dropping_shuts_it_down() {
        let log = fake(Fake {
            stop_after_ticks: Some(1),
            ..Fake::default()
        });
        let mut session = Session::<FakeScripts>::default();
        session.tick_in(None, None, Settings::default, 0.25);
        session.tick_in(None, None, Settings::default, 0.25);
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
        session.tick_in(None, None, Settings::default, 0.25);
        drop(session);
        assert_eq!(events(&log).last().map(String::as_str), Some("shutdown"));
    }
}
