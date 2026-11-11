//! Console variables (Phase 85b, ADR 0106): one registry of named, typed settings.
//!
//! Each variable has a kind (a flag, an `auto`/`on`/`off` switch, an integer or a number with a
//! range, text, or one of a list of choices), a default, a help line and a scope:
//! [`Scope::Development`] or [`Scope::Shipping`]. A value can come from five [`Source`]s, and
//! the highest one present wins:
//!
//! 1. the default;
//! 2. a profile in `ackee.toml` (`[cvars]`);
//! 3. the environment, through the variable's old `ACKEE_*` name, read when the value is asked
//!    for;
//! 4. the command line (`--cvar name=value`);
//! 5. the console: the drop-down, the editor and MCP.
//!
//! A shipping build ([`set_shipping`]) refuses development variables from every source and
//! ignores their environment aliases. The engine's own variables are in [`catalog`].
//!
//! ```
//! use ackee_core::cvar::{self, Source, Switch};
//!
//! let mut registry = cvar::Registry::new();
//! registry
//!     .register(cvar::Def::switch("r.example", "Lets the example draw", cvar::Scope::Shipping))
//!     .unwrap();
//! assert_eq!(registry.switch("r.example"), Switch::Auto);
//! registry.set("r.example", "off", Source::Console).unwrap();
//! assert_eq!(registry.switch("r.example"), Switch::Off);
//! ```

pub mod catalog;

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// What kind of value a variable holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// `true` or `false` (`on`/`off`, `1`/`0`, `yes`/`no` are read too).
    Bool,
    /// `auto`, `on` or `off`: a feature the engine decides about unless told. Most of the old
    /// `ACKEE_*` switches are these, since they only ever turned something off.
    Switch,
    /// A whole number in `min..=max`.
    Int { min: i64, max: i64 },
    /// A number in `min..=max`.
    Float { min: f64, max: f64 },
    /// Any text.
    Text,
    /// One of these words.
    Choice(&'static [&'static str]),
}

impl Kind {
    /// The kind's name, as the console's help says it.
    pub fn name(&self) -> &'static str {
        match self {
            Kind::Bool => "bool",
            Kind::Switch => "switch",
            Kind::Int { .. } => "int",
            Kind::Float { .. } => "float",
            Kind::Text => "text",
            Kind::Choice(_) => "choice",
        }
    }

    /// What it takes, for help and for errors: `0..=8`, `auto|on|off`.
    pub fn range(&self) -> String {
        match self {
            Kind::Bool => "true|false".to_owned(),
            Kind::Switch => "auto|on|off".to_owned(),
            Kind::Int { min, max } => format!("{min}..={max}"),
            Kind::Float { min, max } => format!("{min}..={max}"),
            Kind::Text => "text".to_owned(),
            Kind::Choice(choices) => choices.join("|"),
        }
    }
}

/// An `auto`/`on`/`off` switch's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Switch {
    /// The engine decides (the default for every switch).
    Auto,
    On,
    Off,
}

impl Switch {
    pub fn name(self) -> &'static str {
        match self {
            Switch::Auto => "auto",
            Switch::On => "on",
            Switch::Off => "off",
        }
    }

    /// `On` or `Off` as asked, `Auto` as `auto`.
    pub fn or(self, auto: bool) -> bool {
        match self {
            Switch::Auto => auto,
            Switch::On => true,
            Switch::Off => false,
        }
    }
}

/// A variable's value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Switch(Switch),
    Int(i64),
    Float(f64),
    /// Text and choices.
    Text(String),
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Bool(value) => write!(f, "{value}"),
            Value::Switch(value) => f.write_str(value.name()),
            Value::Int(value) => write!(f, "{value}"),
            Value::Float(value) => write!(f, "{value}"),
            Value::Text(value) => f.write_str(value),
        }
    }
}

impl Value {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(value) => Some(*value),
            Value::Switch(value) => Some(value.or(true)),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_float(&self) -> Option<f64> {
        match self {
            Value::Float(value) => Some(*value),
            Value::Int(value) => Some(*value as f64),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Value::Text(value) => Some(value),
            _ => None,
        }
    }
}

/// Whether a shipped game honours a variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// Only development builds: the editor, `ackee run`, tests and test builds.
    Development,
    /// Every build, a game the player bought included.
    Shipping,
}

impl Scope {
    pub fn name(self) -> &'static str {
        match self {
            Scope::Development => "development",
            Scope::Shipping => "shipping",
        }
    }
}

