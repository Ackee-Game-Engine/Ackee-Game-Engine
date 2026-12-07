//! `editor.*`, the live half of `game.*`, and the graph debugger.
//!
//! These drive the session itself rather than a child process: what is selected, where the
//! camera looks, play mode, and — while a game is playing — its state, its properties, its
//! functions, its events and its saves. They work in a headless `ackee mcp` too; attached to
//! a running editor (`ackee mcp --attach`) they drive the window a person is looking at.

use std::sync::{Arc, Mutex};

use ackee_editor_core::PlayState;
use ackee_editor_core::graph_debug::{GraphBreakpoint, GraphSection};
use ackee_editor_core::picking::Ray;
use ackee_engine::core::math::Vec3;
use ackee_engine::device_link::{Client, Endpoint};
use ackee_engine::ecs::Entity;
use ackee_engine::game::GameReport;
use ackee_engine::graph::NodeId;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::script_host::{ScriptEvent, ScriptHost};
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::{compact, failed, maybe};
use crate::toolset::{ToolError, ToolOutput, ToolSet};
use crate::value::{self, Entities};

const VEC3: ParamType = ParamType::Array(&ParamType::Number);
const IDS: ParamType = ParamType::Array(&ParamType::INT);

const CAMERA: &[Param] = &[
    Param::optional("focus", VEC3, "The point it orbits, as [x, y, z]"),
    Param::optional("yaw", ParamType::Number, "Around Y, in degrees"),
    Param::optional("pitch", ParamType::Number, "Up and down, in degrees"),
    Param::optional(
        "distance",
        ParamType::Number,
        "How far out it sits, in metres",
    ),
    Param::optional(
        "fov",
        ParamType::Number,
        "Vertical field of view, in degrees",
    ),
];

