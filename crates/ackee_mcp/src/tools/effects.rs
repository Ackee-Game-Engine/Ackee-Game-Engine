//! `effects.*`: Phase 76 for an assistant. An effect (`*.fx.ron`) read as its stacks, changed a
//! module at a time as the effect editor changes it, converted from a `*.particles.ron`,
//! previewed at a moment with the effects debugger's numbers, and a custom module compiled to
//! see what it reads, writes and costs.
//!
//! Changes go through the editor's history, so an assistant's edits undo like anyone's.

use ackee_editor_core::effect_editor::{
    ModuleAt, add_module, module_text, move_module, parse_module, remove_module,
};
use ackee_engine::fx::{EffectDesc, EmitterDesc, Stage, Tier, from_particles, lower};
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::toolset::{ToolError, ToolOutput, ToolSet};

const STAGES: &[&str] = &["spawn", "update", "render"];

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "effects.read",
        title: "An effect's module stacks",
        summary: "A `*.fx.ron` (or a `*.particles.ron`, read as the effect it converts to) as \
                  the effect editor shows it: each emitter's spawn, update and render stacks, \
                  module by module, with the stacks' problems and what the effect can reach.",
        details: "Each module is given by `name` and `text`, its value as the file writes it \
                  (`Rate(30.0)`, `Gravity((0.0, -9.8, 0.0))`). `summary` counts the emitters, \
                  modules, CPU and GPU modules and grids, and the most particles and lights \
                  the effect can have alive.",
        permission: Permission::Read,
        params: &[Param::required(
            "path",
            ParamType::Path,
            "The `*.fx.ron` or `*.particles.ron`, relative to the asset root",
        )],
        result: "`emitters` (name, spawn, update, render: each a list of name and text), \
                 `problems`, `budget` and `summary`.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "effects.edit",
        title: "Change an effect's stacks",
        summary: "Adds, removes, moves or replaces a module of an emitter's stack, or adds or \
                  removes an emitter, as one undo step. A file that does not exist yet is made.",
        details: "`add_module` takes `emitter`, `module` (its text, as `effects.read` gives it), \
                  and optionally `stage` (a CPU module's: spawn or update; every other module \
                  has its own) and `index`. `remove_module`, `move_module` and `set_module` \
                  name a module by `emitter`, `stage` and `index`; `move_module` takes `to`, \
                  `set_module` the new `module`. `add_emitter` takes `emitter` (its name) and \
                  starts it from the default emitter's core modules; `remove_emitter` takes \
                  `emitter`.",
        permission: Permission::Edit,
        params: &[
            Param::required(
                "path",
                ParamType::Path,
                "The `*.fx.ron`, relative to the asset root",
            ),
            Param::required(
                "action",
                ParamType::Enum(&[
                    "add_module",
                    "remove_module",
                    "move_module",
                    "set_module",
                    "add_emitter",
                    "remove_emitter",
                ]),
                "What to do",
            ),
            Param::required("emitter", ParamType::Text, "The emitter, by name"),
            Param::optional("stage", ParamType::Enum(STAGES), "The stack"),
            Param::optional("index", ParamType::COUNT, "The module's place in its stack"),
            Param::optional("to", ParamType::COUNT, "Where a moved module goes"),
            Param::optional("module", ParamType::Text, "A module's text: `Rate(30.0)`"),
        ],
        result: "`at` (stage and index of the module added, moved or set) and the effect as \
                 `effects.read` reads it.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "effects.convert",
        title: "Convert particles to an effect",
        summary: "Writes a `*.particles.ron` as a `*.fx.ron` beside it, one emitter of module \
                  stacks that lowers back to the same description, so it runs and renders \
                  exactly as before.",
        details: "The particles file is left as it is; anything naming it keeps working. The \
                  result says whether the conversion lowers back bit for bit (it always \
                  should).",
        permission: Permission::Edit,
        params: &[Param::required(
            "path",
            ParamType::Path,
            "The `*.particles.ron`, relative to the asset root",
        )],
        result: "`effect` (the new file, relative to the asset root), `identical` and the \
                 effect as `effects.read` reads it.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "effects.preview",
        title: "An effect at a moment",
        summary: "Runs an effect on its own to `time` seconds, exactly as playing it does, and \
                  gives the effects debugger's numbers: each emitter's live particles, capacity, \
                  CPU cost and GPU module size, and the budget warnings.",
        details: "The run is seeded and stepped at 1/60 s with its CPU modules on the fixed \
                  step, so the same time always gives the same numbers. `tier` picks the \
                  lowering (`downlevel` keeps a grid emitter's reduced CPU particles). CPU \
                  times are this machine's, given in ms with the fps they would allow.",
        permission: Permission::Read,
        params: &[
            Param::required(
                "path",
                ParamType::Path,
                "The `*.fx.ron` or `*.particles.ron`, relative to the asset root",
            ),
            Param::optional(
                "time",
                ParamType::Number,
                "Seconds after the start (default 1)",
            ),
            Param::optional(
                "tier",
                ParamType::Enum(&["full", "downlevel"]),
                "The tier it is lowered for (default full)",
            ),
        ],
        result: "`time`, `timeline`, `emitters` (name, live, capacity, cpu_ms, fps, \
                 gpu_instructions, lights), `warnings`, `errors` (modules that did not \
                 compile) and `bounds` (min and max of the live particles).",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "effects.compile_module",
        title: "Compile a custom module",
        summary: "Compiles a custom module as an effect would: a function of a \
                  `*.graph.ron` for the CPU (through the graph VM), or a `*.matgraph.ron` of \
                  Function Inputs and Outputs for the GPU (through the material compiler, \
                  validated by naga).",
        details: "A GPU module gives its outputs, its kernel's naga instruction estimate and \
                  the kernel's WGSL line count; a module that reads what a particle does not \
                  have (a texture, the frame) is refused with the reason.",
        permission: Permission::Read,
        params: &[
            Param::required(
                "graph",
                ParamType::Path,
                "The module, relative to the asset root",
            ),
            Param::optional(
                "function",
                ParamType::Text,
                "A CPU module's function (default `Update`)",
            ),
        ],
        result: "`kind` (cpu or gpu), `ok`, and for a GPU module `outputs`, `instructions` \
                 and `kernel_lines`; `error` when it does not compile.",
        read_only: true,
        long_running: false,
    },
];

