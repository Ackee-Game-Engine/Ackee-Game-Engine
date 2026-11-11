//! The console (Phase 85c, ADR 0106): lines of commands and console variables.
//!
//! A line is a console variable's name (which prints it), a name and a value (which sets it from
//! [`Source::Console`]), or a command and its arguments. `help`, `find`, `reset`, `stat`,
//! `exec`, `echo` and `history` are built in; the engine's modules register their own with
//! [`Console::register`] (and modules of a game will, through the ABI).
//!
//! A command or variable may be a cheat. Alone, cheats run; in a networked session they are
//! refused unless the host allows them ([`Session`]).
//!
//! Every line run is kept with the frame it ran on and what it printed, and
//! [`Console::recording`] replays into a fresh console to the same output and the same values.
//!
//! ```
//! use ackee_core::console::Console;
//! use ackee_core::cvar::{Def, Registry, Scope};
//!
//! let mut registry = Registry::new();
//! registry.register(Def::switch("r.example", "An example", Scope::Shipping)).unwrap();
//! let mut console = Console::with_registry(registry);
//! console.run("r.example off");
//! assert_eq!(console.run("r.example"), ["r.example = off (console)"]);
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::Arc;

use crate::cvar::{self, Registry, Source};

/// The stats the engine draws (`stat <name>`).
pub const STATS: &[(&str, &str)] = &[
    ("fps", "frames a second and the frame time"),
    (
        "unit",
        "the frame, the game's update, rendering on the CPU, and the GPU's frame",
    ),
    ("gpu", "the GPU passes that took longest"),
    ("memory", "CPU memory by tag and video memory"),
    ("net", "each connection's round trip, loss and traffic"),
    ("audio", "voices playing and the buses' volumes"),
];

/// The kind of game a console is in, for cheats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Session {
    /// Not networked: cheats run.
    #[default]
    Alone,
    /// Serving a session: cheats run when this host allows them (`net.allow_cheats`).
    Host { allow_cheats: bool },
    /// In someone else's session: cheats run when the host said it allows them.
    Client { host_allows: bool },
}

impl Session {
    pub fn cheats_allowed(self) -> bool {
        match self {
            Session::Alone => true,
            Session::Host { allow_cheats } => allow_cheats,
            Session::Client { host_allows } => host_allows,
        }
    }
}

/// What a command's handler can do.
pub struct Context<'a> {
    out: &'a mut Vec<String>,
    deferred: &'a mut Vec<String>,
    stats: &'a mut BTreeSet<String>,
    /// The frame the line runs on.
    pub frame: u64,
}

impl Context<'_> {
    /// Prints a line of output.
    pub fn print(&mut self, line: impl Into<String>) {
        self.out.push(line.into());
    }

    /// Hands a request to whoever drives the console (the engine, which has the world), to do
    /// after the line: [`Console::take_deferred`].
    pub fn defer(&mut self, request: impl Into<String>) {
        self.deferred.push(request.into());
    }

    /// The stats shown.
    pub fn stats(&self) -> &BTreeSet<String> {
        self.stats
    }
}

impl std::fmt::Debug for Context<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context")
            .field("frame", &self.frame)
            .finish_non_exhaustive()
    }
}

/// A command's code: its context and its arguments.
pub type Handler = Arc<dyn Fn(&mut Context<'_>, &[&str]) -> Result<(), String> + Send + Sync>;

/// A command.
#[derive(Clone)]
pub struct Command {
    pub name: String,
    /// The arguments it takes, for help: `<file>`, `[name]`.
    pub usage: String,
    pub help: String,
    pub cheat: bool,
    handler: Handler,
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Command")
            .field("name", &self.name)
            .field("usage", &self.usage)
            .field("cheat", &self.cheat)
            .finish_non_exhaustive()
    }
}

impl Command {
    pub fn new(
        name: impl Into<String>,
        usage: impl Into<String>,
        help: impl Into<String>,
        handler: impl Fn(&mut Context<'_>, &[&str]) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            usage: usage.into(),
            help: help.into(),
            cheat: false,
            handler: Arc::new(handler),
        }
    }

    /// The same, as a cheat.
    pub fn cheat(mut self) -> Self {
        self.cheat = true;
        self
    }
}

/// A line the console ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub frame: u64,
    pub input: String,
    pub output: Vec<String>,
    /// Whether it did what it asked.
    pub ok: bool,
}

