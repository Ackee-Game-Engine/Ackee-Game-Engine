//! `console.*` (Phase 85b and 85c): console variables read and set, and console lines run, in
//! the session's process: the editor an assistant is attached to, or a headless `ackee mcp`.
//!
//! Values set here come from the console's source, the highest, as if typed into the
//! drop-down. The console these tools run lines in is the session's own, so `stat` and the
//! `trace.*` commands work as they do in a game's.

use ackee_engine::core::console::Console;
use ackee_engine::core::cvar::{self, Source};
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::Shared;
use crate::toolset::{ToolError, ToolOutput, ToolSet};

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "console.cvars",
        title: "List console variables",
        summary: "The console variables whose names start with a prefix, with values and help.",
        details: "Every engine setting that can be changed while running (`r.` rendering, `a.` \
                  audio, `net.` networking, `trace.`, `console.`, `core.`, `platform.`, \
                  `tools.`): its value now and where the value came from (default, profile, \
                  environment, command line or console), its kind and range, its default, \
                  whether it is a development or a shipping variable, whether it is a cheat, \
                  and the old `ACKEE_*` environment variables it stands for.",
        permission: Permission::Read,
        params: &[Param::optional(
            "prefix",
            ParamType::Text,
            "Only names starting with this, e.g. `r.`",
        )],
        result: "cvars: [{name, value, source, kind, range, default, scope, cheat, \
                 environment, help, refused}], and whether this is a shipping build.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "console.set",
        title: "Set a console variable",
        summary: "Sets a console variable from the console's source, or resets it.",
        details: "The value is checked against the variable's kind and range; a shipping \
                  build refuses development variables. With `reset`, the console's value is \
                  forgotten and the next source down applies again (the command line, the \
                  environment, a profile or the default). Some variables are read only when \
                  something starts (a device, a session); their help says so.",
        permission: Permission::Live,
        params: &[
            Param::required("name", ParamType::Text, "The variable, e.g. r.ray_tracing"),
            Param::optional("value", ParamType::Text, "Its new value as text"),
            Param::optional(
                "reset",
                ParamType::Bool,
                "Forget the console's value instead",
            ),
        ],
        result: "the variable's value and source afterwards.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "console.run",
        title: "Run console lines",
        summary: "Runs lines in the session's console and returns what each printed.",
        details: "A line is a variable's name (shows it), a name and a value (sets it), or a \
                  command: `help`, `find`, `reset`, `stat`, `exec`, `echo`, `history` and the \
                  engine's `trace.start`, `trace.stop`, `trace.save` and `trace.hitch`. Cheats \
                  are refused in a networked session whose host does not allow them.",
        permission: Permission::Live,
        params: &[Param::required(
            "lines",
            ParamType::Array(&ParamType::Text),
            "The lines, run in order",
        )],
        result: "lines: [{input, output, ok}], and the stats now shown.",
        read_only: false,
        long_running: false,
    },
];

pub struct ConsoleTools {
    console: Console,
}

impl std::fmt::Debug for ConsoleTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConsoleTools").finish_non_exhaustive()
    }
}

impl ConsoleTools {
    pub fn new(_session: Shared) -> Self {
        let mut console = Console::new();
        for command in ackee_engine::dev_console::engine_commands() {
            let _ = console.register(command);
        }
        Self { console }
    }
}

impl ToolSet for ConsoleTools {
    fn area(&self) -> &'static str {
        "console"
    }

    fn tools(&self) -> &'static [ToolDesc] {
        TOOLS
    }

    fn call(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
        _ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        match desc.name {
            "console.cvars" => Ok(ToolOutput::json(cvars(
                args.opt_text("prefix")?.unwrap_or(""),
            ))),
            "console.set" => set(args),
            "console.run" => self.run(args),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }
}

fn info_json(info: &cvar::Info) -> Value {
    let def = info.def;
    json!({
        "name": def.name,
        "value": info.value.to_string(),
        "source": info.source.name(),
        "kind": def.kind.name(),
        "range": def.kind.range(),
        "default": def.default,
        "scope": def.scope.name(),
        "cheat": def.cheat,
        "environment": def.env.iter().map(|alias| alias.name).collect::<Vec<_>>(),
        "help": def.help,
        "refused": info.refused,
    })
}

fn cvars(prefix: &str) -> Value {
    let registry = cvar::global();
    let list: Vec<Value> = registry.list(prefix).iter().map(info_json).collect();
    json!({ "shipping": registry.is_shipping(), "cvars": list })
}

fn set(args: &Args) -> Result<ToolOutput, ToolError> {
    let name = args.text("name")?;
    if args.bool("reset", false)? {
        cvar::reset(name, Source::Console).map_err(|e| ToolError::new(e.to_string()))?;
    } else {
        let value = args
            .opt_text("value")?
            .ok_or_else(|| ToolError::new("`value` is needed unless `reset` is true"))?;
        cvar::set(name, value, Source::Console).map_err(|e| ToolError::new(e.to_string()))?;
    }
    let info = cvar::global()
        .info(name)
        .ok_or_else(|| ToolError::new(format!("there is no console variable `{name}`")))?;
    Ok(ToolOutput::json(info_json(&info)))
}

impl ConsoleTools {
    fn run(&mut self, args: &Args) -> Result<ToolOutput, ToolError> {
        let lines: Vec<String> = args
            .array("lines")?
            .iter()
            .map(|line| {
                line.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| ToolError::new("`lines` holds text"))
            })
            .collect::<Result<_, _>>()?;
        let mut results = Vec::new();
        for line in lines {
            self.console.run(&line);
            if let Some(last) = self
                .console
                .history()
                .last()
                .filter(|l| l.input == line.trim())
            {
                results.push(json!({
                    "input": last.input,
                    "output": last.output,
                    "ok": last.ok,
                }));
            }
        }
        Ok(ToolOutput::json(json!({
            "lines": results,
            "stats": self.console.stats().iter().collect::<Vec<_>>(),
        })))
    }
}