/// The `effects.*` tools.
#[derive(Debug)]
pub struct EffectTools {
    session: Shared,
}

impl EffectTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for EffectTools {
    fn area(&self) -> &'static str {
        "effects"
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
            "effects.read" => read(&self.session.borrow(), args),
            "effects.edit" => edit(&mut self.session.borrow_mut(), args),
            "effects.convert" => convert(&mut self.session.borrow_mut(), args),
            "effects.preview" => preview(&self.session.borrow(), args),
            "effects.compile_module" => compile_module(&self.session.borrow(), args),
            other => Err(ToolError::new(format!("unknown tool `{other}`"))),
        }
    }
}

fn round(x: f32) -> Value {
    if x.is_finite() {
        json!((f64::from(x) * 1000.0).round() / 1000.0)
    } else {
        json!(null)
    }
}

fn stage_of(name: &str) -> Option<Stage> {
    Stage::ALL.into_iter().find(|s| s.name() == name)
}

/// An effect as `effects.read` gives it.
fn describe(effect: &EffectDesc) -> Value {
    let stack = |e: &EmitterDesc, stage: Stage| -> Value {
        e.stack(stage)
            .iter()
            .map(|m| json!({ "name": m.name(), "text": module_text(m) }))
            .collect()
    };
    let lowered: Vec<_> = ackee_engine::fx::lower_effect(effect, Tier::Full);
    let summary = ackee_engine::fx::debug::summary(effect, &lowered);
    json!({
        "emitters": effect.emitters.iter().map(|e| json!({
            "name": e.name,
            "spawn": stack(e, Stage::Spawn),
            "update": stack(e, Stage::Update),
            "render": stack(e, Stage::Render),
        })).collect::<Vec<_>>(),
        "problems": effect.problems().iter().map(ToString::to_string).collect::<Vec<_>>(),
        "budget": {
            "particles": effect.budget.particles,
            "lights": effect.budget.lights,
            "cpu_ms": effect.budget.cpu_ms,
        },
        "channel": effect.channel.as_ref().map(|c| json!({
            "name": c.name, "particles_per_event": c.particles_per_event,
            "events_per_second": c.events_per_second, "max_particles": c.max_particles,
            "cull_distance": c.cull_distance,
        })),
        "summary": {
            "emitters": summary.emitters,
            "modules": summary.modules,
            "max_particles": summary.max_particles,
            "max_lights": summary.max_lights,
            "cpu_modules": summary.cpu_modules,
            "gpu_modules": summary.gpu_modules,
            "grids": summary.grids,
        },
    })
}