/// The lines a console ran, with their frames, to run again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recording {
    pub lines: Vec<(u64, String)>,
}

impl Recording {
    /// One line a command: `frame<TAB>input`.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        for (frame, input) in &self.lines {
            let _ = writeln!(text, "{frame}\t{input}");
        }
        text
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = Vec::new();
        for (number, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let (frame, input) = line
                .split_once('\t')
                .ok_or_else(|| format!("line {}: not `frame<TAB>command`", number + 1))?;
            let frame = frame
                .trim()
                .parse()
                .map_err(|_| format!("line {}: `{frame}` is not a frame", number + 1))?;
            lines.push((frame, input.to_owned()));
        }
        Ok(Self { lines })
    }
}

/// The console.
pub struct Console {
    /// `None` for the process's registry ([`cvar::global`]).
    registry: Option<Registry>,
    commands: BTreeMap<String, Command>,
    history: Vec<Line>,
    stats: BTreeSet<String>,
    deferred: Vec<String>,
    session: Session,
    frame: u64,
    exec_depth: u32,
    /// The most lines [`Console::history`] keeps.
    pub history_limit: usize,
}

impl std::fmt::Debug for Console {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Console")
            .field("commands", &self.commands.keys().collect::<Vec<_>>())
            .field("lines", &self.history.len())
            .field("stats", &self.stats)
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

impl Default for Console {
    fn default() -> Self {
        Self::new()
    }
}

/// Splits a line into words; `"quoted words"` stay one.
pub fn split(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    words.push(std::mem::take(&mut word));
                    any = false;
                }
            }
            c => {
                word.push(c);
                any = true;
            }
        }
    }
    if any {
        words.push(word);
    }
    words
}

impl Console {
    /// A console on the process's registry.
    pub fn new() -> Self {
        Self::make(None)
    }

    /// A console on a registry of its own (tests, the editor's preview of a profile).
    pub fn with_registry(registry: Registry) -> Self {
        Self::make(Some(registry))
    }

    fn make(registry: Option<Registry>) -> Self {
        Self {
            registry,
            commands: BTreeMap::new(),
            history: Vec::new(),
            stats: BTreeSet::new(),
            deferred: Vec::new(),
            session: Session::Alone,
            frame: 0,
            exec_depth: 0,
            history_limit: 1000,
        }
    }

    fn registry<T>(&mut self, f: impl FnOnce(&mut Registry) -> T) -> T {
        match &mut self.registry {
            Some(registry) => f(registry),
            None => f(&mut cvar::global_mut()),
        }
    }

    fn registry_ref<T>(&self, f: impl FnOnce(&Registry) -> T) -> T {
        match &self.registry {
            Some(registry) => f(registry),
            None => f(&cvar::global()),
        }
    }

    /// Adds a command; one of the same name is replaced (a module reloaded). Built-in names
    /// cannot be taken.
    pub fn register(&mut self, command: Command) -> Result<(), String> {
        if BUILT_IN.iter().any(|(name, _, _)| *name == command.name) {
            return Err(format!("`{}` is a built-in command", command.name));
        }
        if command.name.is_empty() || command.name.chars().any(char::is_whitespace) {
            return Err(format!("`{}` is not a command's name", command.name));
        }
        if self.registry_ref(|r| r.contains(&command.name)) {
            return Err(format!("`{}` is a console variable", command.name));
        }
        self.commands.insert(command.name.clone(), command);
        Ok(())
    }

    /// Removes a command (a module unloaded).
    pub fn unregister(&mut self, name: &str) {
        self.commands.remove(name);
    }

    /// The registered commands, by name.
    pub fn commands(&self) -> impl Iterator<Item = &Command> {
        self.commands.values()
    }

    pub fn set_session(&mut self, session: Session) {
        self.session = session;
    }

    pub fn session(&self) -> Session {
        self.session
    }

    /// The frame lines run on from now.
    pub fn set_frame(&mut self, frame: u64) {
        self.frame = frame;
    }

    /// The stats shown, by name.
    pub fn stats(&self) -> &BTreeSet<String> {
        &self.stats
    }

    /// The lines run, oldest first.
    pub fn history(&self) -> &[Line] {
        &self.history
    }