const STEP_MODES: &[&str] = &["continue", "over", "into", "out"];
const SECTION_KINDS: &[&str] = &["event", "function", "macro"];

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "editor.state",
        title: "Editor state",
        summary: "What the session is doing: play mode, selection, camera and networking.",
        details: "",
        permission: Permission::Read,
        params: &[],
        result: "the play state, the selected entities, the scene camera, whether the \
                 session has a renderer and, with one, what it draws the view with \
                 (`upscaling`: the anti-aliasing, the upscaler, the render and output sizes, \
                 the mip bias and the jitter cycle), and the play-in-editor settings and \
                 statistics.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "editor.select",
        title: "Select",
        summary: "Selects entities, or clears the selection.",
        details: "",
        permission: Permission::Live,
        params: &[Param::optional(
            "entities",
            IDS,
            "The scene ids; none clears it",
        )],
        result: "what is selected now.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "editor.frame",
        title: "Frame the view",
        summary: "Moves the scene camera to take in the selection, or the whole scene.",
        details: "",
        permission: Permission::Live,
        params: &[Param::optional(
            "what",
            ParamType::Enum(&["selection", "all"]),
            "What to frame; the selection by default",
        )],
        result: "the camera afterwards.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "editor.pick",
        title: "Pick along a ray",
        summary: "The entity a ray hits, as clicking in the viewport does.",
        details: "Without a ray the scene camera's own forward direction is used, so `pick` \
                  with no arguments asks what the camera is looking at.",
        permission: Permission::Live,
        params: &[
            Param::optional("from", VEC3, "Where the ray starts, as [x, y, z]"),
            Param::optional("direction", VEC3, "Which way it points, as [x, y, z]"),
        ],
        result: "the entity that was hit, if any.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "editor.camera",
        title: "Scene camera",
        summary: "Reads the scene camera, and moves it when told where.",
        details: "Anything left out is kept.",
        permission: Permission::Live,
        params: CAMERA,
        result: "the camera as it now stands.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "editor.play",
        title: "Play",
        summary: "Starts play mode, or resumes it after a pause.",
        details: "Play mode runs the gameplay module against a copy of the scene; stopping \
                  puts the scene back the way it was.",
        permission: Permission::Live,
        params: &[],
        result: "the play state afterwards.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "editor.pause",
        title: "Pause",
        summary: "Pauses the running game.",
        details: "",
        permission: Permission::Live,
        params: &[],
        result: "the play state afterwards.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "editor.step",
        title: "Step a frame",
        summary: "Runs one frame of the paused game.",
        details: "",
        permission: Permission::Live,
        params: &[Param::optional(
            "frames",
            ParamType::COUNT,
            "How many; one by default",
        )],
        result: "the play state and how many frames have run.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "editor.stop",
        title: "Stop",
        summary: "Leaves play mode and puts the scene back.",
        details: "",
        permission: Permission::Live,
        params: &[],
        result: "the play state afterwards.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "editor.net_play",
        title: "Play-in-editor networking",
        summary: "Reads and changes how play mode runs the game over the network.",
        details: "`mode` is `single`, `listen` (the editor hosts and plays) or `dedicated` \
                  (the editor is a server and the clients play). The settings take effect \
                  the next time play starts.",
        permission: Permission::Live,
        params: &[
            Param::optional(
                "mode",
                ParamType::Enum(&["single", "listen", "dedicated"]),
                "How play mode runs",
            ),
            Param::optional("clients", ParamType::COUNT, "How many client worlds to run"),
            Param::optional("latency_ms", ParamType::COUNT, "Simulated one-way latency"),
            Param::optional("jitter_ms", ParamType::COUNT, "Simulated jitter"),
            Param::optional("loss", ParamType::Number, "Simulated packet loss, 0 to 1"),
        ],
        result: "the settings as they now stand, and one set of statistics per world while \
                 a networked session is running.",
        read_only: false,
        long_running: false,
    },
    // ----- The running game -------------------------------------------------------------
    ToolDesc {
        name: "game.state",
        title: "Game state",
        summary: "The running game's report: frames, globals, positions and sounds.",
        details: "The same shape `game.run` returns, taken from the game playing here.",
        permission: Permission::Live,
        params: &[],
        result: "the report of the running game.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "game.get_property",
        title: "Read a property",
        summary: "Reads a component property from the running game.",
        details: "This is the live value, which the scene file does not have.",
        permission: Permission::Live,
        params: &[
            Param::required("entity", ParamType::INT, "The entity's scene id"),
            Param::required("component", ParamType::Text, "`Type` or `module.Type`"),
            Param::required("property", ParamType::Text, "The property's name"),
        ],
        result: "the property's value and type.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "game.set_property",
        title: "Write a property",
        summary: "Writes a component property in the running game only.",
        details: "The scene file is untouched, so stopping play puts the old value back. \
                  Use `scene.set_property` to change the scene.",
        permission: Permission::Live,
        params: &[
            Param::required("entity", ParamType::INT, "The entity's scene id"),
            Param::required("component", ParamType::Text, "`Type` or `module.Type`"),
            Param::required("property", ParamType::Text, "The property's name"),
            Param::required("value", ParamType::Any, "The new value"),
        ],
        result: "the property's value afterwards.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "game.call_function",
        title: "Call a function",
        summary: "Calls a component's function in the running game.",
        details: "`api.reference` lists each component's functions and what they take.",
        permission: Permission::Live,
        params: &[
            Param::required("entity", ParamType::INT, "The entity's scene id"),
            Param::required("component", ParamType::Text, "`Type` or `module.Type`"),
            Param::required("function", ParamType::Text, "The function's name"),
            Param::optional(
                "args",
                ParamType::Array(&ParamType::Any),
                "The arguments, in order",
            ),
        ],
        result: "what the function returned, if anything.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "game.events",
        title: "Game events",
        summary: "Watches the events gameplay emits, and returns what has arrived.",
        details: "`subscribe` starts watching an event by name; every call returns what has \
                  been collected since the last one. Watching is not undone by stopping \
                  play, so a subscription outlives a session's play runs.",
        permission: Permission::Live,
        params: &[Param::optional(
            "subscribe",
            ParamType::Array(&ParamType::Text),
            "Event names to start watching",
        )],
        result: "the events since the last call, each with its entity, component, name and \
                 arguments, and the names being watched.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "game.pause",
        title: "Pause the game",
        summary: "Pauses the running game, as `editor.pause` does.",
        details: "",
        permission: Permission::Live,
        params: &[],
        result: "the play state afterwards.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "game.step",
        title: "Step the game",
        summary: "Runs one frame of the paused game, as `editor.step` does.",
        details: "",
        permission: Permission::Live,
        params: &[Param::optional(
            "frames",
            ParamType::COUNT,
            "How many; one by default",
        )],
        result: "the play state and how many frames have run.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "game.save",
        title: "Save the game",
        summary: "Writes the running game's state to a save slot.",
        details: "The same files the game's own save writes, in the project's save \
                  directory.",
        permission: Permission::Live,
        params: &[Param::optional(
            "slot",
            ParamType::Text,
            "The slot; `quick` by default",
        )],
        result: "the slot and the file written.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "game.load",
        title: "Load the game",
        summary: "Puts a save slot back into the running game.",
        details: "",
        permission: Permission::Live,
        params: &[Param::optional(
            "slot",
            ParamType::Text,
            "The slot; `quick` by default",
        )],
        result: "the slot, how many entities were spawned, the save version it was written \
                 with, and `fell_back`: why the slot itself could not be used when its backup \
                 loaded instead (`null` otherwise).",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "game.device",
        title: "The game on a device",
        summary: "Points the live `game.*` tools at a game running on a phone or tablet.",
        details: "Start the game with `ackee run --device --live`. While this is on, `game.state`, \
                  `game.get_property`, `game.set_property`, `game.call_function`, `game.events`, \
                  `game.pause` and `game.step` are about the game on the device rather than one \
                  playing here; a saved asset or graph reaches it by itself. Properties are the \
                  gameplay components' own.",
        permission: Permission::Live,
        params: &[Param::optional(
            "on",
            ParamType::Bool,
            "Whether the tools are about the device's game; true by default",
        )],
        result: "the device's name and the entities in its game, each with its scene id, name and \
                 gameplay components; or, turned off, nothing.",
        read_only: false,
        long_running: false,
    },
    // ----- The graph debugger ------------------------------------------------------------
    ToolDesc {
        name: "graph.breakpoint",
        title: "Graph breakpoint",
        summary: "Puts a breakpoint on a graph node, or takes one off.",
        details: "Breakpoints are the editor's own: they are saved with the project's user \
                  file and stop the game when the node runs.",
        permission: Permission::Live,
        params: &[
            Param::required(
                "graph",
                ParamType::Text,
                "The graph component type, qualified (`demo_graph.Door`)",
            ),
            Param::required(
                "section",
                ParamType::Text,
                "`event:<name>`, `function:<name>` or `macro:<name>`",
            ),
            Param::required("node", ParamType::COUNT, "The node's id"),
            Param::optional("on", ParamType::Bool, "Set it, or clear it; set by default"),
            Param::optional(
                "condition",
                ParamType::Text,
                "Stop only while this holds: an expression over pins and variables (`Index == 3`)",
            ),
            Param::optional(
                "hit_count",
                ParamType::Text,
                "Which hits stop: `=3` only the third, `>=3` the third on, `%3` every third",
            ),
        ],
        result: "every breakpoint the project now holds.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.data_breakpoint",
        title: "Graph data breakpoint",
        summary: "Stops the game right after a graph writes a variable, or no longer.",
        details: "Reading the variable doesn't stop. The stop says the old and new values.",
        permission: Permission::Live,
        params: &[
            Param::required(
                "graph",
                ParamType::Text,
                "The graph component type, qualified (`demo_graph.Door`)",
            ),
            Param::required("variable", ParamType::Text, "The variable's name"),
            Param::optional("on", ParamType::Bool, "Set it, or clear it; set by default"),
        ],
        result: "every data breakpoint the project now holds.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.watch",
        title: "Watch in a graph",
        summary: "Computes expressions in the graph run stopped at a breakpoint.",
        details: "Each is written like a breakpoint's condition: variables, pins by name or \
                  as `#7.Value`, and the graph's maths.",
        permission: Permission::Live,
        params: &[Param::required(
            "expressions",
            ParamType::Array(&ParamType::Text),
            "The expressions",
        )],
        result: "each expression with its value, or why it has none.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "graph.step",
        title: "Step a graph",
        summary: "Lets a graph stopped at a breakpoint carry on, one node at a time.",
        details: "`over` runs the next node, `into` follows a call, `out` returns to the \
                  caller, and `continue` runs to the next breakpoint.",
        permission: Permission::Live,
        params: &[Param::required(
            "mode",
            ParamType::Enum(STEP_MODES),
            "How far to go",
        )],
        result: "where the graph is stopped now, if it still is.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.pin_value",
        title: "A pin's value",
        summary: "What a pin last held in the graph stopped at a breakpoint.",
        details: "",
        permission: Permission::Live,
        params: &[
            Param::required(
                "section",
                ParamType::Text,
                "`event:<name>`, `function:<name>` or `macro:<name>`",
            ),
            Param::required("node", ParamType::COUNT, "The node's id"),
            Param::required("pin", ParamType::Text, "The pin's name"),
        ],
        result: "the value, or nothing when the pin has not been reached.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "graph.trace",
        title: "What a graph ran",
        summary: "The nodes a graph instance ran recently, oldest first.",
        details: "",
        permission: Permission::Live,
        params: &[
            Param::required("entity", ParamType::INT, "The entity's scene id"),
            Param::required("component", ParamType::Text, "The graph component's type"),
        ],
        result: "one entry per node the instance ran, oldest first.",
        read_only: true,
        long_running: false,
    },
];