fn load(session: &Session, relative: &str) -> Result<EffectDesc, ToolError> {
    let path = session.asset_path(relative)?;
    EffectDesc::load(&path).map_err(ToolError::new)
}

fn read(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let effect = load(session, args.text("path")?)?;
    Ok(ToolOutput::json(describe(&effect)))
}

fn edit(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let relative = args.text("path")?.to_owned();
    let action = args.text("action")?.to_owned();
    let emitter = args.text("emitter")?.to_owned();
    let stage = args.opt_text("stage")?.and_then(stage_of);
    let index = args.opt_int("index")?.map(|i| i.max(0) as usize);
    let to = args.opt_int("to")?.map(|i| i.max(0) as usize);
    let module = args.opt_text("module")?.map(str::to_owned);
    if !relative.ends_with(ackee_engine::fx::EFFECT_EXTENSION) {
        return Err(ToolError::new("an effect is edited as its `*.fx.ron`"));
    }
    let path = session.asset_path(&relative)?;
    let at_of = || -> Result<ModuleAt, String> {
        Ok(ModuleAt {
            stage: stage.ok_or("name the module's `stage`")?,
            index: index.ok_or("name the module's `index`")?,
        })
    };
    let label = format!("{} in {emitter}", action.replace('_', " "));
    let (at, effect) = session
        .editor_mut()
        .edit_effect(
            &path,
            &label,
            |effect| -> Result<Option<ModuleAt>, String> {
                Ok(match action.as_str() {
                    "add_module" => {
                        let module = parse_module(module.as_deref().ok_or("give the `module`")?)?;
                        Some(add_module(effect, &emitter, module, stage, index)?)
                    }
                    "remove_module" => {
                        remove_module(effect, &emitter, at_of()?)?;
                        None
                    }
                    "move_module" => Some(move_module(
                        effect,
                        &emitter,
                        at_of()?,
                        to.ok_or("give `to`, where the module goes")?,
                    )?),
                    "set_module" => {
                        let at = at_of()?;
                        let module = parse_module(module.as_deref().ok_or("give the `module`")?)?;
                        if let Some(own) = module.stage()
                            && own != at.stage
                        {
                            return Err(format!(
                                "{} belongs in the {} stack",
                                module.name(),
                                own.name()
                            ));
                        }
                        let slot = effect
                            .emitter_mut(&emitter)
                            .ok_or_else(|| format!("the effect has no emitter `{emitter}`"))?
                            .stack_mut(at.stage)
                            .get_mut(at.index)
                            .ok_or_else(|| format!("no {} module {}", at.stage.name(), at.index))?;
                        *slot = module;
                        Some(at)
                    }
                    "add_emitter" => {
                        if effect.emitter(&emitter).is_some() {
                            return Err(format!("the effect already has an emitter `{emitter}`"));
                        }
                        effect
                            .emitters
                            .push(from_particles(&emitter, &Default::default()));
                        None
                    }
                    "remove_emitter" => {
                        let before = effect.emitters.len();
                        effect.emitters.retain(|e| e.name != emitter);
                        if effect.emitters.len() == before {
                            return Err(format!("the effect has no emitter `{emitter}`"));
                        }
                        None
                    }
                    other => return Err(format!("unknown action `{other}`")),
                })
            },
        )
        .map_err(ToolError::new)?;
    let mut out = describe(&effect);
    if let Some(at) = at {
        out["at"] = json!({ "stage": at.stage.name(), "index": at.index });
    }
    Ok(ToolOutput::json(out))
}