/// Where a value came from, lowest first: a higher source wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Source {
    Default,
    /// A profile in `ackee.toml` or `game.toml` (`[cvars]`).
    Profile,
    /// The variable's old `ACKEE_*` environment variable.
    Environment,
    /// `--cvar name=value`.
    CommandLine,
    /// The console, the editor and MCP.
    Console,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::Default => "default",
            Source::Profile => "profile",
            Source::Environment => "environment",
            Source::CommandLine => "command line",
            Source::Console => "console",
        }
    }

    /// The sources a value is stored for (the environment is read when asked, and the
    /// default is the definition's).
    const STORED: [Source; 3] = [Source::Profile, Source::CommandLine, Source::Console];

    fn slot(self) -> Option<usize> {
        Self::STORED.iter().position(|s| *s == self)
    }
}

/// An old environment variable a console variable stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnvAlias {
    pub name: &'static str,
    /// For a variable whose presence alone meant something (`ACKEE_NO_MICROPHONE`): the value
    /// it means whatever it is set to. `None` reads the variable's value.
    pub when_set: Option<&'static str>,
}

impl EnvAlias {
    /// The variable's value is the console variable's value.
    pub const fn value(name: &'static str) -> Self {
        Self {
            name,
            when_set: None,
        }
    }

    /// The variable being set at all means `value`.
    pub const fn when_set(name: &'static str, value: &'static str) -> Self {
        Self {
            name,
            when_set: Some(value),
        }
    }
}

/// A variable's definition.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Def {
    /// `category.name`, lower case: `r.ray_tracing`, `net.lag_ms`.
    pub name: &'static str,
    pub kind: Kind,
    /// The default, as text the kind parses.
    pub default: &'static str,
    pub help: &'static str,
    pub scope: Scope,
    /// Refused in a networked session unless the host allows cheats (Phase 85c).
    pub cheat: bool,
    /// The old environment variables it stands for, the first set one winning.
    pub env: &'static [EnvAlias],
}

impl Def {
    /// A variable of `kind` defaulting to `default`.
    pub const fn new(
        name: &'static str,
        kind: Kind,
        default: &'static str,
        help: &'static str,
        scope: Scope,
    ) -> Self {
        Self {
            name,
            kind,
            default,
            help,
            scope,
            cheat: false,
            env: &[],
        }
    }

    /// An `auto`/`on`/`off` switch defaulting to `auto`.
    pub const fn switch(name: &'static str, help: &'static str, scope: Scope) -> Self {
        Self::new(name, Kind::Switch, "auto", help, scope)
    }

    /// The same, standing for `env`.
    pub const fn with_env(mut self, env: &'static [EnvAlias]) -> Self {
        self.env = env;
        self
    }

    /// The same, as a cheat.
    pub const fn cheat(mut self) -> Self {
        self.cheat = true;
        self
    }

    /// The category: the part of the name before the first dot.
    pub fn category(&self) -> &'static str {
        self.name.split('.').next().unwrap_or(self.name)
    }
}

/// Why a value was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CvarError {
    /// No variable has the name; the names that start the same way, if any.
    Unknown { name: String, similar: Vec<String> },
    /// The text is not a value of the variable's kind, or is outside its range.
    Invalid {
        name: String,
        value: String,
        expected: String,
    },
    /// A shipping build does not take development variables.
    Development { name: String },
    /// The definition is not one the registry can hold.
    BadDefinition(String),
}

impl fmt::Display for CvarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CvarError::Unknown { name, similar } if similar.is_empty() => {
                write!(f, "there is no console variable `{name}`")
            }
            CvarError::Unknown { name, similar } => write!(
                f,
                "there is no console variable `{name}` (did you mean {}?)",
                similar.join(", ")
            ),
            CvarError::Invalid {
                name,
                value,
                expected,
            } => write!(
                f,
                "`{value}` is not a value of `{name}`, which takes {expected}"
            ),
            CvarError::Development { name } => write!(
                f,
                "`{name}` is a development variable, and a shipping build does not take it"
            ),
            CvarError::BadDefinition(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for CvarError {}

/// A variable as it is now, for listings.
#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    pub def: Def,
    pub value: Value,
    pub source: Source,
    /// Whether a shipping build refuses it now.
    pub refused: bool,
}

#[derive(Debug, Clone)]
struct Entry {
    def: Def,
    default: Value,
    /// A value from each of [`Source::STORED`].
    values: [Option<Value>; 3],
}

