//! The node registry: what a node with a given key is.
//!
//! A [`Node`] in an asset is only an id, a key and values. The registry turns it into a
//! [`NodeDef`]: its pins (execution and value pins, with reflection v2 types or wildcards),
//! its [`NodeKind`] and the [`NodeOp`] the compiler turns into instructions.
//!
//! Nodes come from several places, and their keys say which:
//!
//! | Keys | Nodes |
//! |---|---|
//! | `flow.*` | Branch, Sequence, loops, Gate, DoOnce, FlipFlop, Select, switches, Reroute |
//! | `math.<Op>.<type>`, `logic.*`, `convert.<from>.<to>`, `string.*`, `entity.*` | Generated for every reflection v2 type |
//! | `latent.*` | Delay, NextTick, Tween |
//! | `event.*` | BeginPlay, Tick, FixedTick, EndPlay, physics events, input actions, custom events |
//! | `function.Entry`, `function.Return`, `macro.Entry`, `macro.Exit` | The ends of a function or macro body |
//! | `self.get.<var>`, `self.set.<var>`, `self.call.<name>`, `self.macro.<name>` | The graph's own variables, functions, custom events and macros |
//! | `local.get.<name>`, `local.set.<name>` | A function's locals |
//! | `native.<name>` | Engine functions |
//! | `get.<Type>.<field>`, `set.<Type>.<field>` | Fields of engine, C++, Rust and graph components |
//! | `call.<Type>.<function>` | Graph-callable functions of components and function libraries |
//! | `on.<Type>.<event>` | Events a component on the same entity announces |
//! | `net.HasAuthority`, `net.IsLocallyControlled`, `net.IsServer` | Networking queries |
//! | `macro.<Library>.<name>` | Macros of macro libraries |
//!
//! The registry is plain data filled from descriptions ([`FunctionDesc`], [`FieldDesc`],
//! [`EventDesc`], [`GraphAsset`]s), so it doesn't depend on the script host.

mod animation;
mod arrays;
mod builtins;
mod check;
mod collections;
mod dispatch;
mod material;
mod math;
mod reference;
mod structs;
mod synth;
mod timers;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use ackee_reflect::{
    EnumDesc, EventDesc, FieldDesc, FunctionDesc, FunctionFlags, ParamDesc, PropertyValue,
    StructDesc, TypeDesc,
};
use ackee_scene::format::PropertyLiteral;
use ackee_scene::reflected::EngineComponents;

use crate::asset::{Function, GraphAsset, GraphKind, Macro, Node, Param, literal_value};
use crate::diagnostic::Section;
use crate::types::{PinType, TypeError, TypeExpr, is_identifier};

pub use animation::{
    AnimPin, AnimSetting, AnimValue, AnimationNode, OUTPUT_NATIVE, POSE_OUT, SettingKind,
    animation_nodes,
};
pub use builtins::{DEFAULT_MAX_ITERATIONS, MAX_BRANCHES, PHYSICS_COMPONENT};

/// The `Ease` enum the `Tween` node's and the `Ease` node's pins take: the curves of
/// `ackee_core::ease`, numbered as the SDKs number them.
pub fn ease_enum() -> Arc<ackee_reflect::EnumDesc> {
    static EASE: std::sync::OnceLock<Arc<ackee_reflect::EnumDesc>> = std::sync::OnceLock::new();
    EASE.get_or_init(|| {
        Arc::new(ackee_reflect::EnumDesc {
            name: "Ease".to_owned(),
            values: ackee_core::ease::Ease::ALL
                .iter()
                .map(|curve| (curve.name().to_owned(), *curve as i32))
                .collect(),
        })
    })
    .clone()
}

/// An `Ease` input, linear unless set.
pub(crate) fn ease_pin() -> PinDef {
    PinDef::input("Ease", TypeDesc::Enum(ease_enum())).with_default(PropertyValue::Enum(0))
}
pub use crate::types::is_collection_name;
pub use dispatch::{ENTITY_COMPONENT, NET_COMPONENT};
pub use material::{
    ANY_DOMAIN, BLEND_MODES, CUSTOM_TYPES, DomainMask, MaterialDomain, MaterialNode, MaterialPin,
    MaterialSetting, MaterialSettingKind, POST_STAGES, SHADING_MODELS, custom_input, material_node,
    material_nodes, material_pins, setting_names,
};
pub use math::{MathFn, MathOp};
pub use reference::{node_reference, node_reference_path};
pub(crate) use structs::make_node;
pub use structs::{EnumOp, StructOp};
pub use synth::{
    FILTER_MODES, NOISES, SynthNode, SynthSetting, SynthSettingKind, WAVES, synth_node, synth_nodes,
};
pub use timers::{TIMERS_VARIABLE, TimerOp, timer_table_type, uses_timers};

/// Which way a pin faces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PinDir {
    In,
    Out,
}

/// Which types a wildcard pin accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Accepts {
    Any,
    /// Enum values only.
    Enum,
    /// Types [`latent.Tween`](NodeOp::Latent) can blend: floats, vectors, colors and
    /// rotations.
    Blendable,
    /// A map's entries (on an `array` pin: a `map<K, V>`).
    Map,
    /// A set's entries (on an `array` pin: a `set<T>`).
    Set,
}

/// Which part of its group's type a wildcard pin carries: the whole type, or, for a map's or
/// set's entry, its key or value. A part pin never decides the group's type; the map or set
/// pin does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Part {
    #[default]
    Whole,
    Key,
    Value,
}

/// A pin whose type comes from what is connected. Pins of one node with the same `group`
/// share a type; `array` pins hold arrays of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Wildcard {
    pub group: u8,
    pub array: bool,
    pub accepts: Accepts,
    pub part: Part,
}

impl Wildcard {
    pub const fn any(group: u8) -> Self {
        Self {
            group,
            array: false,
            accepts: Accepts::Any,
            part: Part::Whole,
        }
    }
}

/// What travels along a pin.
#[derive(Debug, Clone, PartialEq)]
pub enum PinKind {
    Exec,
    Value(TypeDesc),
    Wildcard(Wildcard),
    /// A pose handle (animation graphs only). It has no [`TypeDesc`] because a pose is not a
    /// reflected value: it names a node of the pose expression the host builds this tick.
    Pose,
}

impl PinKind {
    pub const fn is_exec(&self) -> bool {
        matches!(self, Self::Exec)
    }

    pub const fn is_pose(&self) -> bool {
        matches!(self, Self::Pose)
    }
}

impl fmt::Display for PinKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exec => f.write_str("exec"),
            Self::Pose => f.write_str(crate::types::POSE),
            Self::Value(ty) => ty.fmt(f),
            Self::Wildcard(w) => {
                let accepts = match w.accepts {
                    Accepts::Any => "",
                    Accepts::Enum => " enum",
                    Accepts::Blendable => " blendable",
                    Accepts::Map => return write!(f, "map<wildcard {}>", w.group),
                    Accepts::Set => return write!(f, "set<wildcard {}>", w.group),
                };
                let part = match w.part {
                    Part::Whole => "",
                    Part::Key => "key of ",
                    Part::Value => "value of ",
                };
                if w.array {
                    write!(f, "array<{part}wildcard {}{accepts}>", w.group)
                } else {
                    write!(f, "{part}wildcard {}{accepts}", w.group)
                }
            }
        }
    }
}

