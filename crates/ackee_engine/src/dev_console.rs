//! The drop-down console and the stat lines (Phase 85c, ADR 0106).
//!
//! In a development build's window, the backquote key (or `[debug] console_key`) drops a console
//! down over the game. A line is a console variable's name (to show it), a name and a value (to
//! set it), or a command: the built-in ones of [`ackee_core::console`] and the engine's own
//! (`trace.*`). Up and Down walk the lines run, Tab completes, Escape closes.
//!
//! While it is open it takes the keyboard from gameplay ([`Input::take_keyboard`]) before
//! anything reads or records input, so a recording made with the console open replays the same.
//! Only the windowed player inserts [`DevConsole`]; a headless run, a screenshot or a parity run
//! never has one, and a shipping build never inserts it.
//!
//! `stat fps`, `unit`, `gpu`, `memory`, `net` and `audio` draw their lines under the console
//! (or at the top of the screen when it is closed), from the profiler, the memory ledger, the
//! renderer, the network session and the mixer ([`stat_lines`]). A stat turns the profiler on
//! while it shows, as the performance overlay does.
//!
//! Fogbound has a console of its own in its repository, which stays there; this is the one a new
//! game gets.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use ackee_core::console::{Command, Console, Recording, Session};
use ackee_core::profile::{self, FrameRecord, GPU_THREAD};
use ackee_core::trace;
use ackee_ecs::World;
use ackee_platform::{Input, KeyCode};
use ackee_render::Renderer;
use ackee_scene::ui::{TextAlign, UiCanvas};
use ackee_script_host::ModuleConsole;

/// The key that opens the console unless the project names another.
pub const DEFAULT_KEY: KeyCode = KeyCode::Backquote;

/// Lines of output the open console shows.
const SHOWN_LINES: usize = 14;
/// Frames between refreshes of the stat lines, so they can be read.
const STAT_REFRESH: u32 = 15;

/// The console and what is typed into it: present only in a development build's window.
pub struct DevConsole {
    pub console: Console,
    /// The key that opens and closes it; `None` for none (only `--console-replay` drives it).
    pub key: Option<KeyCode>,
    pub open: bool,
    /// The line being typed.
    pub input: String,
    /// Where Up and Down are in the lines run (`None` for the line being typed).
    recall: Option<usize>,
    /// Lines to run on their frames (`--console-replay`).
    replay: Option<(Recording, usize)>,
    /// Whether the profiler was on before a stat turned it on.
    profiler_was_on: Option<bool>,
    smoothed_ms: Option<f64>,
    stat_frames: u32,
    stat_lines: Vec<String>,
    /// Where the session's recording is written at the end of the run (`--console-record`).
    pub record_to: Option<PathBuf>,
    /// The [`ModuleConsole`] generation whose commands are registered (ABI 1.51).
    module_generation: Option<u64>,
}

impl std::fmt::Debug for DevConsole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DevConsole")
            .field("open", &self.open)
            .field("key", &self.key)
            .field("console", &self.console)
            .finish_non_exhaustive()
    }
}

impl DevConsole {
    /// A closed console opened by `key`, with the engine's commands.
    pub fn new(key: Option<KeyCode>) -> Self {
        let mut console = Console::new();
        for command in engine_commands() {
            console
                .register(command)
                .expect("the engine's commands have free names");
        }
        Self {
            console,
            key,
            open: false,
            input: String::new(),
            recall: None,
            replay: None,
            profiler_was_on: None,
            smoothed_ms: None,
            stat_frames: 0,
            stat_lines: Vec::new(),
            record_to: None,
            module_generation: None,
        }
    }

    /// Runs `recording`'s lines on their frames, from the next frame on.
    pub fn replay(&mut self, recording: Recording) {
        self.replay = Some((recording, 0));
    }

    /// The stat lines drawn last.
    pub fn stat_lines(&self) -> &[String] {
        &self.stat_lines
    }
}

