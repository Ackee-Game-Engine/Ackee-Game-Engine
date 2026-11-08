//! ABI 1.51 engine functions (Phases 85b and 85c, ADR 0106): gameplay's console variables and
//! console commands.
//!
//! A module's variables go into the process's one registry ([`ackee_core::cvar::global`]) beside
//! the engine's, so the console, profiles, `--cvar` and MCP reach them as they reach `r.*`; their
//! text is kept for the run ([`cvar::intern`]), once per distinct text. A module's commands are
//! kept in the world's [`ModuleConsole`], which the engine's console reads: it registers each
//! command with a handler that queues the line's arguments here, where
//! [`console_command_next`] takes them, and shows what gameplay printed.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use ackee_abi_core::TextOut;
use ackee_core::console::BUILT_IN;
use ackee_core::cvar::{self, Def, Kind, Scope, Source, Value};
use ackee_ecs::World;
use ackee_script_api::*;

use crate::api::HostState;

/// How many printed lines [`ModuleConsole`] keeps for a console that has not shown them yet.
pub const PRINTED_KEPT: usize = 256;

/// A console command a gameplay module registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleCommand {
    pub name: String,
    /// Its arguments, for help: `<item> [count]`.
    pub usage: String,
    pub help: String,
    pub cheat: bool,
}

/// Lines typed for gameplay's commands that gameplay has not taken, by command, oldest first:
/// shared between the world's [`ModuleConsole`] and the console's handlers.
pub type CommandQueue = Arc<Mutex<BTreeMap<String, VecDeque<String>>>>;

/// Gameplay's console commands and printed lines (ABI 1.51): a world resource the engine's
/// console reads.
#[derive(Debug, Default)]
pub struct ModuleConsole {
    commands: BTreeMap<String, ModuleCommand>,
    queue: CommandQueue,
    printed: VecDeque<String>,
    generation: u64,
}

impl ModuleConsole {
    /// The registered commands, by name.
    pub fn commands(&self) -> impl Iterator<Item = &ModuleCommand> {
        self.commands.values()
    }

    /// Goes up whenever a command is registered or replaced: a console registers them again
    /// only when it moved.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The queue the console's handler for a command pushes into.
    pub fn queue(&self) -> CommandQueue {
        Arc::clone(&self.queue)
    }

    /// Queues a line's arguments for `command`, as the console's handler does.
    pub fn push(&self, command: &str, args: &str) {
        push_command(&self.queue, command, args);
    }

    /// The lines printed since the console last took them, oldest first.
    pub fn take_printed(&mut self) -> Vec<String> {
        self.printed.drain(..).collect()
    }

    /// The lines printed and not yet taken.
    pub fn printed(&self) -> impl Iterator<Item = &str> {
        self.printed.iter().map(String::as_str)
    }
}

/// Queues `args` for `command` on `queue` (a console's handler).
pub fn push_command(queue: &CommandQueue, command: &str, args: &str) {
    queue
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(command.to_owned())
        .or_default()
        .push_back(args.to_owned());
}

fn module_console(world: &mut World) -> &mut ModuleConsole {
    if world.resource::<ModuleConsole>().is_none() {
        world.insert_resource(ModuleConsole::default());
    }
    world
        .resource_mut::<ModuleConsole>()
        .expect("inserted above")
}

// ----- Console variables ------------------------------------------------------------------------

