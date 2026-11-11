//! `pcg.*`: point graphs (Phase 79e): authoring `*.pcg.ron` graphs node by node, running them
//! over an area, and placing and regenerating the scene's procedural volumes.
//!
//! A graph's nodes are edited in its file: each edit is checked (ids, inputs, cycles) before it
//! is written, so a graph on disk always parses. A volume's regeneration is the editor's own,
//! one undo step that keeps the hand edits made to its output.

use ackee_engine::pcg::graph::{Node, Op, PointGraph, catalog};
use ackee_engine::pcg::{Place, Plane, Run, cells_in, hash_cells};
use ackee_engine::scene::format::{EntityDesc, ProceduralDesc, TransformDesc};
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::{compact, failed, maybe};
use crate::toolset::{ToolError, ToolOutput, ToolSet};

const POINT: ParamType = ParamType::Array(&ParamType::Number);
const NAMES: ParamType = ParamType::Array(&ParamType::Text);
const DEVICES: &[&str] = &["auto", "cpu", "gpu"];

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "pcg.nodes",
        title: "Point graph nodes",
        summary: "Lists every node a point graph can use, with its default settings.",
        details: "A node's settings are written as a `*.pcg.ron` writes them, e.g. \
                  `Surface(radius: 4.0)`; `pcg.add_node` and `pcg.set_node` take them so.",
        permission: Permission::Read,
        params: &[],
        result: "one entry per node kind: its name, what it does, its default settings, how \
                 many inputs it reads and whether the GPU runs it.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "pcg.create",
        title: "Create a point graph",
        summary: "Writes a new point graph file, empty or with a starter scatter in it.",
        details: "",
        permission: Permission::Edit,
        params: &[
            Param::required(
                "path",
                ParamType::Path,
                "Where to write it, under the asset directory (`pcg/forest.pcg.ron`)",
            ),
            Param::optional(
                "starter",
                ParamType::Bool,
                "Start with a ground scatter that spawns rocks (true by default)",
            ),
            Param::optional("seed", ParamType::COUNT, "The graph's own seed"),
            Param::optional(
                "cell",
                ParamType::Number,
                "Metres along a side of a cell (64 by default)",
            ),
        ],
        result: "the graph as `pcg.describe` gives it.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "pcg.describe",
        title: "Describe a point graph",
        summary: "Reads a point graph: its nodes, their settings and what each reads.",
        details: "",
        permission: Permission::Read,
        params: &[Param::required(
            "path",
            ParamType::Path,
            "The graph, under the asset directory",
        )],
        result: "the seed, the cell size, the output node and each node's id, kind, \
                 settings, inputs and whether the GPU runs it, in an order where each comes \
                 after what it reads.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "pcg.add_node",
        title: "Add a node",
        summary: "Adds a node to a point graph and writes the graph.",
        details: "The graph is checked before it is written: an input that is not a node, too \
                  many or too few inputs, or a cycle is refused and the file is unchanged.",
        permission: Permission::Edit,
        params: &[
            Param::required("path", ParamType::Path, "The graph"),
            Param::required(
                "op",
                ParamType::Text,
                "Its settings as a graph file writes them: `Thin`, `Prune(radius: 2.0)`",
            ),
            Param::optional(
                "id",
                ParamType::Text,
                "Its id (one is made from its kind when not given)",
            ),
            Param::optional("inputs", NAMES, "The ids of the nodes it reads, in order"),
        ],
        result: "the new node's id and the graph as `pcg.describe` gives it.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "pcg.set_node",
        title: "Change a node",
        summary: "Changes a node's settings or what it reads, and writes the graph.",
        details: "",
        permission: Permission::Edit,
        params: &[
            Param::required("path", ParamType::Path, "The graph"),
            Param::required("id", ParamType::Text, "The node's id"),
            Param::optional("op", ParamType::Text, "Its new settings"),
            Param::optional("inputs", NAMES, "The ids of the nodes it reads, in order"),
            Param::optional(
                "output",
                ParamType::Bool,
                "Make it the graph's output (what a subgraph gives back)",
            ),
        ],
        result: "the graph as `pcg.describe` gives it.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "pcg.remove_node",
        title: "Remove a node",
        summary: "Removes a node and every wire to it, and writes the graph.",
        details: "",
        permission: Permission::Edit,
        params: &[
            Param::required("path", ParamType::Path, "The graph"),
            Param::required("id", ParamType::Text, "The node's id"),
        ],
        result: "the graph as `pcg.describe` gives it.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "pcg.run",
        title: "Run a point graph",
        summary: "Runs a point graph over an area and says what it places.",
        details: "Over level ground at `ground` metres. The output's hash is the same on every \
                  machine for a graph and seed; `verify` runs it on the GPU and the CPU and \
                  fails on any byte of difference.",
        permission: Permission::Read,
        params: &[
            Param::required("path", ParamType::Path, "The graph"),
            Param::required(
                "area",
                POINT,
                "World metres as [min x, min z, max x, max z]",
            ),
            Param::optional(
                "seed",
                ParamType::COUNT,
                "The run's seed (the graph's own by default)",
            ),
            Param::optional("ground", ParamType::Number, "The ground's height in metres"),
            Param::optional(
                "device",
                ParamType::Enum(DEVICES),
                "Where the point-wise nodes run",
            ),
            Param::optional("verify", ParamType::Bool, "Run on both and compare"),
            Param::optional(
                "sample",
                ParamType::COUNT,
                "How many instances to return (10 by default)",
            ),
        ],
        result: "the cells, the instances placed of each prefab and mesh, the output's hash, \
                 where it ran, the time, and the first `sample` instances.",
        read_only: true,
        long_running: true,
    },
    ToolDesc {
        name: "pcg.add_volume",
        title: "Add a procedural volume",
        summary: "Adds an entity that runs a point graph inside its box.",
        details: "A stored volume's output is written as its children by `pcg.regenerate`; a \
                  `runtime` one is generated by the game around its streaming sources.",
        permission: Permission::Edit,
        params: &[
            Param::required(
                "graph",
                ParamType::Path,
                "The graph, under the asset directory",
            ),
            Param::optional("name", ParamType::Text, "The entity's name"),
            Param::optional("position", POINT, "Its centre, as [x, y, z]"),
            Param::optional(
                "half_extents",
                POINT,
                "Its box's half extents, as [x, y, z]",
            ),
            Param::optional("seed", ParamType::COUNT, "Its own seed"),
            Param::optional(
                "runtime",
                ParamType::Bool,
                "Generated by the game at run time",
            ),
            Param::optional(
                "live",
                ParamType::Bool,
                "Regenerated by the editor whenever it changes (true by default)",
            ),
        ],
        result: "the new entity's scene id.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "pcg.regenerate",
        title: "Regenerate a volume",
        summary: "Runs a volume's graph again and writes its output as its children.",
        details: "Children moved or deleted by hand since the last generation are remembered \
                  in the volume's `edits` and stay so; children without a key are kept.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The volume's scene id"),
            Param::optional(
                "forget_edits",
                ParamType::Bool,
                "Drop the hand edits first, putting back what the graph makes",
            ),
        ],
        result: "the cells, the instances written, the hand edits kept, the edits whose point \
                 the graph no longer makes, the time and the output's hash.",
        read_only: false,
        long_running: true,
    },
];