/// What an asset pin loads (Phase 38b): the graph editor's asset picker offers files of this
/// type and refuses others. The engine function that takes the asset declares it; a variable,
/// or a pin whose function declares none, takes any file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssetType {
    /// A sound file: WAV, Ogg Vorbis, MP3 or FLAC.
    Sound,
    /// A sound container (`*.sound.ron`, Phase 40b).
    SoundContainer,
    /// A prefab (`*.ron` holding one entity).
    Prefab,
    /// A scene (`*.ron` holding `entities`).
    Scene,
    /// An image the renderer loads as a texture.
    Texture,
    /// A TrueType or OpenType font.
    Font,
    /// A sequence (`*.sequence.ron`, Phase 42).
    Sequence,
    /// A property clip (`*.propclip.ron`, Phase 42).
    PropertyClip,
    /// An animation graph (`*.animgraph.ron`).
    AnimationGraph,
    /// A synth graph (`*.synth.ron`, Phase 64).
    SynthGraph,
    /// A recorded facial performance (`*.facecap.ron`).
    FacePerformance,
    /// A behaviour graph (`*.behaviour.ron`, Phase 45).
    BehaviourTree,
    /// An environment query (`*.query.ron`, Phase 45).
    EnvironmentQuery,
    /// A sky (`*.sky.ron`, or an HDR or EXR image, Phase 50).
    Sky,
    /// A weather forecast (`*.forecast.ron`, Phase 53).
    Forecast,
    /// A gameplay effect (`*.effect.ron`, Phase 54).
    Effect,
    /// A data table (`*.table.ron`, Phase 54).
    Table,
    /// A material graph (`*.matgraph.ron`, Phase 74).
    MaterialGraph,
}

impl AssetType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Sound => "sound",
            Self::SoundContainer => "sound container",
            Self::Prefab => "prefab",
            Self::Scene => "scene",
            Self::Texture => "texture",
            Self::Font => "font",
            Self::Sequence => "sequence",
            Self::PropertyClip => "property clip",
            Self::AnimationGraph => "animation graph",
            Self::SynthGraph => "synth graph",
            Self::FacePerformance => "facial performance",
            Self::BehaviourTree => "behaviour graph",
            Self::EnvironmentQuery => "environment query",
            Self::Sky => "sky",
            Self::Forecast => "forecast",
            Self::Effect => "effect",
            Self::Table => "data table",
            Self::MaterialGraph => "material graph",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PinDef {
    pub name: String,
    pub dir: PinDir,
    pub kind: PinKind,
    /// The value of an unconnected input pin the node doesn't set.
    pub default: Option<PropertyValue>,
    /// What an asset pin loads, where its node says (Phase 38b).
    pub asset: Option<AssetType>,
}

impl PinDef {
    pub fn exec_in(name: &str) -> Self {
        Self::new(name, PinDir::In, PinKind::Exec)
    }

    pub fn exec_out(name: &str) -> Self {
        Self::new(name, PinDir::Out, PinKind::Exec)
    }

    pub fn input(name: &str, ty: TypeDesc) -> Self {
        Self::new(name, PinDir::In, PinKind::Value(ty))
    }

    pub fn output(name: &str, ty: TypeDesc) -> Self {
        Self::new(name, PinDir::Out, PinKind::Value(ty))
    }

    pub fn new(name: &str, dir: PinDir, kind: PinKind) -> Self {
        Self {
            name: name.to_owned(),
            dir,
            kind,
            default: None,
            asset: None,
        }
    }

    /// A pose pin. Unconnected pose inputs are the rest pose, which needs no literal.
    pub fn pose(name: &str, dir: PinDir) -> Self {
        Self::new(name, dir, PinKind::Pose)
    }

    #[must_use]
    pub fn with_default(mut self, value: PropertyValue) -> Self {
        self.default = Some(value);
        self
    }

    #[must_use]
    pub fn with_asset(mut self, asset: Option<AssetType>) -> Self {
        self.asset = asset;
        self
    }
}

/// How a node takes part in execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NodeKind {
    /// No execution pins; evaluated once per execution step when its outputs are used.
    Pure,
    /// Runs when an execution wire reaches it.
    Impure,
    /// Starts execution: an event, or a function's or macro's entry.
    Entry,
    /// Suspends the running event until something happens (event graphs only).
    Latent,
}

/// Flow control.
#[derive(Debug, Clone, PartialEq)]
pub enum FlowOp {
    Branch,
    /// Runs its outputs in order.
    Sequence(usize),
    ForLoop,
    ForEach,
    /// Stops with a runtime error after this many iterations.
    While {
        max_iterations: u32,
    },
    Gate,
    DoOnce,
    FlipFlop,
    /// Picks one of this many option values by index.
    Select(usize),
    SwitchInt(Vec<i32>),
    SwitchString(Vec<String>),
    SwitchEnum(Arc<EnumDesc>),
    /// [`FlowOp::ForLoop`] with a `Break` input that ends the loop after the body returns.
    ForLoopWithBreak,
    /// [`FlowOp::ForEach`] with a `Break` input.
    ForEachWithBreak,
    /// [`FlowOp::ForEach`] from the last element to the first.
    ReverseForEach,
    /// Runs its outputs one at a time, each once, in order or at random, until reset; then
    /// stops or, with `Loop`, starts over.
    MultiGate(usize),
    /// [`FlowOp::ForEach`] over every value an enum names, in declaration order.
    ForEachEnum(Arc<EnumDesc>),
    /// Passes a value or execution through, to tidy wires.
    Reroute {
        exec: bool,
    },
}

/// Suspending actions.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LatentOp {
    Delay,
    /// [`LatentOp::Delay`], except that a run reaching it while it waits starts the wait over
    /// instead of ending there.
    RetriggerableDelay,
    /// Waits until `Condition` holds, asked once per fixed tick (at once first).
    WaitUntil,
    NextTick,
    Tween,
    /// A latent engine function: the host starts it and the node waits, a tick at a time,
    /// until the host says it completed or failed (see [`NativeNode::latent`]).
    Native(String),
}

/// The host's name for the function that asks how a latent engine function is doing. It takes
/// the handle the start returned and then the node's arguments again, and returns whether it
/// is done, whether it succeeded, and the node's outputs.
pub fn latent_poll_name(native: &str) -> String {
    format!("{native}#poll")
}

/// The host's name for the function that ends a latent engine function early, for the ones
/// whose work outlives their polls (a path being walked, a montage playing). It takes the
/// handle and the arguments as the poll does. A behaviour tree calls it when it aborts a
/// running task (Phase 45a); a function without one simply stops being polled.
pub fn latent_cancel_name(native: &str) -> String {
    format!("{native}#cancel")
}

/// An engine function as a node: how it appears in the palette and whether it waits.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeNode {
    pub function: FunctionDesc,
    /// The palette category, below `Engine` (`Physics`, `Input|Gamepad`, ...).
    pub category: String,
    /// A latent node waits for the host: execution leaves by `Completed` or `Failed`. Its
    /// call answers a `u64` handle (0 is fine), whatever `function.returns` says; the host
    /// also offers [`latent_poll_name`] for it, and `function.returns` describes the outputs
    /// that poll gives when it is done.
    pub latent: bool,
    /// What each asset parameter loads, by parameter name (Phase 38b).
    pub assets: Vec<(String, AssetType)>,
}

/// Where an RPC runs (reflection v2's `RPC_*` function flags).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RpcKind {
    /// Called by the owning client, runs on the server.
    Server,
    /// Called by the server, runs on the owning client.
    Client,
    /// Called by the server, runs on every relevant client.
    Multicast,
}

impl RpcKind {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "server" => Self::Server,
            "client" => Self::Client,
            "multicast" => Self::Multicast,
            _ => return None,
        })
    }

    pub const fn function_flags(self) -> FunctionFlags {
        match self {
            Self::Server => FunctionFlags::RPC_SERVER,
            Self::Client => FunctionFlags::RPC_CLIENT,
            Self::Multicast => FunctionFlags::RPC_MULTICAST,
        }
    }

    /// The RPC kind of function flags, if they have one.
    pub fn of(flags: FunctionFlags) -> Option<Self> {
        [Self::Server, Self::Client, Self::Multicast]
            .into_iter()
            .find(|k| flags.contains(k.function_flags()))
    }
}

/// A question about networking the host answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NetQuery {
    /// Whether this machine decides the target entity's state.
    HasAuthority,
    /// Whether this machine's player controls the target entity.
    IsLocallyControlled,
    /// Whether this machine is a server.
    IsServer,
}