/// The `editor.*`, live `game.*` and graph-debugger tools.
pub struct LiveTools {
    session: Shared,
    /// Events gameplay has emitted since the last drain, and the names being watched.
    events: Arc<Mutex<Vec<ScriptEvent>>>,
    watching: Vec<String>,
    /// The game on a device the `game.*` tools are about (`game.device`).
    device: Option<Client>,
}

impl std::fmt::Debug for LiveTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveTools")
            .field("watching", &self.watching)
            .finish()
    }
}

impl LiveTools {
    pub fn new(session: Shared) -> Self {
        Self {
            session,
            events: Arc::new(Mutex::new(Vec::new())),
            watching: Vec::new(),
            device: None,
        }
    }

    fn link(&mut self, args: &Args) -> Result<ToolOutput, ToolError> {
        if !args.bool("on", true)? {
            self.device = None;
            return Ok(ToolOutput::json(json!({ "device": null })));
        }
        let endpoint = Endpoint::read(&self.session.borrow().project()?.dir)?;
        let mut client = Client::connect(&endpoint)?;
        let found = client
            .request(&json!({ "op": "entities" }), &[])
            .map_err(|error| ToolError::new(error.to_string()))?;
        self.device = Some(client);
        Ok(ToolOutput::json(json!({
            "device": endpoint.device,
            "entities": found["entities"],
        })))
    }

    /// Asks the game on the device what `name` asks of one playing here. A link that has
    /// dropped is made again, once.
    fn ask_device(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
    ) -> Result<ToolOutput, ToolError> {
        let mut request = json!({ "op": desc.name.trim_start_matches("game.") });
        for param in desc.params {
            if let Some(value) = args.value(param.name)? {
                request[param.name] = value.clone();
            }
        }
        let mut answer = match &mut self.device {
            Some(client) => client.request(&request, &[]),
            None => return Err(ToolError::new("no device is linked")),
        };
        if matches!(&answer, Err(error) if error.lost) {
            let mut client =
                Client::connect(&Endpoint::read(&self.session.borrow().project()?.dir)?)?;
            answer = client.request(&request, &[]);
            self.device = Some(client);
        }
        let mut answer = answer.map_err(|error| ToolError::new(error.to_string()))?;
        if let Some(fields) = answer.as_object_mut() {
            fields.remove("ok");
        }
        // The report by itself, as the game playing here gives it.
        Ok(ToolOutput::json(match answer.get_mut("report") {
            Some(report) => report.take(),
            None => answer,
        }))
    }
}