/// The definition a module's arguments describe; `None` for a kind there is not, a range that
/// is not one, or a choice with no words. The registry checks the name and the default.
pub(crate) fn cvar_def(
    name: &str,
    default_value: &str,
    help: &str,
    choices: &str,
    desc: AckeeCvarDesc,
) -> Option<Def> {
    let ranged = desc.min != desc.max;
    if ranged && !(desc.min.is_finite() && desc.max.is_finite() && desc.min < desc.max) {
        return None;
    }
    let kind = match desc.kind {
        ACKEE_CVAR_BOOL => Kind::Bool,
        ACKEE_CVAR_SWITCH => Kind::Switch,
        ACKEE_CVAR_INT if ranged => {
            let (min, max) = (desc.min.ceil(), desc.max.floor());
            if min > max || min < i64::MIN as f64 || max > i64::MAX as f64 {
                return None;
            }
            Kind::Int {
                min: min as i64,
                max: max as i64,
            }
        }
        ACKEE_CVAR_INT => Kind::Int {
            min: i64::MIN,
            max: i64::MAX,
        },
        ACKEE_CVAR_FLOAT if ranged => Kind::Float {
            min: desc.min,
            max: desc.max,
        },
        ACKEE_CVAR_FLOAT => Kind::Float {
            min: f64::MIN,
            max: f64::MAX,
        },
        ACKEE_CVAR_TEXT => Kind::Text,
        ACKEE_CVAR_CHOICE => {
            let words: Vec<&str> = choices
                .split('|')
                .map(str::trim)
                .filter(|word| !word.is_empty())
                .collect();
            if words.is_empty() {
                return None;
            }
            Kind::Choice(cvar::intern_list(&words))
        }
        _ => return None,
    };
    let scope = if desc.flags & ACKEE_CVAR_SHIPPING != 0 {
        Scope::Shipping
    } else {
        Scope::Development
    };
    let def = Def::new(
        cvar::intern(name),
        kind,
        cvar::intern(default_value),
        cvar::intern(help),
        scope,
    );
    Some(if desc.flags & ACKEE_CVAR_CHEAT != 0 {
        def.cheat()
    } else {
        def
    })
}

/// Registers `def` in the process's registry: whether it is (or already was) there.
pub(crate) fn register_def(def: Option<Def>) -> AckeeStatus {
    let Some(def) = def else {
        return ACKEE_ERROR;
    };
    match cvar::register(def) {
        Ok(refused) => {
            for error in refused {
                ackee_core::log::warn!(target: "script", %error, "a value given for a gameplay console variable was refused");
            }
            ACKEE_OK
        }
        Err(error) => {
            ackee_core::log::warn!(target: "script", %error, "a gameplay console variable was refused");
            ACKEE_ERROR
        }
    }
}

pub(crate) fn cvar_register(
    _: &mut HostState,
    _: &mut World,
    name: &str,
    default_value: &str,
    help: &str,
    choices: &str,
    desc: AckeeCvarDesc,
) -> AckeeStatus {
    register_def(cvar_def(name, default_value, help, choices, desc))
}

/// A variable's value now, `None` for a name nothing registered.
pub(crate) fn value(name: &str) -> Option<Value> {
    cvar::get(name).map(|(value, _)| value)
}

/// [`cvar_get_bool`]'s answer.
pub(crate) fn as_bool(value: Option<&Value>) -> bool {
    value.and_then(Value::as_bool).unwrap_or(false)
}

/// [`cvar_get_number`]'s answer.
pub(crate) fn as_number(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Bool(on)) => f64::from(u8::from(*on)),
        Some(other) => other.as_float().unwrap_or(f64::NAN),
        None => f64::NAN,
    }
}

pub(crate) fn cvar_get_bool(_: &mut HostState, _: &mut World, name: &str) -> bool {
    as_bool(value(name).as_ref())
}

pub(crate) fn cvar_get_number(_: &mut HostState, _: &mut World, name: &str) -> f64 {
    as_number(value(name).as_ref())
}

pub(crate) fn cvar_get_text(
    _: &mut HostState,
    _: &mut World,
    name: &str,
    out: TextOut<'_>,
) -> usize {
    value(name).map_or(0, |value| out.put(&value.to_string()))
}

pub(crate) fn cvar_set(_: &mut HostState, _: &mut World, name: &str, value: &str) -> AckeeStatus {
    match cvar::set(name, value, Source::Console) {
        Ok(_) => ACKEE_OK,
        Err(error) => {
            ackee_core::log::debug!(target: "script", %error, "a console variable was not set");
            ACKEE_ERROR
        }
    }
}

