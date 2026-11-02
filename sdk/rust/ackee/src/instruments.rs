//! Console variables and console commands of the game's own (ABI 1.51, Phases 85b and 85c).
//!
//! [`Context::register_cvar`] adds a named, typed setting to the engine's one registry, beside
//! the engine's `r.*` and `net.*`: the console, `--cvar name=value`, a profile in `ackee.toml`
//! and MCP set it, and a shipping build refuses it unless it is marked shipping. Gameplay reads
//! it back each tick ([`Context::cvar_number`] and friends), or only when
//! [`Context::cvar_generation`] moved. [`Context::register_console_command`] adds a command;
//! the lines typed for it wait for [`Context::take_console_command`]. A cheat (variable or
//! command) is refused by the console in a networked session unless the host allows cheats.
//!
//! On an older host nothing registers, every variable reads as unknown and no line waits.

use ackee_script_api::*;

use crate::Context;
use crate::text::read_text;

/// What a console variable holds ([`CvarDef::kind`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CvarKind<'a> {
    /// `true` or `false`.
    Bool,
    /// `auto`, `on` or `off`.
    Switch,
    /// A whole number in `min..=max`; `min == max` for any.
    Int { min: i64, max: i64 },
    /// A number in `min..=max`; `min == max` for any.
    Float { min: f64, max: f64 },
    /// Any text.
    Text,
    /// One of these words.
    Choice(&'a [&'a str]),
}

/// A console variable of the game's own, for [`Context::register_cvar`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CvarDef<'a> {
    /// `category.name`, one word: `game.gravity`.
    pub name: &'a str,
    pub kind: CvarKind<'a>,
    /// The default, as the console would type it: `9.8`, `true`, `normal`.
    pub default: &'a str,
    pub help: &'a str,
    /// Honoured by a shipped game too; otherwise a development variable.
    pub shipping: bool,
    /// Refused by the console in a networked session unless the host allows cheats.
    pub cheat: bool,
}

fn abi_str(text: &str) -> AckeeStr {
    AckeeStr {
        data: text.as_ptr().cast(),
        length: text.len(),
    }
}

impl Context<'_> {
    /// Whether the host has the ABI 1.51 console variable and command calls.
    pub fn has_instruments(&self) -> bool {
        self.api().abi_minor >= ACKEE_INSTRUMENTS_MINOR
    }

    /// Registers a console variable; values a profile or the command line gave its name before
    /// apply now. True when it is registered (again, for a module reloaded with the same
    /// definition); false for a bad name, range or default, a name another definition has, and
    /// on an older host.
    pub fn register_cvar(&mut self, def: &CvarDef<'_>) -> bool {
        if !self.has_instruments() {
            return false;
        }
        let (kind, min, max, choices) = match def.kind {
            CvarKind::Bool => (ACKEE_CVAR_BOOL, 0.0, 0.0, String::new()),
            CvarKind::Switch => (ACKEE_CVAR_SWITCH, 0.0, 0.0, String::new()),
            CvarKind::Int { min, max } => (ACKEE_CVAR_INT, min as f64, max as f64, String::new()),
            CvarKind::Float { min, max } => (ACKEE_CVAR_FLOAT, min, max, String::new()),
            CvarKind::Text => (ACKEE_CVAR_TEXT, 0.0, 0.0, String::new()),
            CvarKind::Choice(words) => (ACKEE_CVAR_CHOICE, 0.0, 0.0, words.join("|")),
        };
        let mut flags = 0;
        if def.shipping {
            flags |= ACKEE_CVAR_SHIPPING;
        }
        if def.cheat {
            flags |= ACKEE_CVAR_CHEAT;
        }
        let desc = AckeeCvarDesc {
            struct_size: size_of::<AckeeCvarDesc>() as u32,
            kind,
            min,
            max,
            flags,
        };
        host_call!(
            self,
            cvar_register,
            abi_str(def.name),
            abi_str(def.default),
            abi_str(def.help),
            abi_str(&choices),
            &desc
        ) == ACKEE_OK
    }

    /// A flag's value (a switch is false only when `off`); false for any other variable, a
    /// name nothing registered and on an older host.
    pub fn cvar_bool(&self, name: &str) -> bool {
        self.has_instruments() && host_call!(self, cvar_get_bool, abi_str(name))
    }

    /// An int's or a float's value (a flag 1 or 0); `None` for any other variable, a name
    /// nothing registered and on an older host.
    pub fn cvar_number(&self, name: &str) -> Option<f64> {
        if !self.has_instruments() {
            return None;
        }
        let value = host_call!(self, cvar_get_number, abi_str(name));
        (!value.is_nan()).then_some(value)
    }

    /// Any variable's value as the console shows it (`true`, `auto`, `3`, `0.5`, the text);
    /// empty for a name nothing registered and on an older host.
    pub fn cvar_text(&self, name: &str) -> String {
        if !self.has_instruments() {
            return String::new();
        }
        read_text(|buffer| {
            host_call!(
                self,
                cvar_get_text,
                abi_str(name),
                buffer.as_mut_ptr().cast(),
                buffer.len()
            )
        })
    }

    /// Sets a variable as the console does, from text its kind reads. False for a name nothing
    /// registered, a value it does not take, a development variable in a shipping build and on
    /// an older host.
    pub fn set_cvar(&mut self, name: &str, value: &str) -> bool {
        self.has_instruments()
            && host_call!(self, cvar_set, abi_str(name), abi_str(value)) == ACKEE_OK
    }

    /// Goes up whenever any console variable may have changed; 0 on an older host.
    pub fn cvar_generation(&self) -> u64 {
        if !self.has_instruments() {
            return 0;
        }
        host_call!(self, cvar_generation)
    }

    /// Registers (or replaces) a console command: `usage` names its arguments for help
    /// (`<item> [count]`). False for a name that is not one word, a built-in's or a variable's,
    /// and on an older host.
    pub fn register_console_command(
        &mut self,
        name: &str,
        usage: &str,
        help: &str,
        cheat: bool,
    ) -> bool {
        if !self.has_instruments() {
            return false;
        }
        let flags = if cheat { ACKEE_CVAR_CHEAT } else { 0 };
        host_call!(
            self,
            console_command_register,
            abi_str(name),
            abi_str(usage),
            abi_str(help),
            flags
        ) == ACKEE_OK
    }

    /// Takes the oldest line typed for the command `name` that has not been taken: its
    /// arguments (the words after the name, one space apart), or `None` when none waits.
    pub fn take_console_command(&mut self, name: &str) -> Option<String> {
        if !self.has_instruments() {
            return None;
        }
        let mut buffer = vec![0u8; 64];
        let mut length = host_call!(
            self,
            console_command_next,
            abi_str(name),
            buffer.as_mut_ptr().cast(),
            buffer.len()
        );
        // Not taken when it did not fit: again with room.
        if usize::try_from(length).is_ok_and(|length| length > buffer.len()) {
            buffer.resize(length as usize, 0);
            length = host_call!(
                self,
                console_command_next,
                abi_str(name),
                buffer.as_mut_ptr().cast(),
                buffer.len()
            );
        }
        let length = usize::try_from(length).ok()?.min(buffer.len());
        buffer.truncate(length);
        Some(String::from_utf8_lossy(&buffer).into_owned())
    }

    /// Prints a line in the console and the log; nothing on an older host.
    pub fn console_print(&mut self, line: &str) {
        if self.has_instruments() {
            host_call!(self, console_print, abi_str(line));
        }
    }
}