/// `trace.start`, `trace.stop`, `trace.save` and `trace.hitch`.
pub fn engine_commands() -> Vec<Command> {
    vec![
        Command::new(
            "trace.start",
            "[seconds]",
            "keeps the last seconds of frames, loads and messages (10 unless given)",
            |ctx, args| {
                if let Some(seconds) = args.first() {
                    let seconds: f64 = seconds
                        .parse()
                        .ok()
                        .filter(|s: &f64| *s > 0.0 && s.is_finite())
                        .ok_or("trace.start takes a number of seconds")?;
                    trace::set_window(Duration::from_secs_f64(seconds));
                }
                trace::set_recording(true);
                ctx.print("recording a trace");
                Ok(())
            },
        ),
        Command::new("trace.stop", "", "stops keeping frames", |ctx, _| {
            trace::set_recording(false);
            ctx.print("stopped recording");
            Ok(())
        }),
        Command::new(
            "trace.save",
            "[file]",
            "saves what the trace holds (traces/<time>.ackt unless given)",
            |ctx, args| {
                let path = match args.first() {
                    Some(path) => PathBuf::from(path),
                    None => trace_dir().join(format!("trace-{}.{}", ctx.frame, trace::EXTENSION)),
                };
                trace::save(&path).map_err(|e| format!("cannot save {}: {e}", path.display()))?;
                ctx.print(format!("saved {}", path.display()));
                Ok(())
            },
        ),
        Command::new(
            "trace.hitch",
            "<ms|off>",
            "saves the trace when a frame takes longer than this",
            |ctx, args| {
                let budget = match args.first().copied() {
                    Some("off" | "0") => None,
                    Some(ms) => Some(
                        ms.parse::<f64>()
                            .ok()
                            .filter(|ms| *ms > 0.0 && ms.is_finite())
                            .map(|ms| Duration::from_secs_f64(ms / 1000.0))
                            .ok_or("trace.hitch takes milliseconds or off")?,
                    ),
                    None => return Err("trace.hitch takes milliseconds or off".into()),
                };
                if budget.is_some() && !trace::is_recording() {
                    trace::set_recording(true);
                }
                trace::set_hitch_budget(budget, trace_dir());
                ctx.print(match budget {
                    Some(budget) => format!(
                        "saving hitches over {:.1} ms into {}",
                        budget.as_secs_f64() * 1000.0,
                        trace_dir().display()
                    ),
                    None => "not saving hitches".to_owned(),
                });
                Ok(())
            },
        ),
    ]
}

/// Where traces are saved: `trace.dir`, else `traces` in the working directory.
pub fn trace_dir() -> PathBuf {
    ackee_core::cvar::text_given("trace.dir").map_or_else(|| PathBuf::from("traces"), PathBuf::from)
}

/// Applies the `trace.*` console variables at start: records, with the window and hitch
/// budget they ask for. Does nothing when `trace.record` is off and no hitch budget is set.
pub fn apply_trace_cvars() {
    let hitch_ms = ackee_core::cvar::float("trace.hitch_ms");
    if !ackee_core::cvar::flag("trace.record") && hitch_ms <= 0.0 {
        return;
    }
    trace::set_window(Duration::from_secs_f64(ackee_core::cvar::float(
        "trace.window_secs",
    )));
    trace::set_hitch_budget(
        (hitch_ms > 0.0).then(|| Duration::from_secs_f64(hitch_ms / 1000.0)),
        trace_dir(),
    );
    trace::set_recording(true);
}

/// The session the console is in, for cheats: a host allows them when `net.allow_cheats` is on;
/// a client when the host's welcome said it does (ABI 1.51).
pub fn session_of(world: &World) -> Session {
    if world.resource::<crate::netplay::ServerSession>().is_some() {
        Session::Host {
            allow_cheats: ackee_core::cvar::flag("net.allow_cheats"),
        }
    } else if let Some(client) = world.resource::<crate::netplay::ClientSession>() {
        Session::Client {
            host_allows: client.session.host_allows_cheats(),
        }
    } else {
        Session::Alone
    }
}