pub(crate) fn cvar_generation(_: &mut HostState, _: &mut World) -> u64 {
    cvar::generation()
}

// ----- Console commands ------------------------------------------------------------------------

impl ModuleConsole {
    /// Registers (or replaces) a gameplay command: false for a name that is not one word, a
    /// built-in command's or a console variable's.
    pub fn register(&mut self, command: ModuleCommand) -> bool {
        let name = command.name.as_str();
        if name.is_empty()
            || name.chars().any(char::is_whitespace)
            || BUILT_IN.iter().any(|(built_in, _, _)| *built_in == name)
            || cvar::global().contains(name)
        {
            return false;
        }
        if self.commands.get(name) != Some(&command) {
            self.commands.insert(name.to_owned(), command);
            self.generation += 1;
        }
        true
    }
}

/// Registers (or replaces) a gameplay command; whether its name may be a command's.
pub(crate) fn register_command(
    world: &mut World,
    name: &str,
    usage: &str,
    help: &str,
    cheat: bool,
) -> bool {
    module_console(world).register(ModuleCommand {
        name: name.to_owned(),
        usage: usage.to_owned(),
        help: help.to_owned(),
        cheat,
    })
}

pub(crate) fn console_command_register(
    _: &mut HostState,
    world: &mut World,
    name: &str,
    usage: &str,
    help: &str,
    flags: u32,
) -> AckeeStatus {
    if register_command(world, name, usage, help, flags & ACKEE_CVAR_CHEAT != 0) {
        ACKEE_OK
    } else {
        ACKEE_ERROR
    }
}

/// Registers `name` with no usage or help unless gameplay registered it already (a graph's
/// "On Console Command" event, which needs no registering node).
pub(crate) fn ensure_command(world: &mut World, name: &str) {
    let known = world
        .resource::<ModuleConsole>()
        .is_some_and(|console| console.commands.contains_key(name));
    if !known {
        register_command(world, name, "", "", false);
    }
}

/// The oldest waiting arguments for `name`, taken when they fit `capacity` (`None` takes them
/// whatever their length); their length, or `None` when none wait.
pub(crate) fn next_command(
    world: &World,
    name: &str,
    capacity: Option<usize>,
) -> Option<(usize, Option<String>)> {
    let console = world.resource::<ModuleConsole>()?;
    let mut queue = console.queue.lock().unwrap_or_else(|e| e.into_inner());
    let waiting = queue.get_mut(name)?;
    let length = waiting.front()?.len();
    if capacity.is_some_and(|capacity| capacity < length) {
        return Some((length, None));
    }
    Some((length, waiting.pop_front()))
}

pub(crate) fn console_command_next(
    _: &mut HostState,
    world: &mut World,
    name: &str,
    out: TextOut<'_>,
) -> i64 {
    match next_command(world, name, Some(out.capacity())) {
        None => -1,
        Some((length, taken)) => {
            if let Some(args) = taken {
                out.put(&args);
            }
            i64::try_from(length).unwrap_or(i64::MAX)
        }
    }
}

impl ModuleConsole {
    /// Prints `line` in the console (the next time it looks) and the log; the oldest of more
    /// than [`PRINTED_KEPT`] lines not yet shown are dropped.
    pub fn print(&mut self, line: &str) {
        ackee_core::log::info!(target: "console", "{line}");
        if self.printed.len() >= PRINTED_KEPT {
            self.printed.pop_front();
        }
        self.printed.push_back(line.to_owned());
    }
}

/// Prints `line` in the console and the log.
pub(crate) fn print(world: &mut World, line: &str) {
    module_console(world).print(line);
}

pub(crate) fn console_print(_: &mut HostState, world: &mut World, line: &str) {
    print(world, line);
}