/// What starts an event graph's execution.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum EventOp {
    BeginPlay,
    Tick,
    FixedTick,
    EndPlay,
    /// An event a component of the entity announces through the event registry (the engine's
    /// physics events come from the component `physics`).
    Component {
        component: String,
        event: String,
    },
    InputPressed(String),
    InputReleased(String),
    /// A line was typed in the console for this gameplay command (ABI 1.51); its one output is
    /// the line's arguments.
    ConsoleCommand(String),
    /// A custom event of this graph, called with `self.call.<name>`.
    Custom(String),
    /// A new value of this replicated variable arrived (on clients).
    RepNotify(String),
    /// An animation graph is asked for this tick's pose. Its only entry point.
    Evaluate,
}

/// What a node does, for the compiler.
#[derive(Debug, Clone, PartialEq)]
pub enum NodeOp {
    Flow(FlowOp),
    Math(MathOp),
    Convert {
        from: TypeDesc,
        to: TypeDesc,
    },
    Latent(LatentOp),
    Event(EventOp),
    FunctionEntry,
    FunctionReturn,
    MacroEntry,
    MacroExit,
    /// A signal node of a synth graph: `ackee_synth` builds it, never the bytecode compiler.
    Synth,
    /// A node of a material graph: `ackee_material` compiles it to WGSL, never to bytecode.
    Material,
    GetVariable(String),
    SetVariable(String),
    GetLocal(String),
    SetLocal(String),
    /// A function or custom event of this graph.
    CallSelf(String),
    ExpandSelfMacro(String),
    /// An array of this many items (`array.Make`).
    MakeArray(usize),
    /// A struct built, taken apart or changed (`struct.*`); `fields` are the fields its
    /// field pins stand for, in pin order.
    Struct {
        op: StructOp,
        fields: Vec<String>,
    },
    /// Raises one of the component graph's declared events (`event.Emit.*`).
    Emit(String),
    /// Binds (or unbinds) the graph's custom event `handler` to the event `event` of a
    /// component (`component`, qualified, or `entity`) of the `Target` entity.
    Bind {
        bind: bool,
        component: String,
        event: String,
        handler: String,
    },
    /// A draw from the graph's random stream, the `u64` variable `stream` (`random.*`).
    Random {
        func: MathFn,
        stream: String,
    },
    /// A timer of the graph's (`timer.*`); `event` is the custom event `Set` runs.
    Timer {
        op: TimerOp,
        event: Option<String>,
    },
    /// An enum value to or from its name (`enum.*`).
    Enum {
        op: EnumOp,
        desc: Arc<EnumDesc>,
    },
    CallNative(String),
    /// A component function, on the entity given by the `Target` pin (0 for this entity).
    CallComponent {
        component: String,
        function: String,
    },
    /// A function of a function library.
    CallLibrary {
        library: String,
        function: String,
    },
    GetField {
        component: String,
        field: String,
    },
    /// A networking question: `Result` for pure queries, `Authority` / `Remote` for
    /// `HasAuthority`.
    Net(NetQuery),
    /// An RPC-flagged function or custom event: the host sends it where its kind says it
    /// runs. `component` is `None` for the graph's own.
    CallRpc {
        component: Option<String>,
        function: String,
    },
    SetField {
        component: String,
        field: String,
    },
    ExpandMacro {
        library: String,
        name: String,
    },
    /// A pose node: one host call with the node's id first (see the `animation` module).
    Anim(AnimOp),
    /// The rest pose, handle 0. It needs no host call at all.
    RestPose,
}

/// What a pose node asks of the host.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimOp {
    /// The host function: `anim.clip`, `anim.blend`, ...
    pub native: String,
    /// Arguments the node's settings decide, passed after the node's id and before the
    /// values of its pins.
    pub constants: Vec<PropertyValue>,
    /// The `State Machine` node's machine. The compiler follows the constants with an array
    /// of every state's pose and an array of every transition's condition.
    pub machine: Option<String>,
}

/// Everything the compiler and editor need to know about a node.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeDef {
    pub key: String,
    pub title: String,
    pub category: String,
    pub tooltip: Option<String>,
    pub kind: NodeKind,
    pub pins: Vec<PinDef>,
    pub op: NodeOp,
}

impl NodeDef {
    /// The first pin with this name. An input and an output may share a name (a Set node's
    /// `Value`); use [`NodeDef::pin_at`] where the direction is known.
    pub fn pin(&self, name: &str) -> Option<&PinDef> {
        self.pins.iter().find(|p| p.name == name)
    }

    /// The index of the pin with this name and direction.
    pub fn pin_index(&self, name: &str, dir: PinDir) -> Option<usize> {
        self.pins
            .iter()
            .position(|p| p.name == name && p.dir == dir)
    }

    /// A split struct output: `Pin.Field` names the field `Field` of the struct output `Pin`.
    /// Answers the struct pin's index, the field's name and its type.
    pub fn split_output<'a>(&self, name: &'a str) -> Option<(usize, &'a str, TypeDesc)> {
        let (pin, field) = name.split_once('.')?;
        let index = self.pin_index(pin, PinDir::Out)?;
        let PinKind::Value(TypeDesc::Struct(desc)) = &self.pins[index].kind else {
            return None;
        };
        let found = desc.fields.iter().find(|f| f.name == field)?;
        Some((index, field, found.ty.clone()))
    }

    /// One field of a struct input, split as `Pin.Field` (Phase 38c). Answers the struct pin's
    /// index, the field's name and its type.
    pub fn split_input<'a>(&self, name: &'a str) -> Option<(usize, &'a str, TypeDesc)> {
        let (pin, field) = name.split_once('.')?;
        let index = self.pin_index(pin, PinDir::In)?;
        let PinKind::Value(TypeDesc::Struct(desc)) = &self.pins[index].kind else {
            return None;
        };
        let found = desc.fields.iter().find(|f| f.name == field)?;
        Some((index, field, found.ty.clone()))
    }

    /// The pin with this name and direction.
    pub fn pin_at(&self, name: &str, dir: PinDir) -> Option<&PinDef> {
        self.pin_index(name, dir).map(|i| &self.pins[i])
    }

    pub fn inputs(&self) -> impl Iterator<Item = &PinDef> {
        self.pins.iter().filter(|p| p.dir == PinDir::In)
    }

    pub fn outputs(&self) -> impl Iterator<Item = &PinDef> {
        self.pins.iter().filter(|p| p.dir == PinDir::Out)
    }

    /// A one-line description of the pins, for snapshot tests and tooltips:
    /// `call.Keypad.CheckCode(exec, Target: entity, Code: string) -> (then, Result: bool)`.
    pub fn signature(&self) -> String {
        let side = |dir| {
            self.pins
                .iter()
                .filter(|p| p.dir == dir)
                .map(|p| match &p.kind {
                    PinKind::Exec => p.name.clone(),
                    kind => format!("{}: {kind}", p.name),
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        format!(
            "{}({}) -> ({})",
            self.key,
            side(PinDir::In),
            side(PinDir::Out)
        )
    }
}

/// Why a node can't be resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    /// No node has this key (in this context).
    Unknown,
    /// The key exists, but the node is wrong: bad settings, or a key that doesn't belong here.
    Invalid(String),
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => f.write_str("unknown node"),
            Self::Invalid(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ResolveError {}

fn invalid(message: impl Into<String>) -> ResolveError {
    ResolveError::Invalid(message.into())
}

/// Where a node sits: its asset and the event graph, function or macro holding it.
#[derive(Debug, Clone, Copy)]
pub struct GraphContext<'a> {
    pub asset: &'a GraphAsset,
    pub section: &'a Section,
}

impl<'a> GraphContext<'a> {
    pub fn new(asset: &'a GraphAsset, section: &'a Section) -> Self {
        Self { asset, section }
    }

    /// The function the node is in, if any.
    pub fn function(&self) -> Option<&'a Function> {
        match self.section {
            Section::Function(name) => self.asset.function(name),
            _ => None,
        }
    }

    /// The macro the node is in, if any.
    pub fn macro_def(&self) -> Option<&'a Macro> {
        match self.section {
            Section::Macro(name) => self.asset.macro_def(name),
            _ => None,
        }
    }

    pub fn in_event_graph(&self) -> bool {
        matches!(self.section, Section::EventGraph(_))
    }
}