/// The registry. The engine's is global ([`global`]); tests make their own.
#[derive(Debug, Default)]
pub struct Registry {
    entries: BTreeMap<&'static str, Entry>,
    /// Values given for names nothing has registered yet (a module's variable named in a
    /// profile before the module loads), applied when they are.
    pending: BTreeMap<String, Vec<(Source, String)>>,
    shipping: bool,
    generation: u64,
    /// Where environment aliases are read: the process's environment unless a test gives its
    /// own ([`Registry::set_environment`]).
    environment: Environment,
}

/// Reads an environment variable.
#[derive(Clone, Default)]
pub struct Environment(Option<std::sync::Arc<ReadVariable>>);

/// How a given environment reads a variable.
type ReadVariable = dyn Fn(&str) -> Option<String> + Send + Sync;

impl fmt::Debug for Environment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            Some(_) => "Environment(given)",
            None => "Environment(process)",
        })
    }
}

impl Environment {
    /// Reads variables with `read` rather than from the process.
    pub fn from_fn(read: impl Fn(&str) -> Option<String> + Send + Sync + 'static) -> Self {
        Self(Some(std::sync::Arc::new(read)))
    }

    fn get(&self, name: &str) -> Option<String> {
        match &self.0 {
            Some(read) => read(name),
            None => std::env::var_os(name).map(|v| v.to_string_lossy().into_owned()),
        }
    }
}

/// What `text` is as a value of `kind`.
pub fn parse(kind: &Kind, text: &str) -> Option<Value> {
    let lower = text.trim().to_ascii_lowercase();
    match kind {
        Kind::Bool => match lower.as_str() {
            "true" | "on" | "1" | "yes" => Some(Value::Bool(true)),
            "false" | "off" | "0" | "no" => Some(Value::Bool(false)),
            _ => None,
        },
        Kind::Switch => match lower.as_str() {
            "auto" | "" => Some(Value::Switch(Switch::Auto)),
            "on" | "1" | "true" | "yes" => Some(Value::Switch(Switch::On)),
            "off" | "0" | "false" | "no" => Some(Value::Switch(Switch::Off)),
            _ => None,
        },
        Kind::Int { min, max } => lower
            .parse::<i64>()
            .ok()
            .filter(|n| (*min..=*max).contains(n))
            .map(Value::Int),
        Kind::Float { min, max } => lower
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n >= *min && *n <= *max)
            .map(Value::Float),
        Kind::Text => Some(Value::Text(text.to_owned())),
        Kind::Choice(choices) => choices
            .iter()
            .find(|choice| choice.eq_ignore_ascii_case(&lower))
            .map(|choice| Value::Text((*choice).to_owned())),
    }
}

/// Splits `name=value` (the command line's `--cvar`).
pub fn parse_assignment(text: &str) -> Result<(&str, &str), String> {
    match text.split_once('=') {
        Some((name, value)) if !name.trim().is_empty() => Ok((name.trim(), value.trim())),
        _ => Err(format!("`{text}` is not name=value")),
    }
}

/// `text`, kept for the rest of the run, once per distinct text: what a gameplay module's
/// variable is defined with (ABI 1.51), since a [`Def`] holds `'static` text. A module
/// registering the same definition again (reloaded) reuses what it was kept as.
pub fn intern(text: &str) -> &'static str {
    static KEPT: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut kept = KEPT
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(found) = kept.get(text) {
        return found;
    }
    let leaked: &'static str = Box::leak(text.to_owned().into_boxed_str());
    kept.insert(leaked);
    leaked
}

/// A list of words kept as [`intern`] keeps text: a module's [`Kind::Choice`].
pub fn intern_list(items: &[&str]) -> &'static [&'static str] {
    type Lists = BTreeMap<Vec<String>, &'static [&'static str]>;
    static KEPT: OnceLock<Mutex<Lists>> = OnceLock::new();
    let key: Vec<String> = items.iter().map(|item| (*item).to_owned()).collect();
    let mut kept = KEPT
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(found) = kept.get(&key) {
        return found;
    }
    let list: Vec<&'static str> = items.iter().map(|item| intern(item)).collect();
    let leaked: &'static [&'static str] = Box::leak(list.into_boxed_slice());
    kept.insert(key, leaked);
    leaked
}