/// Brings gameplay's console commands and printed lines (ABI 1.51, the world's
/// [`ModuleConsole`]) into the console: each command is registered with a handler that queues
/// its line's arguments for gameplay to take, again whenever gameplay registers another, and
/// what gameplay printed is shown.
pub fn sync_module_console(dev: &mut DevConsole, world: &mut World) {
    let Some(module) = world.resource_mut::<ModuleConsole>() else {
        return;
    };
    for line in module.take_printed() {
        dev.console.print(line);
    }
    if dev.module_generation == Some(module.generation()) {
        return;
    }
    dev.module_generation = Some(module.generation());
    for command in module.commands() {
        let queue = module.queue();
        let name = command.name.clone();
        let mut registered = Command::new(
            command.name.clone(),
            command.usage.clone(),
            command.help.clone(),
            move |_, args| {
                ackee_script_host::push_command(&queue, &name, &args.join(" "));
                Ok(())
            },
        );
        if command.cheat {
            registered = registered.cheat();
        }
        if let Err(error) = dev.console.register(registered) {
            ackee_core::log::warn!(%error, "a gameplay console command was not registered");
        }
    }
}

/// Runs `line` in the world's console as if typed now, with gameplay's commands brought in
/// first (tests, and tools that drive a running game): what it printed, or `None` without a
/// console.
pub fn run_line(world: &mut World, line: &str) -> Option<Vec<String>> {
    let mut dev = world.remove_resource::<DevConsole>()?;
    if let Some(time) = world.resource::<ackee_core::Time>() {
        dev.console.set_frame(time.frame());
    }
    dev.console.set_session(session_of(world));
    sync_module_console(&mut dev, world);
    let out = dev.console.run(line);
    world.insert_resource(dev);
    Some(out)
}

/// Runs before input is read: opens and closes the console on its key, takes what is typed,
/// runs a replay's lines on their frames, and takes the keyboard from gameplay while open.
pub fn dev_console_input_system(world: &mut World) {
    let Some(mut dev) = world.remove_resource::<DevConsole>() else {
        return;
    };
    let frame = world
        .resource::<ackee_core::Time>()
        .map_or(0, ackee_core::Time::frame);
    dev.console.set_frame(frame);
    dev.console.set_session(session_of(world));
    sync_module_console(&mut dev, world);
    if let Some((recording, next)) = &mut dev.replay {
        while let Some((at, line)) = recording.lines.get(*next) {
            if *at > frame {
                break;
            }
            dev.console.run(line);
            *next += 1;
        }
        if *next >= recording.lines.len() {
            dev.replay = None;
        }
    }
    if let Some(input) = world.resource_mut::<Input>() {
        type_into(&mut dev, input);
    }
    world.insert_resource(dev);
}

/// What the keyboard did to the console this frame.
fn type_into(dev: &mut DevConsole, input: &mut Input) {
    let toggled = dev.key.is_some_and(|key| input.key_pressed(key));
    if toggled {
        dev.open = !dev.open;
        input.take_keyboard();
        return;
    }
    if !dev.open {
        return;
    }
    if input.key_pressed(KeyCode::Escape) {
        dev.open = false;
        input.take_keyboard();
        return;
    }
    dev.input.push_str(input.text());
    if input.key_pressed(KeyCode::Backspace) {
        dev.input.pop();
    }
    let history = dev.console.history().len();
    if input.key_pressed(KeyCode::ArrowUp) && history > 0 {
        let at = dev.recall.map_or(history - 1, |at| at.saturating_sub(1));
        dev.recall = Some(at);
        dev.input = dev.console.history()[at].input.clone();
    }
    if input.key_pressed(KeyCode::ArrowDown) {
        match dev.recall {
            Some(at) if at + 1 < history => {
                dev.recall = Some(at + 1);
                dev.input = dev.console.history()[at + 1].input.clone();
            }
            _ => {
                dev.recall = None;
                dev.input.clear();
            }
        }
    }
    if input.key_pressed(KeyCode::Tab) {
        let names = dev.console.complete(dev.input.trim());
        match names.as_slice() {
            [only] => dev.input = format!("{only} "),
            [] => {}
            many => {
                let common = common_prefix(many);
                if common.len() > dev.input.trim().len() {
                    dev.input = common;
                }
            }
        }
    }
    if input.key_pressed(KeyCode::Enter) || input.key_pressed(KeyCode::NumpadEnter) {
        let line = std::mem::take(&mut dev.input);
        dev.recall = None;
        dev.console.run(&line);
    }
    input.take_keyboard();
}