/// The `pcg.*` tools.
#[derive(Debug)]
pub struct PcgTools {
    session: Shared,
}

impl PcgTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for PcgTools {
    fn area(&self) -> &'static str {
        "pcg"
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
        let mut session = self.session.borrow_mut();
        let session = &mut session;
        match desc.name {
            "pcg.nodes" => Ok(ToolOutput::json(json!({ "nodes": nodes() }))),
            "pcg.create" => create(session, args),
            "pcg.describe" => {
                let (_, graph) = read(session, args)?;
                Ok(ToolOutput::json(describe(&graph)))
            }
            "pcg.add_node" => add_node(session, args),
            "pcg.set_node" => set_node(session, args),
            "pcg.remove_node" => {
                let (path, mut graph) = read(session, args)?;
                let id = args.text("id")?;
                if !graph.remove(id) {
                    return Err(ToolError::new(format!("the graph has no node `{id}`")));
                }
                write(&path, &graph)
            }
            "pcg.run" => run(session, args),
            "pcg.add_volume" => add_volume(session, args),
            "pcg.regenerate" => regenerate(session, args),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }
}

fn nodes() -> Vec<Value> {
    catalog()
        .into_iter()
        .map(|(op, about)| {
            let (least, most) = op.arity();
            json!({
                "kind": op.kind(),
                "about": about,
                "settings": op.to_ron(),
                "inputs": { "least": least, "most": if most == usize::MAX { Value::Null } else { most.into() } },
                "gpu": op.on_gpu(),
            })
        })
        .collect()
}

fn describe(graph: &PointGraph) -> Value {
    let order = graph.order().unwrap_or_default();
    let nodes: Vec<Value> = order
        .iter()
        .map(|&i| {
            let node = &graph.nodes[i];
            json!({
                "id": node.id,
                "kind": node.op.kind(),
                "settings": node.op.to_ron(),
                "inputs": node.inputs,
                "gpu": node.op.on_gpu(),
            })
        })
        .collect();
    compact([
        ("seed", json!(graph.seed)),
        ("cell", json!(graph.cell)),
        ("output", maybe(graph.output.clone())),
        ("nodes", json!(nodes)),
    ])
}