impl Registry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// A registry holding the engine's variables ([`catalog::all`]).
    pub fn with_catalog() -> Self {
        let mut registry = Self::new();
        for def in catalog::all() {
            registry
                .register(*def)
                .expect("the catalog's definitions are valid");
        }
        registry
    }

    /// Adds a variable. Registering the same definition again is allowed (a module reloaded);
    /// a different one under a taken name is not. Values given for the name before it was
    /// registered are applied now; the ones it refuses are returned.
    pub fn register(&mut self, def: Def) -> Result<Vec<CvarError>, CvarError> {
        if def.name.is_empty() || def.name.chars().any(char::is_whitespace) {
            return Err(CvarError::BadDefinition(format!(
                "`{}` is not a console variable's name: it must be one word",
                def.name
            )));
        }
        if let Some(entry) = self.entries.get(def.name) {
            return if entry.def == def {
                Ok(Vec::new())
            } else {
                Err(CvarError::BadDefinition(format!(
                    "`{}` is registered already, differently",
                    def.name
                )))
            };
        }
        let default = parse(&def.kind, def.default).ok_or_else(|| {
            CvarError::BadDefinition(format!(
                "`{}`'s default `{}` is not one of {}",
                def.name,
                def.default,
                def.kind.range()
            ))
        })?;
        self.entries.insert(
            def.name,
            Entry {
                def,
                default,
                values: [None, None, None],
            },
        );
        let mut refused = Vec::new();
        for (source, text) in self.pending.remove(def.name).unwrap_or_default() {
            if let Err(error) = self.set(def.name, &text, source) {
                refused.push(error);
            }
        }
        Ok(refused)
    }

    /// Whether a variable of that name is registered.
    pub fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    /// The definition of a variable.
    pub fn def(&self, name: &str) -> Option<Def> {
        self.entries.get(name).map(|entry| entry.def)
    }

    /// Makes this a shipping build's registry (or not): development variables are then refused
    /// from every source, the ones set already stop applying, and their environment aliases
    /// are ignored.
    pub fn set_shipping(&mut self, shipping: bool) {
        self.shipping = shipping;
        self.generation += 1;
    }

    pub fn is_shipping(&self) -> bool {
        self.shipping
    }

    /// Reads environment aliases through `environment` rather than the process's (tests).
    pub fn set_environment(&mut self, environment: Environment) {
        self.environment = environment;
        self.generation += 1;
    }

    /// Goes up whenever a value may have changed, for systems that apply a variable only when
    /// it does.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn unknown(&self, name: &str) -> CvarError {
        let category = name.split('.').next().unwrap_or(name);
        let similar = self
            .entries
            .keys()
            .filter(|known| {
                known.starts_with(name)
                    || name.starts_with(*known)
                    || (known.contains(name.trim_start_matches(&format!("{category}."))))
            })
            .take(5)
            .map(|known| (*known).to_owned())
            .collect();
        CvarError::Unknown {
            name: name.to_owned(),
            similar,
        }
    }

    /// Sets a variable from `source`, checking its kind and range and the build's scope.
    /// [`Source::Default`] and [`Source::Environment`] cannot be set: the first is the
    /// definition's and the second is the process's.
    pub fn set(&mut self, name: &str, text: &str, source: Source) -> Result<Value, CvarError> {
        let shipping = self.shipping;
        let Some(entry) = self.entries.get_mut(name) else {
            return Err(self.unknown(name));
        };
        if shipping && entry.def.scope == Scope::Development {
            return Err(CvarError::Development {
                name: name.to_owned(),
            });
        }
        let value = parse(&entry.def.kind, text).ok_or_else(|| CvarError::Invalid {
            name: name.to_owned(),
            value: text.to_owned(),
            expected: entry.def.kind.range(),
        })?;
        let Some(slot) = source.slot() else {
            return Err(CvarError::BadDefinition(format!(
                "a value cannot be set from the {}",
                source.name()
            )));
        };
        entry.values[slot] = Some(value.clone());
        self.generation += 1;
        Ok(value)
    }

    /// Sets a variable, or keeps the value for when one of that name is registered. For
    /// profiles and the command line, which may name a module's variables.
    pub fn set_or_keep(&mut self, name: &str, text: &str, source: Source) -> Result<(), CvarError> {
        if self.contains(name) {
            return self.set(name, text, source).map(drop);
        }
        let pending = self.pending.entry(name.to_owned()).or_default();
        pending.retain(|(kept, _)| *kept != source);
        pending.push((source, text.to_owned()));
        Ok(())
    }

    /// The names given values that nothing has registered.
    pub fn unregistered(&self) -> Vec<String> {
        self.pending.keys().cloned().collect()
    }

    /// Forgets the value `source` gave a variable.
    pub fn reset(&mut self, name: &str, source: Source) -> Result<(), CvarError> {
        let Some(entry) = self.entries.get_mut(name) else {
            return Err(self.unknown(name));
        };
        if let Some(slot) = source.slot() {
            entry.values[slot] = None;
            self.generation += 1;
        }
        Ok(())
    }

    /// Forgets every value `source` gave (a profile applied again).
    pub fn reset_source(&mut self, source: Source) {
        if let Some(slot) = source.slot() {
            for entry in self.entries.values_mut() {
                entry.values[slot] = None;
            }
            for values in self.pending.values_mut() {
                values.retain(|(kept, _)| *kept != source);
            }
            self.pending.retain(|_, values| !values.is_empty());
            self.generation += 1;
        }
    }

    /// The value that wins, and where it came from.
    pub fn get(&self, name: &str) -> Option<(Value, Source)> {
        let entry = self.entries.get(name)?;
        Some(self.effective(entry))
    }

    fn effective(&self, entry: &Entry) -> (Value, Source) {
        if self.shipping && entry.def.scope == Scope::Development {
            return (entry.default.clone(), Source::Default);
        }
        for source in [Source::Console, Source::CommandLine] {
            if let Some(value) = source.slot().and_then(|slot| entry.values[slot].clone()) {
                return (value, source);
            }
        }
        if let Some(value) = environment(&entry.def, &self.environment) {
            return (value, Source::Environment);
        }
        if let Some(value) = Source::Profile
            .slot()
            .and_then(|slot| entry.values[slot].clone())
        {
            return (value, Source::Profile);
        }
        (entry.default.clone(), Source::Default)
    }

    /// The value, or `None` for a name nothing registered.
    pub fn value(&self, name: &str) -> Option<Value> {
        self.get(name).map(|(value, _)| value)
    }

    /// A switch's state; `Auto` for anything else.
    pub fn switch(&self, name: &str) -> Switch {
        match self.value(name) {
            Some(Value::Switch(switch)) => switch,
            Some(Value::Bool(true)) => Switch::On,
            Some(Value::Bool(false)) => Switch::Off,
            _ => {
                debug_assert!(self.contains(name), "no console variable `{name}`");
                Switch::Auto
            }
        }
    }

    /// A flag's value (a switch's `auto` is `true`); `false` for anything else.
    pub fn flag(&self, name: &str) -> bool {
        let value = self.value(name).and_then(|value| value.as_bool());
        debug_assert!(value.is_some(), "no flag `{name}`");
        value.unwrap_or(false)
    }

    /// An integer's value; 0 for anything else.
    pub fn int(&self, name: &str) -> i64 {
        let value = self.value(name).and_then(|value| value.as_int());
        debug_assert!(value.is_some(), "no integer `{name}`");
        value.unwrap_or(0)
    }

    /// A number's value; 0 for anything else.
    pub fn float(&self, name: &str) -> f64 {
        let value = self.value(name).and_then(|value| value.as_float());
        debug_assert!(value.is_some(), "no number `{name}`");
        value.unwrap_or(0.0)
    }

    /// Text's (or a choice's) value; empty for anything else.
    pub fn text(&self, name: &str) -> String {
        match self.value(name) {
            Some(Value::Text(text)) => text,
            other => {
                debug_assert!(other.is_some(), "no text `{name}`");
                String::new()
            }
        }
    }

    /// Text that is not empty, or `None`: a path or a list that is either given or not.
    pub fn text_given(&self, name: &str) -> Option<String> {
        Some(self.text(name)).filter(|text| !text.is_empty())
    }

    /// Every variable whose name starts with `prefix` (empty for all), by name.
    pub fn list(&self, prefix: &str) -> Vec<Info> {
        self.entries
            .values()
            .filter(|entry| entry.def.name.starts_with(prefix))
            .map(|entry| {
                let (value, source) = self.effective(entry);
                Info {
                    def: entry.def,
                    value,
                    source,
                    refused: self.shipping && entry.def.scope == Scope::Development,
                }
            })
            .collect()
    }

    /// One variable as it is now.
    pub fn info(&self, name: &str) -> Option<Info> {
        let entry = self.entries.get(name)?;
        let (value, source) = self.effective(entry);
        Some(Info {
            def: entry.def,
            value,
            source,
            refused: self.shipping && entry.def.scope == Scope::Development,
        })
    }

    /// Applies a profile's values as [`Source::Profile`], replacing the last profile's. Names
    /// nothing registered are kept for when something does; the values refused are returned.
    pub fn apply_profile<'a>(
        &mut self,
        values: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Vec<CvarError> {
        self.reset_source(Source::Profile);
        let mut refused = Vec::new();
        for (name, text) in values {
            if let Err(error) = self.set_or_keep(name, text, Source::Profile) {
                refused.push(error);
            }
        }
        refused
    }
}