fn common_prefix(names: &[String]) -> String {
    let first = &names[0];
    let mut end = first.len();
    for name in &names[1..] {
        end = end.min(
            first
                .char_indices()
                .zip(name.chars())
                .take_while(|((_, a), b)| a == b)
                .map(|((i, a), _)| i + a.len_utf8())
                .last()
                .unwrap_or(0),
        );
    }
    first[..end].to_owned()
}

/// Runs after gameplay's UI: refreshes the stat lines and draws the console and the stats.
pub fn dev_console_draw_system(world: &mut World) {
    let Some(mut dev) = world.remove_resource::<DevConsole>() else {
        return;
    };
    // What gameplay printed this frame shows on it.
    sync_module_console(&mut dev, world);
    let stats = dev.console.stats().clone();
    // The profiler runs while a stat shows, and goes back to how it was after.
    match (stats.is_empty(), dev.profiler_was_on) {
        (false, None) => {
            dev.profiler_was_on = Some(profile::is_enabled());
            profile::set_enabled(true);
        }
        (true, Some(was_on)) => {
            if !was_on {
                profile::set_enabled(false);
            }
            dev.profiler_was_on = None;
            dev.smoothed_ms = None;
        }
        _ => {}
    }
    if !stats.is_empty() {
        if let Some(frame) = profile::last_frame() {
            let ms = frame.duration.as_secs_f64() * 1000.0;
            dev.smoothed_ms = Some(match dev.smoothed_ms {
                Some(smoothed) => smoothed + (ms - smoothed) * 0.1,
                None => ms,
            });
        }
        if dev.stat_frames.is_multiple_of(STAT_REFRESH) || dev.stat_lines.is_empty() {
            dev.stat_lines = stat_lines(world, &stats, dev.smoothed_ms);
        }
        dev.stat_frames = dev.stat_frames.wrapping_add(1);
    } else {
        dev.stat_lines.clear();
    }
    if !ackee_render::is_headless(world) {
        draw(world, &dev);
    }
    world.insert_resource(dev);
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// The stat lines for `stats`, from what the world and the profiler hold now.
pub fn stat_lines(
    world: &World,
    stats: &BTreeSet<String>,
    smoothed_ms: Option<f64>,
) -> Vec<String> {
    let mut lines = Vec::new();
    let cpu = profile::last_frame();
    let gpu = last_gpu_frame();
    for stat in stats {
        match stat.as_str() {
            "fps" => lines.push(match smoothed_ms {
                Some(frame_ms) if frame_ms > 0.0 => {
                    format!("fps {:.1} ({frame_ms:.2} ms)", 1000.0 / frame_ms)
                }
                _ => "fps -".to_owned(),
            }),
            "unit" => lines.push(unit_line(cpu.as_ref(), gpu.as_ref())),
            "gpu" => {
                let Some(gpu) = &gpu else {
                    lines.push("gpu - (no GPU timings yet)".to_owned());
                    continue;
                };
                let only = FrameRecord {
                    scopes: gpu
                        .scopes
                        .iter()
                        .filter(|s| s.thread == GPU_THREAD)
                        .cloned()
                        .collect(),
                    ..gpu.clone()
                };
                let total: f64 = only.scopes.iter().map(|s| ms(s.duration)).sum();
                lines.push(format!("gpu {total:.2} ms in {} passes", only.scopes.len()));
                for (name, duration, count) in only.totals().into_iter().take(8) {
                    let name = name.strip_prefix("GPU ").unwrap_or(&name).to_owned();
                    let times = if count > 1 {
                        format!(" (x{count})")
                    } else {
                        String::new()
                    };
                    lines.push(format!("  {name} {:.2} ms{times}", ms(duration)));
                }
            }
            "memory" => memory_lines(world, &mut lines),
            "net" => net_lines(world, &mut lines),
            "audio" => audio_lines(world, &mut lines),
            _ => {}
        }
    }
    lines
}

/// The last frame the profiler stored with GPU timings in it.
fn last_gpu_frame() -> Option<FrameRecord> {
    profile::frames()
        .into_iter()
        .rev()
        .take(8)
        .find(|frame| frame.scopes.iter().any(|scope| scope.thread == GPU_THREAD))
}

/// `stat unit`: the frame; the main thread's busy time (the game); the render thread's, where
/// rendering is pipelined; and the GPU's frame.
pub fn unit_line(cpu: Option<&FrameRecord>, gpu: Option<&FrameRecord>) -> String {
    let Some(cpu) = cpu else {
        return "unit -".to_owned();
    };
    let names = profile::thread_names();
    let thread = |name: &str| names.iter().find(|(_, n)| n == name).map(|(id, _)| *id);
    let busy = |id: Option<u64>| -> Option<f64> {
        let id = id?;
        let total: f64 = cpu
            .scopes
            .iter()
            .filter(|s| s.thread == id && s.depth == 0)
            .map(|s| ms(s.duration))
            .sum();
        (total > 0.0).then_some(total)
    };
    let shown = |value: Option<f64>| value.map_or("-".to_owned(), |v| format!("{v:.2} ms"));
    let gpu_ms = gpu.map(|frame| {
        frame
            .scopes
            .iter()
            .filter(|s| s.thread == GPU_THREAD)
            .map(|s| ms(s.duration))
            .sum::<f64>()
    });
    format!(
        "unit frame {:.2} ms, game {}, render {}, gpu {}",
        ms(cpu.duration),
        shown(busy(thread("main"))),
        shown(busy(thread("render"))),
        shown(gpu_ms)
    )
}

fn memory_lines(world: &World, lines: &mut Vec<String>) {
    if !ackee_core::memory::is_enabled() {
        ackee_core::memory::set_enabled(true);
    }
    let report = ackee_core::memory::report();
    let mib = |bytes: i64| bytes as f64 / (1u64 << 20) as f64;
    if report.installed {
        lines.push(format!(
            "memory {:.1} MiB counted on the CPU",
            mib(report.live_bytes)
        ));
        let mut tags: Vec<_> = report.tags.iter().filter(|t| t.live_bytes > 0).collect();
        tags.sort_by_key(|t| std::cmp::Reverse(t.live_bytes));
        for tag in tags.into_iter().take(6) {
            lines.push(format!(
                "  {} {:.1} MiB in {} blocks",
                tag.name,
                mib(tag.live_bytes),
                tag.live_allocations
            ));
        }
    } else {
        lines.push("memory - the counting allocator is not installed".to_owned());
    }
    if let Some(report) = world
        .resource::<Renderer>()
        .and_then(|renderer| renderer.device().generate_allocator_report())
    {
        let gib = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
        lines.push(format!(
            "  video {:.2} GiB allocated ({:.2} GiB reserved)",
            gib(report.total_allocated_bytes),
            gib(report.total_reserved_bytes)
        ));
    }
}

fn net_lines(world: &World, lines: &mut Vec<String>) {
    let line = |who: String, stats: Option<ackee_net::transport::PeerStats>| match stats {
        Some(stats) => format!(
            "  {who}: rtt {:.1} ms, loss {:.1}%, {:.1} KB/s out, {:.1} KB/s in",
            ms(stats.rtt),
            stats.packet_loss * 100.0,
            stats.bytes_sent_per_sec / 1000.0,
            stats.bytes_received_per_sec / 1000.0
        ),
        None => format!("  {who}: not connected"),
    };
    if let Some(server) = world.resource::<crate::netplay::ServerSession>() {
        let clients = server.session.clients();
        lines.push(format!("net serving {} clients", clients.len()));
        for peer in clients {
            lines.push(line(
                format!("client {}", peer.0),
                server.session.transport().stats(peer),
            ));
        }
    } else if let Some(client) = world.resource::<crate::netplay::ClientSession>() {
        lines.push("net connected to a server".to_owned());
        lines.push(line(
            "server".to_owned(),
            client
                .session
                .transport()
                .stats(ackee_net::transport::PeerId::SERVER),
        ));
    } else {
        lines.push("net - not in a session".to_owned());
    }
}

fn audio_lines(world: &World, lines: &mut Vec<String>) {
    let Some(audio) = world.resource::<ackee_audio::Audio>() else {
        lines.push("audio - no mixer".to_owned());
        return;
    };
    lines.push(format!(
        "audio {} positioned voices, {} sounds started, output {}",
        audio.spatial_handles().count(),
        audio.played().len(),
        if audio.has_output() { "on" } else { "off" }
    ));
    let buses: Vec<String> = ackee_audio::Bus::all()
        .into_iter()
        .map(|bus| format!("{} {:.2}", bus.name(), audio.bus_volume(bus)))
        .collect();
    lines.push(format!("  buses {}", buses.join(", ")));
}

/// The console and the stats, at the top of the screen over everything gameplay drew.
fn draw(world: &mut World, dev: &DevConsole) {
    let Some(canvas) = world.resource_mut::<UiCanvas>() else {
        return;
    };
    const SIZE: f32 = 15.0;
    const PAD: f32 = 8.0;
    let width = if canvas.size[0] > 0.0 {
        canvas.size[0]
    } else {
        1280.0
    };
    canvas.set_clip(None);
    let mut y = 0.0;
    if dev.open {
        let output: Vec<String> = dev.console.transcript();
        let shown = &output[output.len().saturating_sub(SHOWN_LINES)..];
        let height = SIZE * (SHOWN_LINES as f32 + 1.0) + 3.0 * PAD;
        canvas.rect([0.0, 0.0, width, height], [0.02, 0.03, 0.04, 0.88]);
        for (i, line) in shown.iter().enumerate() {
            let color = if line.starts_with("error:") {
                [1.0, 0.55, 0.5, 1.0]
            } else if line.starts_with("> ") {
                [0.6, 0.8, 1.0, 1.0]
            } else {
                [0.85, 0.9, 0.85, 1.0]
            };
            canvas.text(
                [PAD, PAD + SIZE * i as f32],
                SIZE,
                color,
                TextAlign::Left,
                line.clone(),
            );
        }
        let prompt_y = height - PAD - SIZE;
        canvas.rect(
            [PAD * 0.5, prompt_y - 2.0, width - PAD, SIZE + 4.0],
            [0.1, 0.12, 0.15, 1.0],
        );
        canvas.text(
            [PAD, prompt_y],
            SIZE,
            [1.0, 1.0, 1.0, 1.0],
            TextAlign::Left,
            format!("] {}_", dev.input),
        );
        y = height + PAD;
    }
    if !dev.stat_lines.is_empty() {
        let longest = dev
            .stat_lines
            .iter()
            .map(|line| ackee_scene::ui::text_width(line, SIZE))
            .fold(0.0, f32::max);
        canvas.rect(
            [
                PAD,
                y + PAD,
                longest + 2.0 * PAD,
                SIZE * dev.stat_lines.len() as f32 + 2.0 * PAD,
            ],
            [0.0, 0.0, 0.0, 0.7],
        );
        for (i, line) in dev.stat_lines.iter().enumerate() {
            canvas.text(
                [2.0 * PAD, y + 2.0 * PAD + SIZE * i as f32],
                SIZE,
                [0.85, 1.0, 0.85, 1.0],
                TextAlign::Left,
                line.clone(),
            );
        }
    }
}

/// Writes the session's recording where `--console-record` asked, at the end of a run.
pub fn save_recording(world: &mut World) {
    let Some(dev) = world.resource::<DevConsole>() else {
        return;
    };
    if let Some(path) = &dev.record_to {
        match std::fs::write(path, dev.console.recording().to_text()) {
            Ok(()) => println!("recorded the console to {}", path.display()),
            Err(e) => eprintln!("error: cannot write {}: {e}", path.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_runs_a_line_and_takes_the_keyboard() {
        let mut dev = DevConsole::new(Some(DEFAULT_KEY));
        let mut input = Input::default();
        input.set_key(KeyCode::Backquote, true);
        type_into(&mut dev, &mut input);
        assert!(dev.open);
        input.end_frame();
        input.add_text("stat fpz");
        input.set_key(KeyCode::KeyW, true);
        type_into(&mut dev, &mut input);
        assert!(!input.key_down(KeyCode::KeyW), "gameplay does not see it");
        assert_eq!(input.text(), "");
        input.end_frame();
        input.set_key(KeyCode::Backspace, true);
        type_into(&mut dev, &mut input);
        assert_eq!(dev.input, "stat fp");
        input.end_frame();
        input.add_text("s");
        input.set_key(KeyCode::Enter, true);
        type_into(&mut dev, &mut input);
        assert_eq!(dev.input, "");
        assert!(dev.console.stats().contains("fps"));
        input.end_frame();
        input.set_key(KeyCode::ArrowUp, true);
        type_into(&mut dev, &mut input);
        assert_eq!(dev.input, "stat fps", "Up recalls the last line");
        input.end_frame();
        input.set_key(KeyCode::Escape, true);
        type_into(&mut dev, &mut input);
        assert!(!dev.open);
    }

    /// The arguments waiting for gameplay's command `name`.
    fn waiting(world: &World, name: &str) -> Vec<String> {
        let queue = world.resource::<ModuleConsole>().unwrap().queue();
        let queue = queue.lock().unwrap();
        queue
            .get(name)
            .map(|lines| lines.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// ABI 1.51: gameplay's commands are registered in the console, a line typed for one waits
    /// for gameplay with its arguments, help shows them, a later command is registered too, and
    /// what gameplay printed shows in the console but not in its recording.
    #[test]
    fn gameplay_commands_wait_for_gameplay_and_what_it_prints_shows() {
        use ackee_script_host::ModuleCommand;
        let command = |name: &str, cheat| ModuleCommand {
            name: name.into(),
            usage: "<item> [count]".into(),
            help: "gives the player something".into(),
            cheat,
        };
        let mut world = World::new();
        let mut module = ModuleConsole::default();
        assert!(module.register(command("give", true)));
        assert!(
            !module.register(command("help", false)),
            "a built-in's name"
        );
        assert!(
            !module.register(command("trace.dir", false)),
            "a variable's name"
        );
        assert!(!module.register(command("two words", false)));
        world.insert_resource(module);
        assert_eq!(run_line(&mut world, "give sword 3"), None, "no console");
        world.insert_resource(DevConsole::new(None));
        // Alone, a cheat runs.
        assert_eq!(
            run_line(&mut world, "give \"long sword\"  3"),
            Some(Vec::new())
        );
        assert_eq!(waiting(&world, "give"), ["long sword 3"]);
        let help = run_line(&mut world, "help give").unwrap();
        assert_eq!(help, ["give <item> [count] - gives the player something"]);

        let mut module = world.remove_resource::<ModuleConsole>().unwrap();
        assert!(module.register(command("wave", false)));
        module.print("wave 3 begins");
        world.insert_resource(module);
        run_line(&mut world, "wave").unwrap();
        assert_eq!(waiting(&world, "wave"), [""]);
        let dev = world.resource::<DevConsole>().unwrap();
        let transcript = dev.console.transcript();
        assert!(
            transcript.contains(&"wave 3 begins".to_owned()),
            "{transcript:?}"
        );
        let recording = dev.console.recording();
        let recorded: Vec<&str> = recording
            .lines
            .iter()
            .map(|(_, line)| line.as_str())
            .collect();
        assert_eq!(
            recorded,
            ["give \"long sword\"  3", "help give", "wave"],
            "printed lines are not replayed"
        );
    }

    #[test]
    fn tab_completes_the_common_part() {
        assert_eq!(
            common_prefix(&["trace.save".into(), "trace.start".into()]),
            "trace.s"
        );
        let mut dev = DevConsole::new(None);
        dev.open = true;
        dev.input = "trace.sa".into();
        let mut input = Input::default();
        input.set_key(KeyCode::Tab, true);
        type_into(&mut dev, &mut input);
        assert_eq!(dev.input, "trace.save ");
    }

    /// A recorded session runs again on its frames in a world, as `--console-replay` does.
    #[test]
    fn a_recorded_session_runs_on_its_frames() {
        let mut world = World::new();
        world.insert_resource(ackee_core::Time::default());
        let mut dev = DevConsole::new(None);
        dev.replay(Recording {
            lines: vec![
                (0, "stat fps".into()),
                (0, "stat unit".into()),
                (5, "stat fps".into()),
            ],
        });
        world.insert_resource(dev);
        dev_console_input_system(&mut world);
        let dev = world.resource::<DevConsole>().unwrap();
        assert_eq!(dev.console.history().len(), 2, "frame 5's line waits");
        assert!(dev.console.stats().contains("unit"));
    }

    #[test]
    fn stat_lines_say_what_is_missing_in_an_empty_world() {
        let world = World::new();
        let stats: BTreeSet<String> = ["net", "audio", "unit"].map(String::from).into();
        let lines = stat_lines(&world, &stats, None);
        assert!(lines.contains(&"net - not in a session".to_owned()));
        assert!(lines.contains(&"audio - no mixer".to_owned()));
    }

    #[test]
    fn a_shipping_session_alone_runs_cheats() {
        assert_eq!(session_of(&World::new()), Session::Alone);
    }
}

/// The generation of the console variables [`apply_cvar_effects`] last applied.
#[derive(Debug, Clone, Copy, Default)]
pub struct CvarsApplied(pub u64);

/// Applies the audio console variables when they change (Phase 85b): `a.master_volume` and
/// `a.max_voices`, only where something set them, so a game's own mix is untouched otherwise.
/// Runs in every build: both are shipping variables.
pub fn apply_cvar_effects(world: &mut World) {
    let generation = ackee_core::cvar::generation();
    if world
        .resource::<CvarsApplied>()
        .is_some_and(|applied| applied.0 == generation)
    {
        return;
    }
    world.insert_resource(CvarsApplied(generation));
    let set = |name: &str| {
        ackee_core::cvar::get(name)
            .filter(|(_, source)| *source != ackee_core::cvar::Source::Default)
            .map(|(value, _)| value)
    };
    let volume = set("a.master_volume").and_then(|v| v.as_float());
    let voices = set("a.max_voices")
        .and_then(|v| v.as_int())
        .filter(|n| *n > 0);
    if let Some(audio) = world.resource_mut::<ackee_audio::Audio>() {
        if let Some(volume) = volume {
            audio.set_bus_volume(ackee_audio::Bus::Master, volume as f32);
        }
        if let Some(voices) = voices {
            audio.set_max_voices(voices as u32);
        }
    }
}