fn convert(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let relative = args.text("path")?.to_owned();
    if !relative.ends_with(".particles.ron") {
        return Err(ToolError::new("convert a `*.particles.ron`"));
    }
    let path = session.asset_path(&relative)?;
    let text = std::fs::read_to_string(&path).map_err(|e| ToolError::new(e.to_string()))?;
    let original: ackee_engine::scene::format::ParticlesDesc =
        ron::from_str(&text).map_err(|e| ToolError::new(format!("{relative}: {e}")))?;
    let out = session
        .editor_mut()
        .convert_particles_file(&path)
        .map_err(ToolError::new)?;
    let effect = EffectDesc::load(&out).map_err(ToolError::new)?;
    let identical = effect
        .emitters
        .first()
        .is_some_and(|e| lower(e, Tier::Full).particles == original);
    let effect_path = out
        .strip_prefix(session.asset_root())
        .unwrap_or(&out)
        .display()
        .to_string()
        .replace('\\', "/");
    let mut result = describe(&effect);
    result["effect"] = json!(effect_path);
    result["identical"] = json!(identical);
    Ok(ToolOutput::json(result))
}

fn preview(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let effect = load(session, args.text("path")?)?;
    let time = args.opt_number("time")?.unwrap_or(1.0).max(0.0) as f32;
    let tier = match args.opt_text("tier")? {
        Some("downlevel") => Tier::Downlevel,
        _ => Tier::Full,
    };
    let mut preview =
        ackee_editor_core::effect_editor::EffectPreview::new(effect, session.asset_root(), tier);
    preview.seek(time);
    let particles = preview.particles();
    let bounds = particles
        .iter()
        .fold(None, |b: Option<([f32; 3], [f32; 3])>, p| {
            let at = p.position.to_array();
            Some(match b {
                Some((lo, hi)) => (
                    std::array::from_fn(|k| lo[k].min(at[k])),
                    std::array::from_fn(|k| hi[k].max(at[k])),
                ),
                None => (at, at),
            })
        });
    Ok(ToolOutput::json(json!({
        "time": round(preview.time()),
        "timeline": round(preview.timeline()),
        "emitters": preview.stats().iter().map(|s| json!({
            "name": s.name,
            "live": s.live,
            "capacity": s.capacity,
            "cpu_ms": round(s.cpu_ms),
            "fps": if s.cpu_ms > 0.0 { round(1000.0 / s.cpu_ms) } else { json!(null) },
            "gpu_instructions": s.gpu_instructions,
            "lights": s.lights,
        })).collect::<Vec<_>>(),
        "warnings": preview.warnings().iter().map(ToString::to_string).collect::<Vec<_>>(),
        "errors": preview.errors,
        "bounds": bounds.map(|(lo, hi)| json!({
            "min": lo.map(round), "max": hi.map(round),
        })),
    })))
}

fn compile_module(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let graph = args.text("graph")?.to_owned();
    let function = args.opt_text("function")?.unwrap_or("Update").to_owned();
    let root = session.asset_root().to_path_buf();
    // Make sure the path stays inside the project.
    session.asset_path(&graph)?;
    if graph.ends_with(ackee_engine::graph::MATERIAL_GRAPH_EXTENSION) {
        return Ok(ToolOutput::json(
            match ackee_engine::fx::gpu::GpuModule::load(&root, &graph) {
                Ok(module) => json!({
                    "kind": "gpu", "ok": true, "outputs": module.outputs,
                    "instructions": module.instructions,
                    "kernel_lines": module.kernel.lines().count(),
                }),
                Err(error) => json!({ "kind": "gpu", "ok": false, "error": error }),
            },
        ));
    }
    Ok(ToolOutput::json(
        match ackee_engine::fx::cpu::CpuModule::load(&root, &graph, &function) {
            Ok(_) => json!({ "kind": "cpu", "ok": true, "function": function }),
            Err(error) => json!({ "kind": "cpu", "ok": false, "error": error }),
        },
    ))
}