/// The `game.*` tools a game on a device answers.
const ON_DEVICE: &[&str] = &[
    "game.state",
    "game.get_property",
    "game.set_property",
    "game.call_function",
    "game.events",
    "game.pause",
    "game.step",
];

impl ToolSet for LiveTools {
    fn area(&self) -> &'static str {
        "editor"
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
        if desc.name == "game.device" {
            return self.link(args);
        }
        if self.device.is_some() && ON_DEVICE.contains(&desc.name) {
            return self.ask_device(desc, args);
        }
        if desc.name == "game.events" {
            return self.events(args);
        }
        let mut session = self.session.borrow_mut();
        let session = &mut session;
        match desc.name {
            "editor.state" => Ok(ToolOutput::json(state(session))),
            "editor.select" => select(session, args),
            "editor.frame" => frame(session, args),
            "editor.pick" => pick(session, args),
            "editor.camera" => camera(session, args),
            "editor.play" => play(session, PlayState::Playing),
            "editor.pause" | "game.pause" => play(session, PlayState::Paused),
            "editor.stop" => play(session, PlayState::Editing),
            "editor.step" | "game.step" => step(session, args),
            "editor.net_play" => net_play(session, args),
            "game.state" => game_state(session),
            "game.get_property" => get_property(session, args),
            "game.set_property" => set_property(session, args),
            "game.call_function" => call_function(session, args),
            "game.save" => save(session, args),
            "game.load" => load(session, args),
            "graph.breakpoint" => breakpoint(session, args),
            "graph.data_breakpoint" => data_breakpoint(session, args),
            "graph.watch" => watch(session, args),
            "graph.step" => graph_step(session, args),
            "graph.pin_value" => pin_value(session, args),
            "graph.trace" => trace(session, args),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }
}

impl LiveTools {
    fn events(&mut self, args: &Args) -> Result<ToolOutput, ToolError> {
        for name in args.array("subscribe")?.iter().filter_map(Value::as_str) {
            if self.watching.iter().any(|watched| watched == name) {
                continue;
            }
            self.watching.push(name.to_string());
            let collected = Arc::clone(&self.events);
            let mut session = self.session.borrow_mut();
            let Some(host) = session
                .editor_mut()
                .world_mut()
                .resource_mut::<ScriptHost>()
            else {
                return Err(ToolError::new("this session has no script host"));
            };
            host.subscribe(name, move |event| {
                let mut events = collected.lock().unwrap_or_else(|error| error.into_inner());
                // A client that never drains must not grow the buffer without end.
                if events.len() < 4096 {
                    events.push(event.clone());
                }
            });
        }
        let drained: Vec<ScriptEvent> = std::mem::take(
            &mut *self
                .events
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
        );
        let session = self.session.borrow();
        let editor = session.editor();
        let entities = SessionEntities(editor);
        let events: Vec<Value> = drained
            .iter()
            .map(|event| {
                json!({
                    "entity": maybe(editor.scene_id(event.entity)),
                    "component": event.component,
                    "name": event.name,
                    "args": event
                        .args
                        .iter()
                        .map(|arg| value::to_json(arg, &entities))
                        .collect::<Vec<_>>(),
                })
            })
            .collect();
        Ok(ToolOutput::json(json!({
            "events": events,
            "watching": self.watching,
        })))
    }
}

// ----- Addressing ----------------------------------------------------------------------------

struct SessionEntities<'a>(&'a ackee_editor_core::Editor);

impl Entities for SessionEntities<'_> {
    fn id_of(&self, bits: u64) -> Option<u64> {
        self.0.scene_id(Entity::from_bits(bits))
    }

    fn bits_of(&self, id: u64) -> Option<u64> {
        self.0.entity_with_scene_id(id).map(Entity::to_bits)
    }
}

fn entity_of(session: &Session, id: i64) -> Result<Entity, ToolError> {
    u64::try_from(id)
        .ok()
        .and_then(|id| session.editor().entity_with_scene_id(id))
        .ok_or_else(|| ToolError::new(format!("no entity in this scene has the id {id}")))
}

fn vec3(args: &Args, name: &str) -> Result<Option<Vec3>, ToolError> {
    let Some(values) = args.opt_array(name)? else {
        return Ok(None);
    };
    if values.len() != 3 {
        return Err(ToolError::new(format!("`{name}` needs three numbers")));
    }
    let mut out = [0.0f32; 3];
    for (index, value) in values.iter().enumerate() {
        out[index] = value
            .as_f64()
            .ok_or_else(|| ToolError::new(format!("`{name}[{index}]` is not a number")))?
            as f32;
    }
    Ok(Some(Vec3::from(out)))
}