fn read(session: &Session, args: &Args) -> Result<(std::path::PathBuf, PointGraph), ToolError> {
    let path = session.asset_path(args.text("path")?)?;
    let text = std::fs::read_to_string(&path)
        .map_err(|e| ToolError::new(format!("cannot read `{}`: {e}", path.display())))?;
    let graph = failed(PointGraph::parse(&text))?;
    Ok((path, graph))
}

fn write(path: &std::path::Path, graph: &PointGraph) -> Result<ToolOutput, ToolError> {
    failed(graph.validate())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| ToolError::new(e.to_string()))?;
    }
    std::fs::write(path, graph.to_ron())
        .map_err(|e| ToolError::new(format!("cannot write `{}`: {e}", path.display())))?;
    Ok(ToolOutput::json(describe(graph)))
}

fn names(values: &[Value], what: &str) -> Result<Vec<String>, ToolError> {
    values
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| ToolError::new(format!("{what} are node ids, and {v} is not one")))
        })
        .collect()
}

fn create(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let path = session.asset_path(args.text("path")?)?;
    if path.exists() {
        return Err(ToolError::new(format!(
            "`{}` already exists",
            path.display()
        )));
    }
    let mut graph = match args.bool("starter", true)? {
        true => ackee_editor_core::procedural::starter_graph(),
        false => PointGraph::default(),
    };
    if let Some(seed) = args.opt_int("seed")? {
        graph.seed = u32::try_from(seed).map_err(|_| ToolError::new("the seed is out of range"))?;
    }
    if let Some(cell) = args.opt_number("cell")? {
        graph.cell = cell as f32;
    }
    write(&path, &graph)
}

fn add_node(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let (path, mut graph) = read(session, args)?;
    let op = failed(Op::parse(args.text("op")?))?;
    let id = match args.opt_text("id")? {
        Some(id) if graph.node(id).is_some() => {
            return Err(ToolError::new(format!(
                "the graph already has a node `{id}`"
            )));
        }
        Some(id) => id.to_owned(),
        None => graph.fresh_id(&op.kind().to_lowercase()),
    };
    let inputs = match args.opt_array("inputs")? {
        Some(values) => names(values, "inputs")?,
        None => Vec::new(),
    };
    graph.nodes.push(Node {
        id: id.clone(),
        op,
        inputs,
        at: None,
    });
    write(&path, &graph)?;
    let mut value = describe(&graph);
    if let Some(object) = value.as_object_mut() {
        object.insert("id".into(), json!(id));
    }
    Ok(ToolOutput::json(value))
}

fn set_node(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let (path, mut graph) = read(session, args)?;
    let id = args.text("id")?.to_owned();
    let op = args
        .opt_text("op")?
        .map(Op::parse)
        .transpose()
        .map_err(ToolError::new)?;
    let inputs = args
        .opt_array("inputs")?
        .map(|values| names(values, "inputs"))
        .transpose()?;
    let output = args.bool("output", false)?;
    let node = graph
        .node_mut(&id)
        .ok_or_else(|| ToolError::new(format!("the graph has no node `{id}`")))?;
    if let Some(op) = op {
        node.op = op;
    }
    if let Some(inputs) = inputs {
        node.inputs = inputs;
    }
    if output {
        graph.output = Some(id);
    }
    write(&path, &graph)
}