/// A component type whose fields, functions and events graphs can use.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ComponentDesc {
    /// The qualified name: `Transform` for engine components, `module.Type` for C++, Rust
    /// and graph components.
    pub name: String,
    pub fields: Vec<FieldDesc>,
    /// Fields graphs may read but not write.
    pub read_only: Vec<String>,
    pub functions: Vec<FunctionDesc>,
    pub events: Vec<EventDesc>,
}

/// A custom event declared by an `event.Custom` node of an asset.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomEvent {
    pub name: String,
    pub params: Vec<(String, TypeExpr)>,
    /// Set for an RPC event, which the host sends where its kind says it runs.
    pub rpc: Option<RpcKind>,
    pub reliable: bool,
}

/// All nodes graphs can use in this build: the built-in nodes, plus whatever engine
/// functions, components, types and graph assets were added.
#[derive(Debug, Clone, Default)]
pub struct NodeRegistry {
    fixed: BTreeMap<String, NodeDef>,
    natives: BTreeMap<String, FunctionDesc>,
    /// Palette categories and latency of the engine functions that have them.
    native_nodes: BTreeMap<String, (String, bool)>,
    /// What engine functions' asset parameters load, by function and parameter.
    native_assets: BTreeMap<String, Vec<(String, AssetType)>>,
    components: BTreeMap<String, ComponentDesc>,
    libraries: BTreeMap<String, Vec<FunctionDesc>>,
    macro_libraries: BTreeMap<String, Vec<Macro>>,
    /// Enums and structs by qualified name.
    types: BTreeMap<String, TypeDesc>,
    /// Short names (`Mode` for `module.Mode`) to every qualified name that has them.
    type_aliases: BTreeMap<String, Vec<String>>,
    component_aliases: BTreeMap<String, Vec<String>>,
}