    /// Requests handlers deferred to whoever drives the console, oldest first.
    pub fn take_deferred(&mut self) -> Vec<String> {
        std::mem::take(&mut self.deferred)
    }

    /// The lines run, to replay. What was [`printed`](Console::print) is not in it: what printed
    /// it prints it again in a replay.
    pub fn recording(&self) -> Recording {
        Recording {
            lines: self
                .history
                .iter()
                .filter(|line| !line.input.is_empty())
                .map(|line| (line.frame, line.input.clone()))
                .collect(),
        }
    }

    /// Prints a line no command asked for (a gameplay module's, ABI 1.51): it is kept in the
    /// history on the frame it was printed, with no input.
    pub fn print(&mut self, line: impl Into<String>) {
        self.history.push(Line {
            frame: self.frame,
            input: String::new(),
            output: vec![line.into()],
            ok: true,
        });
        if self.history.len() > self.history_limit {
            let excess = self.history.len() - self.history_limit;
            self.history.drain(..excess);
        }
    }

    /// Every output line so far, each command's input first as `> input`: what a console shows.
    pub fn transcript(&self) -> Vec<String> {
        self.history
            .iter()
            .flat_map(|line| {
                let input = (!line.input.is_empty()).then(|| format!("> {}", line.input));
                input.into_iter().chain(line.output.clone())
            })
            .collect()
    }

    /// Runs a recording's lines, each on its frame.
    pub fn replay(&mut self, recording: &Recording) {
        for (frame, input) in &recording.lines {
            self.set_frame(*frame);
            self.run(input);
        }
    }