/// Environment values already reported as unreadable, so each is logged once.
fn warned() -> &'static Mutex<HashSet<String>> {
    static WARNED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    WARNED.get_or_init(|| Mutex::new(HashSet::new()))
}

/// The value `def`'s environment aliases give it, if any is set and reads.
fn environment(def: &Def, environment: &Environment) -> Option<Value> {
    for alias in def.env {
        let Some(raw) = environment.get(alias.name) else {
            continue;
        };
        let text = match alias.when_set {
            Some(value) => value.to_owned(),
            None => raw,
        };
        match parse(&def.kind, &text) {
            Some(value) => return Some(value),
            None => {
                let key = format!("{}={text}", alias.name);
                if warned()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key)
                {
                    crate::log::warn!(
                        variable = alias.name,
                        value = %text,
                        cvar = def.name,
                        expected = %def.kind.range(),
                        "an environment variable's value does not read; ignoring it"
                    );
                }
            }
        }
    }
    None
}

static GLOBAL: OnceLock<RwLock<Registry>> = OnceLock::new();
/// Mirrors the global registry's shipping flag, so the hot readers need no lock to know.
static SHIPPING: AtomicBool = AtomicBool::new(false);
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn global_lock() -> &'static RwLock<Registry> {
    GLOBAL.get_or_init(|| RwLock::new(Registry::with_catalog()))
}