/// The last dot-separated segment of a qualified name.
fn short_name(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

impl NodeRegistry {
    /// A registry with the built-in nodes: flow control, math, conversions, latent actions,
    /// lifecycle, physics and input events.
    pub fn with_builtins() -> Self {
        let mut registry = Self::default();
        for def in builtins::fixed()
            .into_iter()
            .chain(math::generated())
            .chain(arrays::nodes())
            .chain(collections::nodes())
        {
            registry.add_fixed(def);
        }
        registry
    }

    fn add_fixed(&mut self, def: NodeDef) {
        let previous = self.fixed.insert(def.key.clone(), def);
        debug_assert!(previous.is_none(), "a built-in node key is used twice");
    }

    /// Engine functions (`ScriptHost::native_functions`) that are graph-callable, as
    /// `native.<name>`.
    pub fn add_natives(&mut self, functions: &[FunctionDesc]) {
        for function in functions {
            if function.flags.contains(FunctionFlags::GRAPH_CALLABLE) {
                self.natives.insert(function.name.clone(), function.clone());
            }
        }
    }

    /// Engine functions with their categories and latency, as `native.<name>`. A function
    /// that isn't graph-callable is skipped, as [`NodeRegistry::add_natives`] skips it.
    pub fn add_native_nodes(&mut self, nodes: &[NativeNode]) {
        for node in nodes {
            if node.function.flags.contains(FunctionFlags::GRAPH_CALLABLE) {
                let name = node.function.name.clone();
                self.natives.insert(name.clone(), node.function.clone());
                self.native_assets.insert(name.clone(), node.assets.clone());
                self.native_nodes
                    .insert(name, (node.category.clone(), node.latent));
            }
        }
    }

    /// The reflected engine components; fields without a setter are read-only.
    pub fn add_engine_components(&mut self, components: &EngineComponents) {
        for component in components.iter() {
            let TypeDesc::Struct(desc) = &component.ty else {
                continue;
            };
            let read_only = if component.set.is_none() {
                desc.fields.iter().map(|f| f.name.clone()).collect()
            } else {
                Vec::new()
            };
            self.add_component(ComponentDesc {
                name: component.name.to_owned(),
                fields: desc.fields.clone(),
                read_only,
                functions: Vec::new(),
                events: Vec::new(),
            });
        }
    }

    /// A component type, replacing one of the same name.
    pub fn add_component(&mut self, component: ComponentDesc) {
        let name = component.name.clone();
        if self.components.insert(name.clone(), component).is_none() && name.contains('.') {
            self.component_aliases
                .entry(short_name(&name).to_owned())
                .or_default()
                .push(name);
        }
    }

    /// An enum declared by a module (`qualified` is `module.Name`, or a plain name for engine
    /// types).
    pub fn add_enum(&mut self, qualified: &str, desc: Arc<EnumDesc>) {
        self.add_type(qualified, TypeDesc::Enum(desc));
    }

    pub fn add_struct(&mut self, qualified: &str, desc: Arc<StructDesc>) {
        self.add_type(qualified, TypeDesc::Struct(desc));
    }

    fn add_type(&mut self, qualified: &str, ty: TypeDesc) {
        if self.types.insert(qualified.to_owned(), ty).is_none() && qualified.contains('.') {
            self.type_aliases
                .entry(short_name(qualified).to_owned())
                .or_default()
                .push(qualified.to_owned());
        }
    }

    /// An enum or struct by qualified name, or by short name when only one module declares
    /// it.
    pub fn named_type(&self, name: &str) -> Option<TypeDesc> {
        if let Some(ty) = self.types.get(name) {
            return Some(ty.clone());
        }
        match self.type_aliases.get(name).map(Vec::as_slice) {
            Some([only]) => self.types.get(only).cloned(),
            _ => None,
        }
    }

    /// Resolves a type expression against the registered enums and structs.
    pub fn resolve_type(&self, ty: &TypeExpr) -> Result<TypeDesc, TypeError> {
        ty.resolve(&|name| self.named_type(name))
    }

    /// The macros of a macro library.
    pub fn library_macros(&self, library: &str) -> Option<&[Macro]> {
        self.macro_libraries.get(library).map(Vec::as_slice)
    }

    /// A component by qualified name, or by short name when only one module has it.
    pub fn component(&self, name: &str) -> Option<&ComponentDesc> {
        if let Some(component) = self.components.get(name) {
            return Some(component);
        }
        match self.component_aliases.get(name).map(Vec::as_slice) {
            Some([only]) => self.components.get(only),
            _ => None,
        }
    }

    /// A graph asset under its type name (`module.Type` for components, the library name
    /// otherwise): a component's variables, functions and custom events, a library's
    /// functions, or a macro library's macros. Variables whose types don't resolve are left
    /// out (the asset's own compile reports them).
    pub fn add_graph(&mut self, name: &str, asset: &GraphAsset) {
        let functions: Vec<FunctionDesc> = asset
            .functions
            .iter()
            .filter_map(|f| self.graph_function_desc(f))
            .chain(
                custom_events(asset)
                    .into_iter()
                    .filter_map(|e| self.custom_event_desc(&e)),
            )
            .collect();
        match asset.kind {
            GraphKind::Component => {
                let fields = asset
                    .variables
                    .iter()
                    .filter_map(|v| v.field(&|n| self.named_type(n)).ok())
                    .collect();
                let events = asset
                    .events
                    .iter()
                    .filter_map(|e| self.event_desc(e))
                    .collect();
                self.add_component(ComponentDesc {
                    name: name.to_owned(),
                    fields,
                    read_only: Vec::new(),
                    functions,
                    events,
                });
            }
            GraphKind::FunctionLibrary => {
                self.libraries.insert(name.to_owned(), functions);
            }
            GraphKind::MacroLibrary => {
                self.macro_libraries
                    .insert(name.to_owned(), asset.macros.clone());
            }
            // An animation, behaviour or state graph offers nothing to other graphs: it is an
            // asset the engine runs for an animator or an agent, not a component, library or
            // macro library. Its own
            // functions and macros still resolve inside it, through `ctx.asset`.
            GraphKind::Animation
            | GraphKind::Behaviour
            | GraphKind::Synth
            | GraphKind::Material
            | GraphKind::StateMachine => {}
            GraphKind::Types => {
                // Qualified with the module, as a C++ or Rust module's types are.
                let owner = name.split('.').next().unwrap_or(name);
                for (type_name, ty) in declared_types(asset, &|n| self.named_type(n)).0 {
                    self.add_type(&format!("{owner}.{type_name}"), ty);
                }
            }
        }
    }

    /// A declared event of a component graph, as reflection describes events; `None` when
    /// a parameter's type doesn't resolve (the asset's compile reports it).
    fn event_desc(&self, event: &crate::asset::EventDecl) -> Option<EventDesc> {
        Some(EventDesc {
            name: event.name.clone(),
            params: event
                .params
                .iter()
                .map(|p| {
                    Some(ParamDesc {
                        name: p.name.clone(),
                        ty: self.resolve_type(&p.ty).ok()?,
                    })
                })
                .collect::<Option<_>>()?,
        })
    }

    fn params(&self, params: &[Param]) -> Option<Vec<ParamDesc>> {
        params
            .iter()
            .map(|p| {
                Some(ParamDesc {
                    name: p.name.clone(),
                    ty: self.resolve_type(p.ty.value()?).ok()?,
                })
            })
            .collect()
    }

    /// A graph function as a function description. Its outputs are described as one struct
    /// named `<function>.Outputs`, so graphs see each output as a pin under its own name.
    fn graph_function_desc(&self, function: &Function) -> Option<FunctionDesc> {
        let params = self.params(&function.inputs)?;
        let outputs = self.params(&function.outputs)?;
        let returns = match outputs.as_slice() {
            [] => None,
            many => Some(TypeDesc::Struct(Arc::new(StructDesc {
                name: format!("{}.Outputs", function.name),
                size: 0,
                align: 1,
                fields: many
                    .iter()
                    .map(|p| FieldDesc::new(p.name.clone(), p.ty.clone(), 0))
                    .collect(),
            }))),
        };
        Some(FunctionDesc {
            name: function.name.clone(),
            flags: function.function_flags(),
            params,
            returns,
        })
    }

    /// A call node built straight from one of the asset's own functions. A function with a
    /// pose parameter can't be described as a [`FunctionDesc`], whose parameters are
    /// reflected types, so its pins come from the parameters themselves.
    fn graph_function_node(
        &self,
        function: &Function,
        key: String,
        op: NodeOp,
    ) -> Result<NodeDef, ResolveError> {
        let pure = function.function_flags().contains(FunctionFlags::PURE);
        let mut pins = Vec::new();
        if !pure {
            pins.push(PinDef::exec_in("exec"));
            pins.push(PinDef::exec_out("then"));
        }
        let mut group = 0u8;
        for (dir, params) in [
            (PinDir::In, &function.inputs),
            (PinDir::Out, &function.outputs),
        ] {
            for param in params {
                let kind = self.pin_kind(&param.ty, &mut group)?;
                let default = match (&kind, dir) {
                    (PinKind::Value(ty), PinDir::In) => Some(PropertyValue::default_for(ty)),
                    _ => None,
                };
                let pin = PinDef::new(&param.name, dir, kind);
                pins.push(match default {
                    Some(value) => pin.with_default(value),
                    None => pin,
                });
            }
        }
        Ok(NodeDef {
            key,
            title: function.name.clone(),
            category: "Functions".to_owned(),
            tooltip: function.tooltip.clone(),
            kind: if pure {
                NodeKind::Pure
            } else {
                NodeKind::Impure
            },
            pins,
            op,
        })
    }

    fn custom_event_desc(&self, event: &CustomEvent) -> Option<FunctionDesc> {
        let mut flags = FunctionFlags::GRAPH_CALLABLE;
        if let Some(rpc) = event.rpc {
            flags = flags | rpc.function_flags();
        }
        if event.reliable {
            flags = flags | FunctionFlags::RELIABLE;
        }
        Some(FunctionDesc {
            name: event.name.clone(),
            flags,
            params: event
                .params
                .iter()
                .map(|(name, ty)| {
                    Some(ParamDesc {
                        name: name.clone(),
                        ty: self.resolve_type(ty).ok()?,
                    })
                })
                .collect::<Option<_>>()?,
            returns: None,
        })
    }

    /// The definition of `node` where it sits.
    pub fn resolve(&self, node: &Node, ctx: &GraphContext<'_>) -> Result<NodeDef, ResolveError> {
        if let Some(def) = self
            .fixed
            .get(&node.key)
            .filter(|_| !ctx.asset.is_synth() && !ctx.asset.is_material())
        {
            return Ok(def.clone());
        }
        let (family, rest) = node.key.split_once('.').ok_or(ResolveError::Unknown)?;
        match family {
            // Pose nodes exist only where poses do.
            "anim" if ctx.asset.is_animation() => animation::node(rest, &node.settings),
            "anim" => Err(ResolveError::Unknown),
            // Signal nodes exist only in synth graphs, and only they.
            "synth" if ctx.asset.is_synth() => synth::node(rest, &node.settings),
            _ if ctx.asset.is_synth() => Err(ResolveError::Unknown),
            // Material nodes likewise: a material graph holds them and nothing else.
            "material" if ctx.asset.is_material() => material::node(rest, &node.settings),
            _ if ctx.asset.is_material() => Err(ResolveError::Unknown),
            "event" if rest == "RepNotify" => builtins::rep_notify(&node.settings, ctx),
            "event" if rest.starts_with("Emit.") => {
                dispatch::emit_node(self, &rest["Emit.".len()..], ctx)
            }
            "event" if rest.starts_with("Bind.") => {
                dispatch::bind_node(self, true, &rest["Bind.".len()..], &node.settings, ctx)
            }
            "event" if rest.starts_with("Unbind.") => {
                dispatch::bind_node(self, false, &rest["Unbind.".len()..], &node.settings, ctx)
            }
            "flow" => builtins::flow(self, rest, &node.settings),
            "array" => arrays::make(rest, &node.settings),
            "struct" => structs::struct_node(self, rest, &node.settings),
            "enum" => structs::enum_node(self, rest),
            "random" => math::random_node(rest, &node.settings, ctx),
            "timer" => timers::node(rest, &node.settings, ctx),
            "string" if rest == "Format" => math::format_node(&node.settings),
            "event" => builtins::event(self, rest, &node.settings, ctx),
            "function" => builtins::function_end(self, rest, ctx),
            "macro" => match rest {
                "Entry" | "Exit" => builtins::macro_end(self, rest, ctx),
                _ => self.library_macro(rest),
            },
            "self" => self.self_node(rest, ctx),
            "local" => self.local_node(rest, ctx),
            "native" => self.native_node(rest),
            "get" | "set" => self.field_node(family, rest),
            "call" => self.call_node(rest),
            "on" => self.component_event_node(rest),
            _ => Err(ResolveError::Unknown),
        }
    }

    /// Whether a node with this key and these settings resolves here (for
    /// [`GraphAsset::unknown_keys`]). Invalid nodes count as known.
    pub fn knows(&self, node: &Node, ctx: &GraphContext<'_>) -> bool {
        !matches!(self.resolve(node, ctx), Err(ResolveError::Unknown))
    }

    fn function_node(
        &self,
        key: String,
        title: String,
        category: &str,
        function: &FunctionDesc,
        target: bool,
        op: NodeOp,
    ) -> NodeDef {
        let pure = function.flags.contains(FunctionFlags::PURE);
        let mut pins = Vec::new();
        if !pure {
            pins.push(PinDef::exec_in("exec"));
            pins.push(PinDef::exec_out("then"));
        }
        if target {
            pins.push(target_pin());
        }
        for param in &function.params {
            pins.push(
                PinDef::input(&param.name, param.ty.clone())
                    .with_default(PropertyValue::default_for(&param.ty)),
            );
        }
        match &function.returns {
            Some(TypeDesc::Struct(outputs)) if outputs.name.ends_with(".Outputs") => {
                for field in &outputs.fields {
                    pins.push(PinDef::output(&field.name, field.ty.clone()));
                }
            }
            Some(ty) => pins.push(PinDef::output("Result", ty.clone())),
            None => {}
        }
        NodeDef {
            key,
            title,
            category: category.to_owned(),
            tooltip: None,
            kind: if pure {
                NodeKind::Pure
            } else {
                NodeKind::Impure
            },
            pins,
            op,
        }
    }

    fn native_node(&self, name: &str) -> Result<NodeDef, ResolveError> {
        let function = self.natives.get(name).ok_or(ResolveError::Unknown)?;
        let (category, latent) = match self.native_nodes.get(name) {
            Some((category, latent)) if !category.is_empty() => {
                (format!("Engine|{category}"), *latent)
            }
            Some((_, latent)) => ("Engine".to_owned(), *latent),
            None => ("Engine".to_owned(), false),
        };
        let mut def = if latent {
            Self::latent_native_node(name, &category, function)
        } else {
            self.function_node(
                format!("native.{name}"),
                name.to_owned(),
                &category,
                function,
                false,
                NodeOp::CallNative(name.to_owned()),
            )
        };
        if let Some(assets) = self.native_assets.get(name) {
            for pin in &mut def.pins {
                if pin.dir == PinDir::In {
                    pin.asset = assets
                        .iter()
                        .find(|(param, _)| *param == pin.name)
                        .map(|(_, ty)| *ty);
                }
            }
        }
        Ok(def)
    }

    /// A latent engine function: execution in, `Completed` and `Failed` out, its parameters
    /// as inputs and its outputs (the fields after the poll's `done` and `ok`) as outputs.
    fn latent_native_node(name: &str, category: &str, function: &FunctionDesc) -> NodeDef {
        let mut pins = vec![
            PinDef::exec_in("exec"),
            PinDef::exec_out("Completed"),
            PinDef::exec_out("Failed"),
        ];
        for param in &function.params {
            pins.push(
                PinDef::input(&param.name, param.ty.clone())
                    .with_default(PropertyValue::default_for(&param.ty)),
            );
        }
        match &function.returns {
            Some(TypeDesc::Struct(outputs)) if outputs.name.ends_with(".Outputs") => {
                for field in &outputs.fields {
                    pins.push(PinDef::output(&field.name, field.ty.clone()));
                }
            }
            Some(ty) => pins.push(PinDef::output("Result", ty.clone())),
            None => {}
        }
        NodeDef {
            key: format!("native.{name}"),
            title: name.to_owned(),
            category: category.to_owned(),
            tooltip: None,
            kind: NodeKind::Latent,
            pins,
            op: NodeOp::Latent(LatentOp::Native(name.to_owned())),
        }
    }

    /// `Type.member` with a possibly qualified type: the member is the last segment.
    fn split_member(rest: &str) -> Result<(&str, &str), ResolveError> {
        rest.rsplit_once('.').ok_or(ResolveError::Unknown)
    }

    fn field_node(&self, family: &str, rest: &str) -> Result<NodeDef, ResolveError> {
        let (type_name, field_name) = Self::split_member(rest)?;
        let component = self.component(type_name).ok_or(ResolveError::Unknown)?;
        let field = component
            .fields
            .iter()
            .find(|f| f.name == field_name)
            .ok_or(ResolveError::Unknown)?;
        let (component_name, field_name) = (component.name.clone(), field.name.clone());
        let category = format!("Components|{}", component.name);
        if family == "get" {
            return Ok(NodeDef {
                key: format!("get.{rest}"),
                title: format!("Get {field_name}"),
                category,
                tooltip: field.meta.tooltip.clone(),
                kind: NodeKind::Pure,
                pins: vec![target_pin(), PinDef::output("Value", field.ty.clone())],
                op: NodeOp::GetField {
                    component: component_name,
                    field: field_name,
                },
            });
        }
        if component.read_only.contains(&field.name) {
            return Err(invalid(format!(
                "`{}` of `{}` is read-only",
                field.name, component.name
            )));
        }
        Ok(NodeDef {
            key: format!("set.{rest}"),
            title: format!("Set {field_name}"),
            category,
            tooltip: field.meta.tooltip.clone(),
            kind: NodeKind::Impure,
            pins: vec![
                PinDef::exec_in("exec"),
                PinDef::exec_out("then"),
                target_pin(),
                PinDef::input("Value", field.ty.clone())
                    .with_default(PropertyValue::default_for(&field.ty)),
                PinDef::output("Value", field.ty.clone()),
            ],
            op: NodeOp::SetField {
                component: component_name,
                field: field_name,
            },
        })
    }

    fn call_node(&self, rest: &str) -> Result<NodeDef, ResolveError> {
        let (owner, function_name) = Self::split_member(rest)?;
        if let Some(functions) = self.libraries.get(owner) {
            let function = functions
                .iter()
                .find(|f| f.name == function_name)
                .ok_or(ResolveError::Unknown)?;
            return Ok(self.function_node(
                format!("call.{rest}"),
                function.name.clone(),
                &format!("Libraries|{owner}"),
                function,
                false,
                NodeOp::CallLibrary {
                    library: owner.to_owned(),
                    function: function.name.clone(),
                },
            ));
        }
        let component = self.component(owner).ok_or(ResolveError::Unknown)?;
        let function = component
            .functions
            .iter()
            .find(|f| f.name == function_name)
            .ok_or(ResolveError::Unknown)?;
        if !function.flags.contains(FunctionFlags::GRAPH_CALLABLE) {
            return Err(invalid(format!(
                "`{}` of `{}` is not graph-callable",
                function.name, component.name
            )));
        }
        let op = if RpcKind::of(function.flags).is_some() {
            NodeOp::CallRpc {
                component: Some(component.name.clone()),
                function: function.name.clone(),
            }
        } else {
            NodeOp::CallComponent {
                component: component.name.clone(),
                function: function.name.clone(),
            }
        };
        Ok(self.function_node(
            format!("call.{rest}"),
            function.name.clone(),
            &format!("Components|{}", component.name),
            function,
            true,
            op,
        ))
    }

    fn component_event_node(&self, rest: &str) -> Result<NodeDef, ResolveError> {
        let (owner, event_name) = Self::split_member(rest)?;
        let component = self.component(owner).ok_or(ResolveError::Unknown)?;
        let event = component
            .events
            .iter()
            .find(|e| e.name == event_name)
            .ok_or(ResolveError::Unknown)?;
        let mut pins = vec![PinDef::exec_out("then")];
        pins.extend(
            event
                .params
                .iter()
                .map(|p| PinDef::output(&p.name, p.ty.clone())),
        );
        Ok(NodeDef {
            key: format!("on.{rest}"),
            title: format!("On {}", event.name),
            category: format!("Events|{}", component.name),
            tooltip: None,
            kind: NodeKind::Entry,
            pins,
            op: NodeOp::Event(EventOp::Component {
                component: component.name.clone(),
                event: event.name.clone(),
            }),
        })
    }

    fn library_macro(&self, rest: &str) -> Result<NodeDef, ResolveError> {
        let (library, name) = Self::split_member(rest)?;
        let def = self
            .macro_libraries
            .get(library)
            .and_then(|macros| macros.iter().find(|m| m.name == name))
            .ok_or(ResolveError::Unknown)?;
        self.macro_node(
            format!("macro.{rest}"),
            &format!("Macros|{library}"),
            def,
            NodeOp::ExpandMacro {
                library: library.to_owned(),
                name: name.to_owned(),
            },
        )
    }

    /// A macro instance: the macro's inputs as input pins, its outputs as output pins, with
    /// each wildcard in its own group.
    fn macro_node(
        &self,
        key: String,
        category: &str,
        def: &Macro,
        op: NodeOp,
    ) -> Result<NodeDef, ResolveError> {
        let mut pins = Vec::new();
        let mut group = 0u8;
        for (dir, params) in [(PinDir::In, &def.inputs), (PinDir::Out, &def.outputs)] {
            for param in params {
                pins.push(PinDef::new(
                    &param.name,
                    dir,
                    self.pin_kind(&param.ty, &mut group)?,
                ));
            }
        }
        let kind = if pins.iter().any(|p| p.kind.is_exec()) {
            NodeKind::Impure
        } else {
            NodeKind::Pure
        };
        Ok(NodeDef {
            key,
            title: def.name.clone(),
            category: category.to_owned(),
            tooltip: def.tooltip.clone(),
            kind,
            pins,
            op,
        })
    }

    fn pin_kind(&self, ty: &PinType, group: &mut u8) -> Result<PinKind, ResolveError> {
        Ok(match ty {
            PinType::Exec => PinKind::Exec,
            PinType::Pose => PinKind::Pose,
            PinType::Wildcard => {
                let kind = PinKind::Wildcard(Wildcard::any(*group));
                *group = group.saturating_add(1);
                kind
            }
            PinType::Value(ty) => {
                PinKind::Value(self.resolve_type(ty).map_err(|e| invalid(e.to_string()))?)
            }
        })
    }

    fn self_node(&self, rest: &str, ctx: &GraphContext<'_>) -> Result<NodeDef, ResolveError> {
        let asset = ctx.asset;
        let (verb, name) = rest.split_once('.').ok_or(ResolveError::Unknown)?;
        match verb {
            "get" | "set" => {
                let variable = asset.variable(name).ok_or(ResolveError::Unknown)?;
                let ty = self
                    .resolve_type(&variable.ty)
                    .map_err(|e| invalid(e.to_string()))?;
                Ok(variable_node(
                    format!("self.{rest}"),
                    verb == "get",
                    name,
                    ty,
                    "Variables",
                    if verb == "get" {
                        NodeOp::GetVariable(name.to_owned())
                    } else {
                        NodeOp::SetVariable(name.to_owned())
                    },
                ))
            }
            "call" => {
                if let Some(function) = asset.function(name)
                    && function
                        .inputs
                        .iter()
                        .chain(&function.outputs)
                        .any(|p| p.ty.is_pose())
                {
                    return self.graph_function_node(
                        function,
                        format!("self.{rest}"),
                        NodeOp::CallSelf(name.to_owned()),
                    );
                }
                let desc = if let Some(function) = asset.function(name) {
                    self.graph_function_desc(function).ok_or_else(|| {
                        invalid(format!("a parameter type of `{name}` doesn't resolve"))
                    })?
                } else {
                    let event = custom_events(asset)
                        .into_iter()
                        .find(|e| e.name == name)
                        .ok_or(ResolveError::Unknown)?;
                    self.custom_event_desc(&event).ok_or_else(|| {
                        invalid(format!("a parameter type of `{name}` doesn't resolve"))
                    })?
                };
                let op = if RpcKind::of(desc.flags).is_some() {
                    NodeOp::CallRpc {
                        component: None,
                        function: name.to_owned(),
                    }
                } else {
                    NodeOp::CallSelf(name.to_owned())
                };
                Ok(self.function_node(
                    format!("self.{rest}"),
                    name.to_owned(),
                    "Functions",
                    &desc,
                    false,
                    op,
                ))
            }
            "macro" => {
                let def = asset.macro_def(name).ok_or(ResolveError::Unknown)?;
                if matches!(ctx.section, Section::Macro(current) if current == name) {
                    return Err(invalid(format!("macro `{name}` can't expand itself")));
                }
                self.macro_node(
                    format!("self.{rest}"),
                    "Macros",
                    def,
                    NodeOp::ExpandSelfMacro(name.to_owned()),
                )
            }
            _ => Err(ResolveError::Unknown),
        }
    }

    fn local_node(&self, rest: &str, ctx: &GraphContext<'_>) -> Result<NodeDef, ResolveError> {
        let (verb, name) = rest.split_once('.').ok_or(ResolveError::Unknown)?;
        if verb != "get" && verb != "set" {
            return Err(ResolveError::Unknown);
        }
        let function = ctx
            .function()
            .ok_or_else(|| invalid("locals exist only in functions"))?;
        let local = function
            .locals
            .iter()
            .find(|l| l.name == name)
            .ok_or(ResolveError::Unknown)?;
        let ty = self
            .resolve_type(&local.ty)
            .map_err(|e| invalid(e.to_string()))?;
        Ok(variable_node(
            format!("local.{rest}"),
            verb == "get",
            name,
            ty,
            "Locals",
            if verb == "get" {
                NodeOp::GetLocal(name.to_owned())
            } else {
                NodeOp::SetLocal(name.to_owned())
            },
        ))
    }

    /// Every node that can be placed in `ctx`, for the editor's node search: fixed nodes,
    /// one entry per parametric family with its default settings, and the nodes of the
    /// registered components, libraries and the asset itself.
    pub fn catalog(&self, ctx: &GraphContext<'_>) -> Vec<CatalogEntry> {
        let mut out: Vec<CatalogEntry> = Vec::new();
        // A synth graph holds signal nodes and nothing else.
        if ctx.asset.is_synth() {
            for entry in synth::synth_nodes() {
                let node = Node::new(crate::asset::NodeId(0), entry.key, [0.0, 0.0]);
                if let Ok(def) = self.resolve(&node, ctx) {
                    out.push(CatalogEntry {
                        key: def.key,
                        title: def.title,
                        category: def.category,
                        settings: node.settings,
                    });
                }
            }
            return out;
        }
        // And a material graph holds material nodes.
        if ctx.asset.is_material() {
            for entry in material::material_nodes() {
                let node = Node::new(crate::asset::NodeId(0), entry.key, [0.0, 0.0]);
                if let Ok(def) = self.resolve(&node, ctx) {
                    out.push(CatalogEntry {
                        key: def.key,
                        title: def.title,
                        category: def.category,
                        settings: node.settings,
                    });
                }
            }
            return out;
        }
        let animation = ctx.asset.is_animation();
        let mut push = |node: Node| {
            if let Ok(def) = self.resolve(&node, ctx) {
                // An animation graph reads parameters and produces a pose: offering nodes it
                // may not hold would only lead to an error on the next compile.
                if animation && !check::allowed_in_animation(&def) {
                    return;
                }
                out.push(CatalogEntry {
                    key: def.key,
                    title: def.title,
                    category: def.category,
                    settings: node.settings,
                });
            }
        };
        let node = |key: String| Node::new(crate::asset::NodeId(0), key, [0.0, 0.0]);
        for key in self.fixed.keys() {
            push(node(key.clone()));
        }
        for (key, settings) in builtins::parametric_defaults() {
            let mut n = node(key.to_owned());
            n.settings = settings;
            push(n);
        }
        if animation {
            push(node("event.Evaluate".to_owned()));
            for entry in animation::animation_nodes() {
                let mut n = node(entry.key.to_owned());
                n.settings = animation::default_settings(entry);
                push(n);
            }
            // One State Machine entry per machine, so placing one needs no typing.
            for machine in &ctx.asset.state_machines {
                let mut n = node("anim.StateMachine".to_owned());
                n.settings.insert(
                    "machine".into(),
                    PropertyLiteral::Text(machine.name.clone()),
                );
                push(n);
            }
        }
        for name in self.types.keys() {
            if matches!(self.types[name], TypeDesc::Enum(_)) {
                push(node(format!("flow.SwitchEnum.{name}")));
            }
        }
        for key in structs::catalog_keys(self) {
            push(node(key));
        }
        for name in self.natives.keys() {
            push(node(format!("native.{name}")));
        }
        for component in self.components.values() {
            for field in &component.fields {
                push(node(format!("get.{}.{}", component.name, field.name)));
                push(node(format!("set.{}.{}", component.name, field.name)));
            }
            for function in &component.functions {
                push(node(format!("call.{}.{}", component.name, function.name)));
            }
            for event in &component.events {
                push(node(format!("on.{}.{}", component.name, event.name)));
            }
        }
        for (library, functions) in &self.libraries {
            for function in functions {
                push(node(format!("call.{library}.{}", function.name)));
            }
        }
        for (library, macros) in &self.macro_libraries {
            for def in macros {
                push(node(format!("macro.{library}.{}", def.name)));
            }
        }
        for key in [
            "function.Entry",
            "function.Return",
            "macro.Entry",
            "macro.Exit",
        ] {
            push(node(key.to_owned()));
        }
        let asset = ctx.asset;
        for variable in &asset.variables {
            push(node(format!("self.get.{}", variable.name)));
            push(node(format!("self.set.{}", variable.name)));
            // Any `u64` variable can be a random stream.
            if variable.ty == TypeExpr::Simple(ackee_reflect::PropertyType::U64) {
                for op in ["Int", "Float", "Bool", "UnitVector", "PointInBox"] {
                    let mut n = node(format!("random.{op}"));
                    n.settings.insert(
                        "stream".into(),
                        PropertyLiteral::Text(variable.name.clone()),
                    );
                    push(n);
                }
            }
            if variable.has_flag(crate::asset::VariableFlag::Replicated) {
                let mut n = node("event.RepNotify".to_owned());
                n.settings.insert(
                    "variable".into(),
                    PropertyLiteral::Text(variable.name.clone()),
                );
                push(n);
            }
        }
        for function in &asset.functions {
            push(node(format!("self.call.{}", function.name)));
        }
        for event in custom_events(asset) {
            push(node(format!("self.call.{}", event.name)));
        }
        for def in &asset.macros {
            push(node(format!("self.macro.{}", def.name)));
        }
        for key in timers::catalog(asset) {
            push(key);
        }
        for key in dispatch::catalog(self, asset) {
            push(key);
        }
        if let Some(function) = ctx.function() {
            for local in &function.locals {
                push(node(format!("local.get.{}", local.name)));
                push(node(format!("local.set.{}", local.name)));
            }
        }
        out
    }
}

/// A node the editor can offer.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogEntry {
    pub key: String,
    pub title: String,
    /// `|`-separated path: `Math|f32`, `Components|Transform`.
    pub category: String,
    /// Settings a new node starts with.
    pub settings: BTreeMap<String, PropertyLiteral>,
}