    /// Names (commands, variables, stats' `stat` forms) that start with `prefix`, for
    /// completion.
    pub fn complete(&self, prefix: &str) -> Vec<String> {
        let mut names: Vec<String> = BUILT_IN
            .iter()
            .map(|(name, _, _)| (*name).to_owned())
            .chain(self.commands.keys().cloned())
            .chain(self.registry_ref(|r| {
                r.list("")
                    .into_iter()
                    .map(|i| i.def.name.to_owned())
                    .collect::<Vec<_>>()
            }))
            .chain(STATS.iter().map(|(name, _)| format!("stat {name}")))
            .filter(|name| name.starts_with(prefix))
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Runs a line and returns what it printed. Empty lines and `#` comments do nothing.
    pub fn run(&mut self, input: &str) -> Vec<String> {
        let words = split(input);
        if words.is_empty() || input.trim_start().starts_with('#') {
            return Vec::new();
        }
        let mut out = Vec::new();
        let ok = match self.dispatch(&words, &mut out) {
            Ok(()) => true,
            Err(error) => {
                out.push(format!("error: {error}"));
                false
            }
        };
        self.history.push(Line {
            frame: self.frame,
            input: input.trim().to_owned(),
            output: out.clone(),
            ok,
        });
        if self.history.len() > self.history_limit {
            let excess = self.history.len() - self.history_limit;
            self.history.drain(..excess);
        }
        out
    }

    fn cheat_refused(&self, name: &str) -> Result<(), String> {
        if self.session.cheats_allowed() {
            Ok(())
        } else {
            Err(format!(
                "`{name}` is a cheat, and this networked session's host does not allow cheats"
            ))
        }
    }

    fn dispatch(&mut self, words: &[String], out: &mut Vec<String>) -> Result<(), String> {
        let name = words[0].as_str();
        let args: Vec<&str> = words[1..].iter().map(String::as_str).collect();
        match name {
            "help" => {
                self.help(args.first().copied(), out);
                Ok(())
            }
            "find" => {
                let text = args.first().copied().unwrap_or("").to_lowercase();
                let lines = self.registry_ref(|r| {
                    r.list("")
                        .into_iter()
                        .filter(|info| {
                            info.def.name.contains(&text)
                                || info.def.help.to_lowercase().contains(&text)
                        })
                        .map(|info| describe(&info))
                        .collect::<Vec<_>>()
                });
                out.extend(lines);
                for command in self.commands.values() {
                    if command.name.contains(&text) || command.help.to_lowercase().contains(&text) {
                        out.push(format!(
                            "{} {} - {}",
                            command.name, command.usage, command.help
                        ));
                    }
                }
                Ok(())
            }
            "reset" => {
                let [variable] = args[..] else {
                    return Err("reset takes a console variable's name".into());
                };
                self.registry(|r| r.reset(variable, Source::Console))
                    .map_err(|e| e.to_string())?;
                out.push(self.show(variable)?);
                Ok(())
            }
            "stat" => {
                match args[..] {
                    [] => {
                        for (stat, help) in STATS {
                            let on = if self.stats.contains(*stat) {
                                "on "
                            } else {
                                "off"
                            };
                            out.push(format!("stat {stat:<7} {on}  {help}"));
                        }
                    }
                    ["none"] => {
                        self.stats.clear();
                        out.push("every stat is off".into());
                    }
                    [stat] => {
                        if !STATS.iter().any(|(known, _)| *known == stat) {
                            return Err(format!(
                                "there is no stat `{stat}` (there are {})",
                                STATS.iter().map(|(s, _)| *s).collect::<Vec<_>>().join(", ")
                            ));
                        }
                        let on = if self.stats.remove(stat) {
                            false
                        } else {
                            self.stats.insert(stat.to_owned());
                            true
                        };
                        out.push(format!("stat {stat} {}", if on { "on" } else { "off" }));
                    }
                    _ => return Err("stat takes one name, or none".into()),
                }
                Ok(())
            }
            "exec" => {
                let [path] = args[..] else {
                    return Err("exec takes a file".into());
                };
                if self.exec_depth >= 8 {
                    return Err("exec runs files eight deep at most".into());
                }
                let text = std::fs::read_to_string(path)
                    .map_err(|e| format!("cannot read `{path}`: {e}"))?;
                // The file's lines are part of this one: a replay runs the file again rather
                // than its lines twice.
                self.exec_depth += 1;
                for line in text.lines() {
                    let words = split(line);
                    if words.is_empty() || line.trim_start().starts_with('#') {
                        continue;
                    }
                    if let Err(error) = self.dispatch(&words, out) {
                        out.push(format!("error: {error}"));
                    }
                }
                self.exec_depth -= 1;
                Ok(())
            }
            "echo" => {
                out.push(args.join(" "));
                Ok(())
            }
            "history" => {
                let lines: Vec<String> = self
                    .history
                    .iter()
                    .filter(|line| !line.input.is_empty())
                    .map(|line| format!("{:>6}  {}", line.frame, line.input))
                    .collect();
                out.extend(lines[lines.len().saturating_sub(20)..].iter().cloned());
                Ok(())
            }
            _ => {
                if let Some(def) = self.registry_ref(|r| r.def(name)) {
                    return match args[..] {
                        [] => {
                            out.push(self.show(name)?);
                            Ok(())
                        }
                        _ => {
                            if def.cheat {
                                self.cheat_refused(name)?;
                            }
                            let value = args.join(" ");
                            self.registry(|r| r.set(name, &value, Source::Console))
                                .map_err(|e| e.to_string())?;
                            out.push(self.show(name)?);
                            Ok(())
                        }
                    };
                }
                let Some(command) = self.commands.get(name).cloned() else {
                    let similar = self.complete(name.split('.').next().unwrap_or(name));
                    return Err(if similar.is_empty() || similar.len() > 8 {
                        format!(
                            "there is no command or console variable `{name}`; `help` lists them"
                        )
                    } else {
                        format!(
                            "there is no command or console variable `{name}` (did you mean {}?)",
                            similar.join(", ")
                        )
                    });
                };
                if command.cheat {
                    self.cheat_refused(name)?;
                }
                let mut context = Context {
                    out,
                    deferred: &mut self.deferred,
                    stats: &mut self.stats,
                    frame: self.frame,
                };
                (command.handler)(&mut context, &args)
            }
        }
    }

    /// `name = value (source)`.
    fn show(&self, name: &str) -> Result<String, String> {
        self.registry_ref(|r| r.info(name))
            .map(|info| {
                let refused = if info.refused {
                    " - a development variable, refused by this shipping build"
                } else {
                    ""
                };
                format!("{name} = {} ({}){refused}", info.value, info.source.name())
            })
            .ok_or_else(|| format!("there is no console variable `{name}`"))
    }

    fn help(&self, topic: Option<&str>, out: &mut Vec<String>) {
        match topic {
            None => {
                out.push("A line is a console variable's name (to show it), a name and a value (to set it), or a command:".into());
                for (name, usage, help) in BUILT_IN {
                    out.push(format!("  {name} {usage} - {help}"));
                }
                for command in self.commands.values() {
                    let cheat = if command.cheat { " (cheat)" } else { "" };
                    out.push(format!(
                        "  {} {} - {}{cheat}",
                        command.name, command.usage, command.help
                    ));
                }
                let count = self.registry_ref(|r| r.list("").len());
                out.push(format!(
                    "{count} console variables: `find <text>` lists them"
                ));
            }
            Some(topic) => {
                if let Some(info) = self.registry_ref(|r| r.info(topic)) {
                    out.push(describe(&info));
                    let def = info.def;
                    let aliases: Vec<&str> = def.env.iter().map(|alias| alias.name).collect();
                    out.push(format!(
                        "  {} {}, default {}, {}{}{}",
                        def.kind.name(),
                        def.kind.range(),
                        if def.default.is_empty() {
                            "empty"
                        } else {
                            def.default
                        },
                        def.scope.name(),
                        if def.cheat { ", a cheat" } else { "" },
                        if aliases.is_empty() {
                            String::new()
                        } else {
                            format!(", environment {}", aliases.join(", "))
                        }
                    ));
                } else if let Some(command) = self.commands.get(topic) {
                    out.push(format!(
                        "{} {} - {}",
                        command.name, command.usage, command.help
                    ));
                } else if let Some((name, usage, help)) =
                    BUILT_IN.iter().find(|(name, _, _)| *name == topic)
                {
                    out.push(format!("{name} {usage} - {help}"));
                } else {
                    out.push(format!("nothing is called `{topic}`"));
                }
            }
        }
    }
}

/// The commands every console has: name, usage and help.
pub const BUILT_IN: &[(&str, &str, &str)] = &[
    ("help", "[name]", "what a command or console variable does"),
    (
        "find",
        "<text>",
        "the console variables and commands whose name or help has the text",
    ),
    (
        "reset",
        "<name>",
        "forgets the value the console gave a variable",
    ),
    (
        "stat",
        "[name|none]",
        "shows or hides a stat: fps, unit, gpu, memory, net, audio",
    ),
    ("exec", "<file>", "runs a file's lines"),
    ("echo", "<text>", "prints the text"),
    ("history", "", "the last lines run"),
];

/// `name = value (source) - help`.
fn describe(info: &cvar::Info) -> String {
    format!(
        "{} = {} ({}) - {}",
        info.def.name,
        info.value,
        info.source.name(),
        info.def.help
    )
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::cvar::{Def, Kind, Scope};

    fn console() -> Console {
        let mut registry = Registry::new();
        registry
            .register(Def::switch("r.test_shadows", "Shadows", Scope::Shipping))
            .unwrap();
        registry
            .register(
                Def::new(
                    "game.test_gravity",
                    Kind::Float {
                        min: 0.0,
                        max: 100.0,
                    },
                    "9.81",
                    "Gravity",
                    Scope::Shipping,
                )
                .cheat(),
            )
            .unwrap();
        let mut console = Console::with_registry(registry);
        console
            .register(
                Command::new("god", "", "takes no damage", |ctx, _| {
                    ctx.defer("god");
                    ctx.print("god mode");
                    Ok(())
                })
                .cheat(),
            )
            .unwrap();
        console
    }

    #[test]
    fn lines_show_and_set_variables_and_run_commands() {
        let mut console = console();
        assert_eq!(
            console.run("r.test_shadows"),
            ["r.test_shadows = auto (default)"]
        );
        assert_eq!(
            console.run("r.test_shadows off"),
            ["r.test_shadows = off (console)"]
        );
        assert_eq!(
            console.run("game.test_gravity 200"),
            ["error: `200` is not a value of `game.test_gravity`, which takes 0..=100"]
        );
        assert_eq!(console.run("god"), ["god mode"]);
        assert_eq!(console.take_deferred(), ["god"]);
        assert!(console.run("nonsense")[0].starts_with("error: there is no command"));
        assert_eq!(console.run("stat fps"), ["stat fps on"]);
        assert!(console.stats().contains("fps"));
        assert_eq!(console.run("stat fps"), ["stat fps off"]);
        assert!(console.run("stat nonsense")[0].starts_with("error:"));
        assert_eq!(console.run("  # a comment"), Vec::<String>::new());
        assert_eq!(console.run("echo \"two words\" three"), ["two words three"]);
        assert!(console.run("help r.test_shadows")[1].contains("switch auto|on|off"));
        assert_eq!(
            console.run("reset r.test_shadows"),
            ["r.test_shadows = auto (default)"]
        );
        assert!(
            console
                .complete("r.")
                .contains(&"r.test_shadows".to_owned())
        );
        assert!(
            console
                .register(Command::new("help", "", "", |_, _| Ok(())))
                .is_err()
        );
        assert!(
            console
                .register(Command::new("r.test_shadows", "", "", |_, _| Ok(())))
                .is_err(),
            "a variable's name"
        );
    }

    /// A networked session refuses cheats unless the host allows them; alone they run.
    #[test]
    fn a_networked_session_refuses_cheats_unless_the_host_allows_them() {
        let mut console = console();
        console.set_session(Session::Client { host_allows: false });
        assert!(console.run("god")[0].contains("does not allow cheats"));
        assert!(console.run("game.test_gravity 1")[0].contains("does not allow cheats"));
        assert_eq!(
            console.run("game.test_gravity"),
            ["game.test_gravity = 9.81 (default)"]
        );
        assert!(console.take_deferred().is_empty(), "nothing ran");
        // Showing a cheat variable is not a cheat, and neither is an ordinary variable.
        assert_eq!(
            console.run("r.test_shadows on"),
            ["r.test_shadows = on (console)"]
        );
        console.set_session(Session::Host {
            allow_cheats: false,
        });
        assert!(console.run("god")[0].starts_with("error:"));
        console.set_session(Session::Host { allow_cheats: true });
        assert_eq!(console.run("god"), ["god mode"]);
        console.set_session(Session::Client { host_allows: true });
        assert_eq!(
            console.run("game.test_gravity 1"),
            ["game.test_gravity = 1 (console)"]
        );
        console.set_session(Session::Alone);
        assert_eq!(console.run("god"), ["god mode"]);
    }

    /// A console session replays: the recording run into a fresh console prints the same and
    /// leaves the same values.
    #[test]
    fn a_console_session_replays() {
        let mut first = console();
        for (frame, line) in [
            (3, "r.test_shadows off"),
            (3, "stat unit"),
            (7, "game.test_gravity 3.5"),
            (7, "game.test_gravity 300"),
            (12, "god"),
            (15, "help game.test_gravity"),
            (20, "reset r.test_shadows"),
        ] {
            first.set_frame(frame);
            first.run(line);
        }
        let text = first.recording().to_text();
        assert!(text.starts_with("3\tr.test_shadows off\n"));
        let recording = Recording::parse(&text).unwrap();
        assert_eq!(recording, first.recording());

        let mut second = console();
        second.replay(&recording);
        assert_eq!(second.transcript(), first.transcript());
        assert_eq!(second.history(), first.history());
        assert_eq!(second.stats(), first.stats());
        for name in ["r.test_shadows", "game.test_gravity"] {
            assert_eq!(
                second.registry_ref(|r| r.get(name)),
                first.registry_ref(|r| r.get(name))
            );
        }
        assert!(Recording::parse("x\tgod").is_err());
    }

    #[test]
    #[cfg_attr(miri, ignore = "writes files, which Miri's isolation refuses")]
    fn exec_runs_a_file_and_handlers_receive_arguments() {
        static CALLS: AtomicU32 = AtomicU32::new(0);
        let mut console = console();
        console
            .register(Command::new("add", "<a> <b>", "adds", |ctx, args| {
                CALLS.fetch_add(1, Ordering::Relaxed);
                let [a, b] = args[..] else {
                    return Err("add takes two numbers".into());
                };
                let sum: i64 = a.parse::<i64>().map_err(|e| e.to_string())?
                    + b.parse::<i64>().map_err(|e| e.to_string())?;
                ctx.print(sum.to_string());
                Ok(())
            }))
            .unwrap();
        let dir = std::env::temp_dir().join("ackee_console_exec");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("setup.cfg");
        std::fs::write(&file, "# a setup\nadd 2 3\nr.test_shadows off\n").unwrap();
        let out = console.run(&format!("exec \"{}\"", file.display()));
        assert_eq!(out, ["5", "r.test_shadows = off (console)"]);
        assert_eq!(console.run("add 1"), ["error: add takes two numbers"]);
        assert_eq!(CALLS.load(Ordering::Relaxed), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