/// The process's registry, for reading.
pub fn global() -> RwLockReadGuard<'static, Registry> {
    global_lock().read().unwrap_or_else(|e| e.into_inner())
}

/// The process's registry, for changing. Bumps [`generation`].
pub fn global_mut() -> RwLockWriteGuard<'static, Registry> {
    GENERATION.fetch_add(1, Ordering::Relaxed);
    global_lock().write().unwrap_or_else(|e| e.into_inner())
}

/// Registers a variable in the process's registry.
pub fn register(def: Def) -> Result<Vec<CvarError>, CvarError> {
    global_mut().register(def)
}

/// Sets a variable in the process's registry.
pub fn set(name: &str, text: &str, source: Source) -> Result<Value, CvarError> {
    global_mut().set(name, text, source)
}

/// Forgets what `source` set a variable to in the process's registry.
pub fn reset(name: &str, source: Source) -> Result<(), CvarError> {
    global_mut().reset(name, source)
}

/// The value that wins in the process's registry.
pub fn get(name: &str) -> Option<(Value, Source)> {
    global().get(name)
}

/// A switch in the process's registry.
pub fn switch(name: &str) -> Switch {
    global().switch(name)
}

/// Whether a switch is `off`: what the old `ACKEE_*=off` readers asked.
pub fn forced_off(name: &str) -> bool {
    switch(name) == Switch::Off
}

/// A flag in the process's registry.
pub fn flag(name: &str) -> bool {
    global().flag(name)
}

/// An integer in the process's registry.
pub fn int(name: &str) -> i64 {
    global().int(name)
}

/// A number in the process's registry.
pub fn float(name: &str) -> f64 {
    global().float(name)
}

/// Text in the process's registry.
pub fn text(name: &str) -> String {
    global().text(name)
}

/// Text in the process's registry that is not empty.
pub fn text_given(name: &str) -> Option<String> {
    global().text_given(name)
}

/// Makes the process a shipping build (or not): see [`Registry::set_shipping`].
pub fn set_shipping(shipping: bool) {
    SHIPPING.store(shipping, Ordering::Relaxed);
    global_mut().set_shipping(shipping);
}

/// Whether the process is a shipping build.
pub fn is_shipping() -> bool {
    SHIPPING.load(Ordering::Relaxed)
}