/// The entity a component node acts on: 0 (the default) for this graph's entity.
fn target_pin() -> PinDef {
    PinDef::input("Target", TypeDesc::Entity).with_default(PropertyValue::Entity(0))
}

fn variable_node(
    key: String,
    get: bool,
    name: &str,
    ty: TypeDesc,
    category: &str,
    op: NodeOp,
) -> NodeDef {
    let (title, kind, pins) = if get {
        (
            format!("Get {name}"),
            NodeKind::Pure,
            vec![PinDef::output("Value", ty)],
        )
    } else {
        (
            format!("Set {name}"),
            NodeKind::Impure,
            vec![
                PinDef::exec_in("exec"),
                PinDef::exec_out("then"),
                PinDef::input("Value", ty.clone()).with_default(PropertyValue::default_for(&ty)),
                PinDef::output("Value", ty),
            ],
        )
    };
    NodeDef {
        key,
        title,
        category: category.to_owned(),
        tooltip: None,
        kind,
        pins,
        op,
    }
}

/// The custom events declared by `event.Custom` nodes in the asset's event graphs, in
/// order. Nodes with invalid settings are skipped (checking reports them).
pub fn custom_events(asset: &GraphAsset) -> Vec<CustomEvent> {
    asset
        .event_graphs
        .iter()
        .flat_map(|g| &g.nodes)
        .filter(|n| n.key == "event.Custom")
        .filter_map(|n| builtins::custom_event_settings(&n.settings).ok())
        .collect()
}