fn section_of(text: &str) -> Result<GraphSection, ToolError> {
    let (kind, name) = text.split_once(':').ok_or_else(|| {
        ToolError::new(format!(
            "`{text}` is not a section: write `{}`",
            SECTION_KINDS
                .iter()
                .map(|kind| format!("{kind}:<name>"))
                .collect::<Vec<_>>()
                .join("`, `")
        ))
    })?;
    Ok(match kind {
        "event" => GraphSection::EventGraph(name.to_string()),
        "function" => GraphSection::Function(name.to_string()),
        "macro" => GraphSection::Macro(name.to_string()),
        other => {
            return Err(ToolError::new(format!(
                "`{other}` is not a kind of section"
            )));
        }
    })
}

fn state_name(state: PlayState) -> &'static str {
    match state {
        PlayState::Editing => "editing",
        PlayState::Playing => "playing",
        PlayState::Paused => "paused",
    }
}

// ----- The editor -----------------------------------------------------------------------------

fn camera_json(camera: &ackee_editor_core::EditorCamera) -> Value {
    json!({
        "focus": [camera.focus.x, camera.focus.y, camera.focus.z],
        "yaw": camera.yaw.to_degrees(),
        "pitch": camera.pitch.to_degrees(),
        "distance": camera.distance,
        "fov": camera.fov_y_degrees,
    })
}

/// What the renderer is drawing the view with, as the editor's Upscaling card shows it: the
/// anti-aliasing in force, the upscaler drawing (`fsr3`, `dlss`, or none), the render and
/// output sizes, the mip bias and the jitter cycle, and whether DLSS could draw here at all.
/// The editor never asks for DLSS, so `dlssAvailable` is false in it on every machine; the
/// player is where DLSS runs.
fn upscaling_json(renderer: &ackee_engine::render::Renderer) -> Value {
    use ackee_engine::render::AntiAliasing;

    let (render, output) = (renderer.render_size(), renderer.size());
    json!({
        "antiAliasing": format!("{:?}", renderer.post_settings().anti_aliasing),
        "quality": renderer.post_settings().upscaler_quality.label(),
        "upscaler": maybe(renderer.active_upscaler()),
        "fsr1": renderer.spatial_upscaling(),
        "renderSize": [render.0, render.1],
        "outputSize": [output.0, output.1],
        "mipBias": renderer.texture_mip_bias(),
        "jitterPhases": renderer.jitter_phases(),
        "dlssAvailable": renderer.upscaler_available(AntiAliasing::Dlss),
    })
}

fn state(session: &Session) -> Value {
    let editor = session.editor();
    let selected: Vec<Value> = editor
        .selected()
        .iter()
        .map(|&entity| maybe(editor.scene_id(entity)))
        .collect();
    let stats: Vec<Value> = editor
        .net_stats()
        .iter()
        .map(|stats| {
            json!({
                "label": stats.label,
                "role": format!("{:?}", stats.role),
                "connected": stats.connected,
                "clients": stats.clients,
                "rttMs": stats.rtt.as_secs_f32() * 1000.0,
                "packetLoss": stats.packet_loss,
                "kbpsSent": stats.kbps_sent,
            })
        })
        .collect();
    compact([
        ("state", json!(state_name(editor.state()))),
        ("selected", json!(selected)),
        ("camera", camera_json(&editor.camera)),
        (
            "renderer",
            json!(
                editor
                    .world()
                    .resource::<ackee_engine::render::Renderer>()
                    .is_some()
            ),
        ),
        (
            "upscaling",
            editor
                .world()
                .resource::<ackee_engine::render::Renderer>()
                .map_or(Value::Null, upscaling_json),
        ),
        ("playClients", json!(editor.play_clients())),
        (
            "netPlay",
            json!({
                "mode": match editor.net_play.mode {
                    ackee_editor_core::NetPlayMode::Standalone => "single",
                    ackee_editor_core::NetPlayMode::ListenServer => "listen",
                    ackee_editor_core::NetPlayMode::DedicatedServer => "dedicated",
                },
                "clients": editor.net_play.clients,
                "latencyMs": editor.net_play.conditions.latency.as_secs_f32() * 1000.0,
                "jitterMs": editor.net_play.conditions.jitter.as_secs_f32() * 1000.0,
                "loss": editor.net_play.conditions.loss,
            }),
        ),
        (
            "netStats",
            if stats.is_empty() {
                Value::Null
            } else {
                json!(stats)
            },
        ),
        (
            "graphPause",
            match editor.graph_pause() {
                Some(pause) => json!({ "graph": pause.type_name }),
                None => Value::Null,
            },
        ),
    ])
}

fn select(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let ids: Vec<i64> = args
        .array("entities")?
        .iter()
        .filter_map(Value::as_i64)
        .collect();
    let entities: Vec<Entity> = ids
        .iter()
        .map(|&id| entity_of(session, id))
        .collect::<Result<_, _>>()?;
    session.editor_mut().set_selection(entities);
    Ok(ToolOutput::json(json!({ "selected": ids })))
}

fn frame(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    match args.opt_text("what")? {
        Some("all") => session.editor_mut().frame_all(),
        _ => session.editor_mut().frame_selection(),
    }
    Ok(ToolOutput::json(camera_json(&session.editor().camera)))
}