fn run(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let path = session.asset_path(args.text("path")?)?;
    let (graph, library) = failed(ackee_engine::pcg::load(&path))?;
    let area: Vec<f32> = args
        .array("area")?
        .iter()
        .filter_map(|v| v.as_f64().map(|v| v as f32))
        .collect();
    let [x0, z0, x1, z1] = area[..] else {
        return Err(ToolError::new("`area` is [min x, min z, max x, max z]"));
    };
    if x1 <= x0 || z1 <= z0 {
        return Err(ToolError::new("`area`'s max must be past its min"));
    }
    let seed = match args.opt_int("seed")? {
        Some(s) => u32::try_from(s).map_err(|_| ToolError::new("the seed is out of range"))?,
        None => graph.seed,
    };
    let ground = Plane(args.opt_number("ground")?.unwrap_or(0.0) as f32);
    let device = failed(ackee_gpu_jobs::ToolDevice::parse(
        args.opt_text("device")?.unwrap_or("auto"),
    ))?;
    let verify = args.bool("verify", false)?;
    let sample = args.opt_int("sample")?.unwrap_or(10).clamp(0, 1000) as usize;
    let run = Run {
        graph: &graph,
        seed,
        ground: &ground,
        library: &library,
        bounds: Some([[x0, f32::MIN, z0], [x1, f32::MAX, z1]]),
    };
    let cells = cells_in(graph.cell, [x0, z0, x1, z1]);
    let started = std::time::Instant::now();
    let (output, ran) = failed(run.cells_on(device, verify, &cells))?;
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    let mut placed = std::collections::BTreeMap::<String, usize>::new();
    for instance in output.iter().flat_map(|c| &c.instances) {
        let key = match &instance.place {
            Place::Prefab(p) => format!("prefab:{p}"),
            Place::Mesh(p) => format!("mesh:{p}"),
        };
        *placed.entry(key).or_default() += 1;
    }
    let instances: Vec<Value> = output
        .iter()
        .flat_map(|c| &c.instances)
        .take(sample)
        .map(|i| {
            json!({
                "key": format!("{:016x}", i.key),
                "place": i.place.path(),
                "position": i.position,
                "yawDegrees": i.yaw.to_degrees(),
                "scale": i.scale,
            })
        })
        .collect();
    let (on, reason) = match ran {
        ackee_gpu_jobs::Ran::Gpu => ("gpu", None),
        ackee_gpu_jobs::Ran::Cpu { reason } => ("cpu", reason),
    };
    Ok(ToolOutput::json(compact([
        ("cells", json!(cells.len())),
        (
            "count",
            json!(output.iter().map(|c| c.instances.len()).sum::<usize>()),
        ),
        ("placed", json!(placed)),
        ("hash", json!(format!("{:#018x}", hash_cells(&output)))),
        ("ranOn", json!(on)),
        ("cpuReason", maybe(reason)),
        ("verified", json!(verify)),
        ("ms", json!(ms)),
        ("instances", json!(instances)),
    ])))
}

fn triple(values: Option<&[Value]>, default: [f32; 3], what: &str) -> Result<[f32; 3], ToolError> {
    let Some(values) = values else {
        return Ok(default);
    };
    let numbers: Vec<f32> = values
        .iter()
        .filter_map(|v| v.as_f64().map(|v| v as f32))
        .collect();
    match numbers[..] {
        [x, y, z] => Ok([x, y, z]),
        _ => Err(ToolError::new(format!("`{what}` is [x, y, z]"))),
    }
}

fn add_volume(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let graph = args.text("graph")?.to_owned();
    if !session.asset_path(&graph)?.is_file() {
        return Err(ToolError::new(format!("there is no graph `{graph}`")));
    }
    let defaults = ProceduralDesc::default();
    let desc = EntityDesc {
        name: Some(
            args.opt_text("name")?
                .unwrap_or("Procedural volume")
                .to_owned(),
        ),
        transform: TransformDesc {
            translation: triple(args.opt_array("position")?, [0.0; 3], "position")?,
            ..Default::default()
        },
        procedural: Some(ProceduralDesc {
            graph,
            seed: args
                .opt_int("seed")?
                .map(|s| u32::try_from(s).map_err(|_| ToolError::new("the seed is out of range")))
                .transpose()?,
            half_extents: triple(
                args.opt_array("half_extents")?,
                defaults.half_extents,
                "half_extents",
            )?,
            runtime: args.bool("runtime", false)?,
            live: args.bool("live", true)?,
            ..defaults
        }),
        ..Default::default()
    };
    let editor = session.editor_mut();
    let entity = failed(editor.create(desc, "Add procedural volume"))?;
    Ok(ToolOutput::json(
        json!({ "id": maybe(editor.scene_id(entity)) }),
    ))
}

fn regenerate(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let id = args.int("entity")?;
    let forget = args.bool("forget_edits", false)?;
    let editor = session.editor_mut();
    let entity = u64::try_from(id)
        .ok()
        .and_then(|id| editor.entity_with_scene_id(id))
        .ok_or_else(|| ToolError::new(format!("no entity in this scene has the id {id}")))?;
    let report = match forget {
        true => failed(editor.clear_procedural_edits(entity))?
            .ok_or_else(|| ToolError::new("a runtime volume is generated by the game"))?,
        false => failed(editor.regenerate_procedural(entity))?,
    };
    Ok(ToolOutput::json(json!({
        "cells": report.cells,
        "instances": report.instances,
        "edits": report.edits,
        "orphaned": report.orphaned,
        "ms": report.ms,
        "hash": format!("{:#018x}", report.hash),
    })))
}