/// A setting converted to a type, or its default when absent.
fn setting<T>(
    settings: &BTreeMap<String, PropertyLiteral>,
    name: &str,
    ty: &TypeDesc,
    default: T,
    convert: impl FnOnce(PropertyValue) -> Option<T>,
) -> Result<T, ResolveError> {
    match settings.get(name) {
        None => Ok(default),
        Some(literal) => literal_value(Some(literal), ty)
            .and_then(convert)
            .ok_or_else(|| invalid(format!("the setting `{name}` must be {ty}"))),
    }
}

fn identifier_setting(
    settings: &BTreeMap<String, PropertyLiteral>,
    name: &str,
) -> Result<String, ResolveError> {
    let value = setting(
        settings,
        name,
        &TypeDesc::String,
        String::new(),
        |v| match v {
            PropertyValue::String(s) => Some(s),
            _ => None,
        },
    )?;
    if is_identifier(&value) {
        Ok(value)
    } else {
        Err(invalid(format!(
            "the setting `{name}` must be a name (letters, digits and `_`)"
        )))
    }
}

/// What [`declared_types`] answers: each type by name, and each declaration that failed with
/// why.
pub type DeclaredTypes = (Vec<(String, TypeDesc)>, Vec<(String, String)>);

/// The structs and enums a `Types` asset declares, described as reflection describes a
/// module's (fields laid out as C lays them out), with what went wrong for those that can't
/// be. Enums come first, so a struct can use any enum of the asset, and a struct can use the
/// structs declared before it. `named` finds every other type.
pub fn declared_types(
    asset: &GraphAsset,
    named: &dyn Fn(&str) -> Option<TypeDesc>,
) -> DeclaredTypes {
    let mut out: Vec<(String, TypeDesc)> = Vec::new();
    let mut errors = Vec::new();
    for decl in &asset.enums {
        out.push((
            decl.name.clone(),
            TypeDesc::Enum(Arc::new(EnumDesc {
                name: decl.name.clone(),
                values: decl.values.clone(),
            })),
        ));
    }
    for decl in &asset.structs {
        let mut offset = 0usize;
        let mut align = 1usize;
        let mut fields = Vec::new();
        let mut failed = false;
        for field in &decl.fields {
            let local = |n: &str| {
                out.iter()
                    .find(|(name, _)| name == n)
                    .map(|(_, ty)| ty.clone())
                    .or_else(|| named(n))
            };
            if field.ty.has_collection() {
                errors.push((
                    decl.name.clone(),
                    format!(
                        "the field `{}` is a map or set, which only a graph's locals and \
                         transient variables can be",
                        field.name
                    ),
                ));
                failed = true;
                continue;
            }
            match field.ty.resolve(&local) {
                Ok(ty) => {
                    offset = offset.next_multiple_of(ty.align());
                    align = align.max(ty.align());
                    fields.push(FieldDesc::new(field.name.clone(), ty.clone(), offset));
                    offset += ty.size();
                }
                Err(e) => {
                    errors.push((
                        decl.name.clone(),
                        format!("the field `{}`: {e}", field.name),
                    ));
                    failed = true;
                }
            }
        }
        if failed {
            continue;
        }
        out.push((
            decl.name.clone(),
            TypeDesc::Struct(Arc::new(StructDesc {
                name: decl.name.clone(),
                size: offset.next_multiple_of(align),
                align,
                fields,
            })),
        ));
    }
    (out, errors)
}