fn pick(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let camera = session.editor().camera;
    let eye = camera.transform().translation;
    let from = vec3(args, "from")?.unwrap_or(eye);
    let direction = match vec3(args, "direction")? {
        Some(direction) => direction,
        None => (camera.focus - eye).normalize_or_zero(),
    };
    if direction.length_squared() < 1e-9 {
        return Err(ToolError::new("`direction` cannot be zero"));
    }
    let ray = Ray {
        origin: from,
        direction: direction.normalize(),
    };
    let hit = session.editor_mut().pick(&ray);
    let editor = session.editor();
    Ok(ToolOutput::json(compact([
        (
            "entity",
            maybe(hit.and_then(|entity| editor.scene_id(entity))),
        ),
        (
            "label",
            maybe(hit.and_then(|entity| {
                editor
                    .hierarchy()
                    .into_iter()
                    .find(|row| row.entity == entity)
                    .map(|row| row.label)
            })),
        ),
    ])))
}

fn camera(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let focus = vec3(args, "focus")?;
    let yaw = args.opt_number("yaw")?;
    let pitch = args.opt_number("pitch")?;
    let distance = args.opt_number("distance")?;
    let fov = args.opt_number("fov")?;
    let camera = &mut session.editor_mut().camera;
    if let Some(focus) = focus {
        camera.focus = focus;
    }
    if let Some(yaw) = yaw {
        camera.yaw = (yaw as f32).to_radians();
    }
    if let Some(pitch) = pitch {
        camera.pitch = (pitch as f32).to_radians().clamp(-1.55, 1.55);
    }
    if let Some(distance) = distance {
        camera.distance = (distance as f32).max(0.01);
    }
    if let Some(fov) = fov {
        camera.fov_y_degrees = (fov as f32).clamp(1.0, 179.0);
    }
    Ok(ToolOutput::json(camera_json(&session.editor().camera)))
}

fn play(session: &mut Session, wanted: PlayState) -> Result<ToolOutput, ToolError> {
    let editor = session.editor_mut();
    match wanted {
        PlayState::Playing => editor.play(),
        PlayState::Paused => {
            if editor.state() == PlayState::Editing {
                return Err(ToolError::new("nothing is playing"));
            }
            editor.pause();
        }
        PlayState::Editing => editor.stop(),
    }
    Ok(ToolOutput::json(state(session)))
}

fn step(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let frames = args.opt_int("frames")?.unwrap_or(1).clamp(1, 600);
    if session.editor().state() == PlayState::Editing {
        return Err(ToolError::new(
            "nothing is playing: call `editor.play` first",
        ));
    }
    for _ in 0..frames {
        session.editor_mut().step();
    }
    let mut result = state(session);
    result["stepped"] = json!(frames);
    Ok(ToolOutput::json(result))
}

fn net_play(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    use ackee_editor_core::NetPlayMode;
    let mode = args.opt_text("mode")?.map(str::to_string);
    let clients = args.opt_int("clients")?;
    let latency = args.opt_int("latency_ms")?;
    let jitter = args.opt_int("jitter_ms")?;
    let loss = args.opt_number("loss")?;
    {
        let settings = &mut session.editor_mut().net_play;
        if let Some(mode) = mode {
            settings.mode = match mode.as_str() {
                "listen" => NetPlayMode::ListenServer,
                "dedicated" => NetPlayMode::DedicatedServer,
                _ => NetPlayMode::Standalone,
            };
        }
        if let Some(clients) = clients {
            settings.clients = clients.clamp(1, 4) as usize;
        }
        if let Some(latency) = latency {
            settings.conditions.latency =
                std::time::Duration::from_millis(latency.clamp(0, 2000) as u64);
        }
        if let Some(jitter) = jitter {
            settings.conditions.jitter =
                std::time::Duration::from_millis(jitter.clamp(0, 2000) as u64);
        }
        if let Some(loss) = loss {
            settings.conditions.loss = (loss as f32).clamp(0.0, 1.0);
        }
    }
    Ok(ToolOutput::json(state(session)))
}

// ----- The running game -------------------------------------------------------------------------

fn require_playing(session: &Session) -> Result<(), ToolError> {
    if session.editor().state() == PlayState::Editing {
        return Err(ToolError::new(
            "nothing is playing: call `editor.play` first",
        ));
    }
    Ok(())
}

fn game_state(session: &mut Session) -> Result<ToolOutput, ToolError> {
    require_playing(session)?;
    let report = GameReport::capture(session.editor().world());
    let value: Value = serde_json::from_str(&report.to_json())
        .map_err(|error| ToolError::new(format!("the report is not JSON: {error}")))?;
    Ok(ToolOutput::json(value))
}

/// One live property, as the inspector would show it.
fn live_property(
    session: &mut Session,
    entity: Entity,
    component: &str,
    property: &str,
) -> Result<Value, ToolError> {
    let views = session.editor_mut().components(entity);
    let editor = session.editor();
    let entities = SessionEntities(editor);
    views
        .iter()
        .find(|view| view.type_name == component || view.qualified.as_deref() == Some(component))
        .ok_or_else(|| ToolError::new(format!("the entity has no `{component}`")))?
        .properties
        .iter()
        .find(|row| row.name == property)
        .map(|row| {
            json!({
                "name": row.name,
                "type": value::type_json(&row.ty),
                "value": value::to_json_typed(&row.value, &row.ty, &entities),
            })
        })
        .ok_or_else(|| ToolError::new(format!("`{component}` has no property `{property}`")))
}