/// Goes up whenever the process's registry may have changed.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// Applies `--cvar name=value` arguments from the command line to the process's registry.
pub fn apply_command_line<'a>(
    assignments: impl IntoIterator<Item = &'a str>,
) -> Result<(), String> {
    let mut registry = global_mut();
    for assignment in assignments {
        let (name, value) = parse_assignment(assignment)?;
        registry
            .set_or_keep(name, value, Source::CommandLine)
            .map_err(|e| format!("--cvar {assignment}: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const THREADS: Def = Def::new(
        "core.test_threads",
        Kind::Int { min: 0, max: 64 },
        "0",
        "Worker threads",
        Scope::Shipping,
    )
    .with_env(&[EnvAlias::value("ACKEE_CVAR_TEST_THREADS")]);
    const FAKE: Def = Def::new(
        "platform.test_fake",
        Kind::Text,
        "",
        "A development switch",
        Scope::Development,
    )
    .with_env(&[EnvAlias::value("ACKEE_CVAR_TEST_FAKE")]);
    const MIC: Def = Def::new(
        "a.test_microphone",
        Kind::Bool,
        "true",
        "The microphone",
        Scope::Shipping,
    )
    .with_env(&[EnvAlias::when_set("ACKEE_CVAR_TEST_NO_MIC", "false")]);

    type Vars = std::sync::Arc<Mutex<std::collections::HashMap<String, String>>>;

    /// A registry reading a fake environment, and that environment.
    fn with_env() -> (Registry, Vars) {
        let vars: Vars = Default::default();
        let mut registry = registry();
        let read = vars.clone();
        registry.set_environment(Environment::from_fn(move |name| {
            read.lock().unwrap().get(name).cloned()
        }));
        (registry, vars)
    }

    fn registry() -> Registry {
        let mut registry = Registry::new();
        for def in [THREADS, FAKE, MIC] {
            registry.register(def).unwrap();
        }
        registry
    }

    /// The command line beats a profile, which beats the default; the console beats both.
    #[test]
    fn precedence_runs_command_line_over_profile_over_default() {
        let mut registry = registry();
        assert_eq!(
            registry.get("core.test_threads"),
            Some((Value::Int(0), Source::Default))
        );
        registry.apply_profile([("core.test_threads", "4")]);
        assert_eq!(
            registry.get("core.test_threads"),
            Some((Value::Int(4), Source::Profile))
        );
        registry
            .set("core.test_threads", "8", Source::CommandLine)
            .unwrap();
        assert_eq!(
            registry.get("core.test_threads"),
            Some((Value::Int(8), Source::CommandLine))
        );
        registry
            .set("core.test_threads", "2", Source::Console)
            .unwrap();
        assert_eq!(registry.int("core.test_threads"), 2);
        registry
            .reset("core.test_threads", Source::Console)
            .unwrap();
        registry
            .reset("core.test_threads", Source::CommandLine)
            .unwrap();
        assert_eq!(registry.int("core.test_threads"), 4, "the profile again");
        // A profile applied again replaces the last one's values.
        registry.apply_profile([]);
        assert_eq!(registry.int("core.test_threads"), 0);
    }

    /// The old environment variable is an alias that ranks over a profile and under the
    /// command line, and a value it cannot be is ignored.
    #[test]
    fn the_environment_alias_sits_between_profile_and_command_line() {
        let (mut registry, vars) = with_env();
        registry.apply_profile([("core.test_threads", "4")]);
        vars.lock()
            .unwrap()
            .insert("ACKEE_CVAR_TEST_THREADS".into(), "6".into());
        assert_eq!(
            registry.get("core.test_threads"),
            Some((Value::Int(6), Source::Environment))
        );
        registry
            .set("core.test_threads", "8", Source::CommandLine)
            .unwrap();
        assert_eq!(registry.int("core.test_threads"), 8);
        registry
            .reset("core.test_threads", Source::CommandLine)
            .unwrap();
        vars.lock()
            .unwrap()
            .insert("ACKEE_CVAR_TEST_THREADS".into(), "lots".into());
        assert_eq!(registry.int("core.test_threads"), 4, "unreadable: ignored");
        vars.lock().unwrap().remove("ACKEE_CVAR_TEST_THREADS");

        assert!(registry.flag("a.test_microphone"));
        vars.lock()
            .unwrap()
            .insert("ACKEE_CVAR_TEST_NO_MIC".into(), "".into());
        assert!(!registry.flag("a.test_microphone"), "set at all means off");
        vars.lock().unwrap().remove("ACKEE_CVAR_TEST_NO_MIC");
    }

    #[test]
    fn values_are_checked_against_the_kind_and_range() {
        let mut registry = registry();
        let error = registry
            .set("core.test_threads", "65", Source::Console)
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "`65` is not a value of `core.test_threads`, which takes 0..=64"
        );
        assert!(
            registry
                .set("core.test_threads", "-1", Source::Console)
                .is_err()
        );
        assert!(
            registry
                .set("core.test_threads", "two", Source::Console)
                .is_err()
        );
        assert_eq!(registry.int("core.test_threads"), 0, "unchanged");
        assert!(matches!(
            registry.set("core.test_thread", "1", Source::Console),
            Err(CvarError::Unknown { similar, .. }) if similar == ["core.test_threads"]
        ));

        let mut choices = Registry::new();
        choices
            .register(Def::new(
                "r.test_tier",
                Kind::Choice(&["auto", "full", "downlevel"]),
                "auto",
                "",
                Scope::Shipping,
            ))
            .unwrap();
        choices
            .set("r.test_tier", "Downlevel", Source::Console)
            .unwrap();
        assert_eq!(choices.text("r.test_tier"), "downlevel");
        assert!(
            choices
                .set("r.test_tier", "medium", Source::Console)
                .is_err()
        );
        assert!(
            choices
                .register(Def::new(
                    "r.bad",
                    Kind::Float { min: 0.0, max: 1.0 },
                    "2",
                    "",
                    Scope::Shipping
                ))
                .is_err(),
            "a default outside its own range"
        );
    }

    /// A shipping build refuses development variables from every source, stops applying the
    /// ones already set and ignores their environment aliases; shipping ones still work.
    #[test]
    fn a_shipping_build_refuses_development_variables() {
        let (mut registry, vars) = with_env();
        registry
            .set("platform.test_fake", "1001", Source::CommandLine)
            .unwrap();
        assert_eq!(registry.text("platform.test_fake"), "1001");
        registry.set_shipping(true);
        assert_eq!(registry.text("platform.test_fake"), "", "no longer applies");
        assert_eq!(
            registry.set("platform.test_fake", "1002", Source::Console),
            Err(CvarError::Development {
                name: "platform.test_fake".to_owned()
            })
        );
        assert!(
            !registry
                .apply_profile([("platform.test_fake", "1003")])
                .is_empty(),
            "a profile is refused too"
        );
        vars.lock()
            .unwrap()
            .insert("ACKEE_CVAR_TEST_FAKE".into(), "1004".into());
        assert_eq!(
            registry.text("platform.test_fake"),
            "",
            "the alias is ignored"
        );
        assert!(registry.info("platform.test_fake").unwrap().refused);
        registry
            .set("core.test_threads", "3", Source::Console)
            .unwrap();
        assert_eq!(
            registry.int("core.test_threads"),
            3,
            "shipping ones still work"
        );
        registry.set_shipping(false);
        assert_eq!(
            registry.text("platform.test_fake"),
            "1001",
            "the command line's value applies again"
        );
        vars.lock().unwrap().remove("ACKEE_CVAR_TEST_FAKE");
    }

    /// A profile may name a module's variable before the module registers it.
    #[test]
    fn values_wait_for_variables_registered_later() {
        let mut registry = Registry::new();
        registry.apply_profile([("game.test_speed", "2.5")]);
        assert_eq!(registry.unregistered(), ["game.test_speed"]);
        let refused = registry
            .register(Def::new(
                "game.test_speed",
                Kind::Float {
                    min: 0.0,
                    max: 10.0,
                },
                "1",
                "",
                Scope::Shipping,
            ))
            .unwrap();
        assert!(refused.is_empty());
        assert_eq!(registry.float("game.test_speed"), 2.5);
        assert!(registry.unregistered().is_empty());
    }

    #[test]
    fn the_catalog_registers_and_every_alias_is_an_ackee_variable() {
        let registry = Registry::with_catalog();
        for info in registry.list("") {
            assert!(
                info.def.name.contains('.'),
                "{} has no category",
                info.def.name
            );
            assert!(!info.def.help.is_empty(), "{} has no help", info.def.name);
            for alias in info.def.env {
                assert!(alias.name.starts_with("ACKEE_"), "{}", alias.name);
            }
        }
        for category in [
            "r", "a", "net", "trace", "core", "platform", "tools", "console",
        ] {
            assert!(
                !registry.list(&format!("{category}.")).is_empty(),
                "nothing in {category}"
            );
        }
    }
}