fn get_property(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    require_playing(session)?;
    let entity = entity_of(session, args.int("entity")?)?;
    let component = args.text("component")?.to_string();
    let property = args.text("property")?.to_string();
    Ok(ToolOutput::json(live_property(
        session, entity, &component, &property,
    )?))
}

fn set_property(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    require_playing(session)?;
    let entity = entity_of(session, args.int("entity")?)?;
    let component = args.text("component")?.to_string();
    let property = args.text("property")?.to_string();
    let wanted = args
        .value("value")?
        .cloned()
        .ok_or_else(|| ToolError::new("`value` is required"))?;
    let views = session.editor_mut().components(entity);
    let ty = views
        .iter()
        .find(|view| view.type_name == component || view.qualified.as_deref() == Some(&component))
        .ok_or_else(|| ToolError::new(format!("the entity has no `{component}`")))?
        .properties
        .iter()
        .find(|row| row.name == property)
        .map(|row| row.ty.clone())
        .ok_or_else(|| ToolError::new(format!("`{component}` has no property `{property}`")))?;
    let value = {
        let editor = session.editor();
        value::from_json(&ty, &wanted, &SessionEntities(editor))?
    };
    failed(
        session
            .editor_mut()
            .set_property(entity, &component, &property, value, None),
    )?;
    Ok(ToolOutput::json(live_property(
        session, entity, &component, &property,
    )?))
}

fn call_function(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    require_playing(session)?;
    let entity = entity_of(session, args.int("entity")?)?;
    let component = args.text("component")?.to_string();
    let function = args.text("function")?.to_string();
    let wanted: Vec<Value> = args.array("args")?.to_vec();

    let world = session.editor_mut().world_mut();
    let types = world
        .resource::<ScriptHost>()
        .ok_or_else(|| ToolError::new("this session has no script host"))?
        .functions(&component)
        .into_iter()
        .find(|desc| desc.name == function)
        .ok_or_else(|| ToolError::new(format!("`{component}` has no function `{function}`")))?;
    if types.params.len() != wanted.len() {
        return Err(ToolError::new(format!(
            "`{function}` takes {} argument(s), not {}",
            types.params.len(),
            wanted.len()
        )));
    }
    let values: Vec<PropertyValue> = types
        .params
        .iter()
        .zip(&wanted)
        .map(|(param, value)| value::from_json(&param.ty, value, &crate::value::NoEntities))
        .collect::<Result<_, _>>()?;
    let returned = world
        .resource_scope::<ScriptHost, _>(|world, host| {
            host.call_function(world, entity, &component, &function, &values)
        })
        .map_err(|error| ToolError::new(error.to_string()))?;
    let editor = session.editor();
    let entities = SessionEntities(editor);
    Ok(ToolOutput::json(json!({
        "returned": returned
            .as_ref()
            .map_or(Value::Null, |value| value::to_json(value, &entities)),
    })))
}

fn save_slot(args: &Args) -> Result<String, ToolError> {
    Ok(args.opt_text("slot")?.unwrap_or("quick").to_string())
}

fn save(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    require_playing(session)?;
    let slot = save_slot(args)?;
    let world = session.editor().world();
    let assets = world
        .resource::<ackee_engine::game::GameAssets>()
        .ok_or_else(|| ToolError::new("the running game has no save directory"))?;
    let path = assets.save_path(&slot);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            ToolError::new(format!("cannot create the save directory: {error}"))
        })?;
    }
    let version = world
        .resource::<ackee_engine::game::SaveSettings>()
        .map_or(0, |settings| settings.version);
    ackee_engine::scene::save_slot::write(
        &path,
        &ackee_engine::game::capture_scene(world),
        version,
    )
    .map_err(|error| ToolError::new(error.to_string()))?;
    Ok(ToolOutput::json(json!({
        "slot": slot,
        "path": path.to_string_lossy(),
    })))
}

fn load(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    require_playing(session)?;
    let slot = save_slot(args)?;
    let (path, root) = {
        let assets = session
            .editor()
            .world()
            .resource::<ackee_engine::game::GameAssets>()
            .ok_or_else(|| ToolError::new("the running game has no save directory"))?;
        (assets.save_path(&slot), assets.root.clone())
    };
    let loaded = ackee_engine::scene::save_slot::load(&path)
        .map_err(|error| ToolError::new(error.to_string()))?;
    if let Some(why) = &loaded.fell_back {
        // As the game's own load says it, so the editor's Problems panel lists it too.
        ackee_engine::core::log::error!(slot = %slot, %why, "the save slot was damaged; loaded its backup");
    }
    let world = session.editor_mut().world_mut();
    ackee_engine::game::clear_scene(world);
    let spawned =
        ackee_engine::game::spawn_scene(world, &loaded.scene, &root).map_err(ToolError::new)?;
    Ok(ToolOutput::json(json!({
        "slot": slot,
        "entities": spawned.len(),
        "version": loaded.version,
        // Why the slot itself couldn't be used, when what loaded was its backup.
        "fell_back": loaded.fell_back,
    })))
}

// ----- The graph debugger ------------------------------------------------------------------------

fn breakpoints_json(session: &Session) -> Value {
    json!(
        session
            .editor()
            .graph_breakpoints()
            .map(|breakpoint| {
                json!({
                    "graph": breakpoint.graph,
                    "section": match &breakpoint.section {
                        GraphSection::EventGraph(name) => format!("event:{name}"),
                        GraphSection::Function(name) => format!("function:{name}"),
                        GraphSection::Macro(name) => format!("macro:{name}"),
                    },
                    "node": breakpoint.node,
                })
            })
            .collect::<Vec<_>>()
    )
}

fn breakpoint(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let breakpoint = GraphBreakpoint {
        graph: args.text("graph")?.to_string(),
        section: section_of(args.text("section")?)?,
        node: args.int("node")?.max(0) as u32,
    };
    let on = args.bool("on", true)?;
    let condition = args.opt_text("condition")?.map(str::to_owned);
    let hit_count = args
        .opt_text("hit_count")?
        .map(|text| {
            use ackee_editor_core::graph_debug::GraphHitCount;
            let text = text.trim();
            let (make, n): (fn(u64) -> GraphHitCount, &str) =
                if let Some(n) = text.strip_prefix(">=") {
                    (GraphHitCount::AtLeast, n)
                } else if let Some(n) = text.strip_prefix('%') {
                    (GraphHitCount::MultipleOf, n)
                } else {
                    (GraphHitCount::Equals, text.trim_start_matches('='))
                };
            n.trim().parse::<u64>().map(make).map_err(|_| {
                ToolError::new(format!("`{text}` is not a hit count: `=3`, `>=3` or `%3`"))
            })
        })
        .transpose()?;
    if on && (condition.is_some() || hit_count.is_some()) {
        let options = ackee_editor_core::graph_debug::BreakpointOptions {
            condition,
            hit_count,
        };
        session
            .editor_mut()
            .set_graph_breakpoint_options(breakpoint, options)
            .map_err(ToolError::new)?;
    } else {
        session.editor_mut().set_graph_breakpoint(breakpoint, on);
    }
    Ok(ToolOutput::json(json!({
        "breakpoints": breakpoints_json(session),
    })))
}

fn data_breakpoint(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let breakpoint = ackee_editor_core::graph_debug::GraphDataBreakpoint {
        graph: args.text("graph")?.to_string(),
        variable: args.text("variable")?.to_string(),
    };
    let on = args.bool("on", true)?;
    session
        .editor_mut()
        .set_graph_data_breakpoint(breakpoint, on);
    let all: Vec<Value> = session
        .editor()
        .graph_data_breakpoints()
        .map(|d| json!({ "graph": d.graph, "variable": d.variable }))
        .collect();
    Ok(ToolOutput::json(json!({ "data_breakpoints": all })))
}

fn watch(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let expressions: Vec<String> = args
        .array("expressions")?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    if session.editor().graph_pause().is_none() {
        return Err(ToolError::new("no graph is stopped at a breakpoint"));
    }
    let editor = session.editor_mut();
    let previous = editor.graph_watches();
    editor
        .set_graph_watches(expressions.clone())
        .map_err(ToolError::new)?;
    let values = editor.graph_watch_values();
    editor.set_graph_watches(previous).map_err(ToolError::new)?;
    Ok(ToolOutput::json(json!(
        values
            .into_iter()
            .map(|(expression, value)| match value {
                Ok(value) => json!({ "expression": expression, "value": value }),
                Err(error) => json!({ "expression": expression, "error": error }),
            })
            .collect::<Vec<_>>()
    )))
}

fn graph_step(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    use ackee_engine::graph::vm::StepMode;
    let mode = match args.text("mode")? {
        "over" => StepMode::Over,
        "into" => StepMode::Into,
        "out" => StepMode::Out,
        _ => StepMode::Continue,
    };
    if session.editor().graph_pause().is_none() {
        return Err(ToolError::new("no graph is stopped at a breakpoint"));
    }
    session.editor_mut().graph_step(mode);
    Ok(ToolOutput::json(compact([(
        "paused",
        match session.editor().graph_pause() {
            Some(pause) => json!({ "graph": pause.type_name }),
            None => Value::Null,
        },
    )])))
}

fn pin_value(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let section = section_of(args.text("section")?)?.to_section();
    let node = NodeId(args.int("node")?.max(0) as u32);
    let pin = args.text("pin")?.to_string();
    if session.editor().graph_pause().is_none() {
        return Err(ToolError::new("no graph is stopped at a breakpoint"));
    }
    let found = session.editor_mut().graph_pin_value(&section, node, &pin);
    let editor = session.editor();
    let entities = SessionEntities(editor);
    Ok(ToolOutput::json(compact([
        ("pin", json!(pin)),
        (
            "value",
            found.map_or(Value::Null, |value| value::to_json(&value, &entities)),
        ),
    ])))
}

fn trace(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let entity = entity_of(session, args.int("entity")?)?;
    let component = args.text("component")?.to_string();
    let entries = session.editor_mut().graph_trace(entity, &component);
    Ok(ToolOutput::json(json!({
        "trace": entries
            .iter()
            .map(|entry| {
                json!({
                    "tick": entry.tick,
                    "section": match &entry.section {
                        ackee_engine::graph::Section::EventGraph(name) => format!("event:{name}"),
                        ackee_engine::graph::Section::Function(name) => format!("function:{name}"),
                        ackee_engine::graph::Section::Macro(name) => format!("macro:{name}"),
                        other => format!("{other:?}"),
                    },
                    "node": entry.node.0,
                })
            })
            .collect::<Vec<_>>(),
    })))
}
