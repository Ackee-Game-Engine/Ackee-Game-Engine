//! The graph asset file format, `*.graph.ron`.
//!
//! A [`GraphAsset`] is a gameplay component, a library of functions, or a library of
//! macros. It holds [`Variable`]s (reflection v2 properties), event graphs, functions and
//! macros; each of those holds [`Node`]s, the [`Link`]s between their pins, and
//! [`Comment`] boxes.
//!
//! Files are canonical: [`GraphAsset::to_ron`] writes nodes and comments sorted by id and
//! links sorted by their ends, one node per line, so moving or editing a node changes one
//! line of a diff. A node is a stable id, a string key and pin values; nothing about it
//! depends on the node registry, so a node whose key no build knows survives loading and
//! saving untouched (see [`GraphAsset::unknown_keys`]).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use ackee_reflect::{
    FieldDesc, FieldFlags, FieldMeta, FunctionFlags, PropertyValue, Quantization, TypeDesc,
};
use ackee_scene::format::PropertyLiteral;
use serde::{Deserialize, Serialize};

use crate::types::{PinType, TypeError, TypeExpr};

/// The format version this build reads and writes.
pub const GRAPH_VERSION: u32 = 1;

/// The file name suffix of graph assets.
pub const GRAPH_EXTENSION: &str = ".graph.ron";

/// The file name suffix of animation graphs. They are assets the engine loads for an
/// animator, not module components, so they are deliberately not `*.graph.ron`.
pub const ANIMATION_GRAPH_EXTENSION: &str = ".animgraph.ron";

/// The file name suffix of synth graphs (Phase 64): sound graphs the engine runs on the audio
/// thread, not module components.
pub const SYNTH_GRAPH_EXTENSION: &str = ".synth.ron";

/// The file name suffix of material graphs (Phase 74): surfaces, decals, light functions,
/// fog densities, post-process effects, UI draws and material functions, which
/// `ackee_material` compiles to WGSL. Not module components.
pub const MATERIAL_GRAPH_EXTENSION: &str = ".matgraph.ron";

/// Identifies a node or comment within one graph (an event graph, function or macro). Ids
/// are never reused while the graph is edited, so undo, links and breakpoints can hold them.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct NodeId(pub u32);

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// What an asset defines.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GraphKind {
    /// A gameplay component type: variables, event graphs, functions and macros.
    #[default]
    Component,
    /// Functions any graph can call, without variables or events.
    FunctionLibrary,
    /// Macros any graph can expand, and nothing else.
    MacroLibrary,
    /// An animation graph (`*.animgraph.ron`): parameters in, one pose out, evaluated once
    /// per animator per fixed tick.
    Animation,
    /// Structs and enums (Phase 37g) that the module's graphs, and every other module's code,
    /// use as they use a C++ or Rust module's; nothing else.
    Types,
    /// A behaviour graph (`*.behaviour.ron`, Phase 45): a tree of composites, decorators and
    /// tasks, and the functions its conditions and tasks call, run once per agent per fixed
    /// tick.
    Behaviour,
    /// A synth graph (`*.synth.ron`, Phase 64): signal nodes wired output to input, which
    /// `ackee_synth` runs on the audio thread. Never compiled to bytecode.
    Synth,
    /// A state graph (`*.states.ron`, Phase 87a): a machine of states, transitions on events,
    /// conditions and timers, and utility scoring, and the functions its states and
    /// transitions call, run once per entity per fixed tick.
    StateMachine,
    /// A material graph (`*.matgraph.ron`, Phase 74): value nodes wired output to input, which
    /// `ackee_material` compiles to the WGSL that fills the renderer's surface inputs. Never
    /// compiled to bytecode.
    Material,
}

impl GraphKind {
    /// The file name suffix assets of this kind are saved under.
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Animation => ANIMATION_GRAPH_EXTENSION,
            Self::Behaviour => crate::behaviour::BEHAVIOUR_GRAPH_EXTENSION,
            Self::Synth => SYNTH_GRAPH_EXTENSION,
            Self::Material => MATERIAL_GRAPH_EXTENSION,
            Self::StateMachine => crate::state_graph::STATE_GRAPH_EXTENSION,
            _ => GRAPH_EXTENSION,
        }
    }

    /// The kind a file name says it holds, by its suffix.
    pub fn of_file(name: &str) -> Option<Self> {
        if name.ends_with(ANIMATION_GRAPH_EXTENSION) {
            Some(Self::Animation)
        } else if name.ends_with(crate::behaviour::BEHAVIOUR_GRAPH_EXTENSION) {
            Some(Self::Behaviour)
        } else if name.ends_with(SYNTH_GRAPH_EXTENSION) {
            Some(Self::Synth)
        } else if name.ends_with(MATERIAL_GRAPH_EXTENSION) {
            Some(Self::Material)
        } else if name.ends_with(crate::state_graph::STATE_GRAPH_EXTENSION) {
            Some(Self::StateMachine)
        } else if name.ends_with(GRAPH_EXTENSION) {
            Some(Self::Component)
        } else {
            None
        }
    }
}

/// A graph asset.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GraphAsset {
    pub version: u32,
    pub kind: GraphKind,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<Variable>,
    /// Animation graphs only: the state machines their `State Machine` nodes drive. Left out
    /// of files that have none, so graphs written before animation graphs existed keep their
    /// canonical bytes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub state_machines: Vec<StateMachine>,
    /// Behaviour graphs only: the tree they run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tree: Option<crate::behaviour::TreeNode>,
    /// State graphs only (Phase 87a): the machine they run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<crate::state_graph::StateGraph>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub event_graphs: Vec<EventGraph>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<Function>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub macros: Vec<Macro>,
    /// Component graphs (Phase 37f): the events the component emits (`event.Emit.<name>`),
    /// which C++, Rust and other graphs hear as they hear a module component's.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<EventDecl>,
    /// Component graphs (Phase 66a, ABI 1.49): the components this one requires, added with
    /// their defaults whenever it is added to an entity without them. Named as gameplay names
    /// components: `module.Type`, a short name only one module uses (this graph module's own
    /// first), or an engine component's name.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    /// `Types` assets (Phase 37g): the structs they declare.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub structs: Vec<StructDecl>,
    /// `Types` assets (Phase 37g): the enums they declare.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub enums: Vec<EnumDecl>,
}

/// A named, typed slot: an event's parameter or a struct's field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldDecl {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: TypeExpr,
}

impl FieldDecl {
    pub fn new(name: impl Into<String>, ty: TypeExpr) -> Self {
        Self {
            name: name.into(),
            ty,
        }
    }
}

/// An event a component graph emits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventDecl {
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<FieldDecl>,
}

/// A struct a `Types` asset declares: its fields in order, laid out as C lays them out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructDecl {
    pub name: String,
    pub fields: Vec<FieldDecl>,
}

/// An enum a `Types` asset declares: its values' names and numbers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnumDecl {
    pub name: String,
    pub values: Vec<(String, i32)>,
}

/// A state machine of an animation graph: states holding a pose, and the transitions between
/// them. States and transitions keep the order they were written in, which is meaningful:
/// among transitions of equal priority, the earlier one wins.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StateMachine {
    pub name: String,
    /// The state the machine starts in.
    pub entry: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub states: Vec<State>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<Transition>,
}

impl StateMachine {
    pub fn state(&self, name: &str) -> Option<&State> {
        self.states.iter().find(|s| s.name == name)
    }
}

/// One state: a name and the function whose pose it plays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub name: String,
    /// A function of the graph that takes nothing and returns one pose.
    pub pose: String,
}

impl State {
    pub fn new(name: impl Into<String>, pose: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            pose: pose.into(),
        }
    }
}

/// A transition from one state to another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    pub from: String,
    pub to: String,
    /// A function of the graph that takes nothing and returns one bool. Empty means "never",
    /// which is only useful together with `automatic`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub condition: String,
    /// Seconds to cross-fade (or inertialize) over.
    pub duration: f32,
    /// Transitions are tried by falling priority; equal priorities keep file order.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub priority: i32,
    /// Fire when the source state's clips finish rather than (or as well as) on the
    /// condition.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automatic: bool,
    /// How the states meet: a cross-fade (the default, left out of the file) or an
    /// inertialization.
    #[serde(default, skip_serializing_if = "TransitionBlend::is_cross_fade")]
    pub blend: TransitionBlend,
}

/// How a transition gets from one state's pose to the next: `blend: cross_fade` plays both
/// for the duration and mixes them; `blend: inertialize` plays the new state at once and
/// lets the difference from the pose that was shown decay to nothing over the duration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionBlend {
    #[default]
    CrossFade,
    Inertialize,
}

impl TransitionBlend {
    pub fn is_cross_fade(&self) -> bool {
        *self == Self::CrossFade
    }

    /// What the editor and diagnostics call it.
    pub fn label(self) -> &'static str {
        match self {
            Self::CrossFade => "cross-fade",
            Self::Inertialize => "inertialize",
        }
    }
}

fn is_zero(value: &i32) -> bool {
    *value == 0
}

impl Transition {
    pub fn new(
        from: impl Into<String>,
        to: impl Into<String>,
        condition: &str,
        duration: f32,
    ) -> Self {
        Self {
            from: from.into(),
            to: to.into(),
            condition: condition.to_owned(),
            duration,
            priority: 0,
            automatic: false,
            blend: TransitionBlend::CrossFade,
        }
    }
}

/// A flag on a graph variable, matching reflection v2's [`FieldFlags`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VariableFlag {
    /// Sent from the server to clients.
    Replicated,
    /// Saved in save games even where the scene doesn't set it.
    SaveGame,
    /// Never saved, and not kept across hot reloads.
    Transient,
    /// Shown but not editable in the inspector.
    ReadOnly,
    /// Not shown in the inspector.
    Hidden,
    /// With `replicated`: to every client but the owner, who gets it only when it first learns
    /// of the entity (ABI 1.51, Phase 88c).
    SkipOwner,
    /// With `replicated`: to the owner alone.
    OwnerOnly,
    /// With `replicated`: only when a client first learns of the entity.
    InitialOnly,
}

impl VariableFlag {
    pub const fn field_flags(self) -> FieldFlags {
        match self {
            Self::Replicated => FieldFlags::REPLICATED,
            Self::SaveGame => FieldFlags::SAVE_GAME,
            Self::Transient => FieldFlags::TRANSIENT,
            Self::ReadOnly => FieldFlags::EDIT_READ_ONLY,
            Self::Hidden => FieldFlags::HIDDEN,
            Self::SkipOwner => FieldFlags::REP_SKIP_OWNER,
            Self::OwnerOnly => FieldFlags::REP_OWNER_ONLY,
            Self::InitialOnly => FieldFlags::REP_INITIAL_ONLY,
        }
    }
}

/// Replication quantization, `(min, max, bits)`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct QuantizationDesc(pub f64, pub f64, pub u32);

/// A property of a graph component, with the same types, flags and metadata as a
/// reflected property of a C++ or Rust component.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Variable {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: TypeExpr,
    /// The value new instances start with; the type's zero value when absent. Written like
    /// a scene property.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<PropertyLiteral>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<VariableFlag>,
    /// The function that runs on clients when a replicated value arrives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<(f64, f64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantization: Option<QuantizationDesc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
}

impl Variable {
    /// A variable without a default, flags or metadata.
    pub fn new(name: impl Into<String>, ty: TypeExpr) -> Self {
        Self {
            name: name.into(),
            ty,
            default: None,
            flags: Vec::new(),
            notify: None,
            range: None,
            step: None,
            quantization: None,
            tooltip: None,
            category: None,
        }
    }

    pub fn has_flag(&self, flag: VariableFlag) -> bool {
        self.flags.contains(&flag)
    }

    /// The reflection metadata of the variable.
    pub fn meta(&self) -> FieldMeta {
        let mut flags = self
            .flags
            .iter()
            .fold(FieldFlags::default(), |acc, f| acc | f.field_flags());
        if self.notify.is_some() {
            flags = flags | FieldFlags::REP_NOTIFY;
        }
        FieldMeta {
            flags,
            range: self.range,
            step: self.step,
            quantization: self
                .quantization
                .map(|QuantizationDesc(min, max, bits)| Quantization { min, max, bits }),
            tooltip: self.tooltip.clone(),
            category: self.category.clone(),
            notify: self.notify.clone(),
            label: None,
            hint: None,
        }
    }

    /// The variable as a reflected property (offset 0: the VM lays instances out).
    pub fn field(&self, named: &dyn Fn(&str) -> Option<TypeDesc>) -> Result<FieldDesc, TypeError> {
        Ok(FieldDesc {
            name: self.name.clone(),
            ty: self.ty.resolve(named)?,
            offset: 0,
            meta: self.meta(),
        })
    }

    /// The value new instances start with, for the variable's resolved type `ty`. `None`
    /// if the written default doesn't fit the type.
    pub fn default_value(&self, ty: &TypeDesc) -> Option<PropertyValue> {
        literal_value(self.default.as_ref(), ty)
    }
}

/// A literal as a value of `ty`, or the type's zero value for no literal.
pub(crate) fn literal_value(
    literal: Option<&PropertyLiteral>,
    ty: &TypeDesc,
) -> Option<PropertyValue> {
    match literal {
        None => Some(PropertyValue::default_for(ty)),
        Some(literal) => literal.to_value(ty),
    }
}

/// An input or output of a function or macro.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Param {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: PinType,
}

impl Param {
    pub fn new(name: impl Into<String>, ty: impl Into<PinType>) -> Self {
        Self {
            name: name.into(),
            ty: ty.into(),
        }
    }
}

/// A variable that lives for one call of a function.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Local {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: TypeExpr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<PropertyLiteral>,
}

/// A flag on a graph function, matching reflection v2's [`FunctionFlags`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FunctionFlag {
    /// No side effects and no execution pins.
    Pure,
    /// Called by a client, runs on the server.
    RpcServer,
    /// Called by the server, runs on the owning client.
    RpcClient,
    /// Called by the server, runs on every relevant client.
    RpcMulticast,
    /// An RPC delivered reliably and in order.
    Reliable,
}

impl FunctionFlag {
    pub const fn function_flags(self) -> FunctionFlags {
        match self {
            Self::Pure => FunctionFlags::PURE,
            Self::RpcServer => FunctionFlags::RPC_SERVER,
            Self::RpcClient => FunctionFlags::RPC_CLIENT,
            Self::RpcMulticast => FunctionFlags::RPC_MULTICAST,
            Self::Reliable => FunctionFlags::RELIABLE,
        }
    }

    pub const fn is_rpc(self) -> bool {
        matches!(self, Self::RpcServer | Self::RpcClient | Self::RpcMulticast)
    }
}

/// A node: a stable id, what it is (its registry key), where it sits, and the values of
/// pins that nothing is connected to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: NodeId,
    /// The node registry key: `flow.Branch`, `set.Transform.translation`,
    /// `call.Pickup.Collect` (see [`crate::registry`]).
    pub key: String,
    /// Position on the canvas.
    #[serde(default)]
    pub pos: [f32; 2],
    /// Values of unconnected input pins, by pin name, written like scene properties.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pins: BTreeMap<String, PropertyLiteral>,
    /// Node configuration beyond pin values: a Sequence's output count, a Switch's cases, a
    /// custom event's name and parameters.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, PropertyLiteral>,
    /// A note shown above the node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// Struct outputs the canvas shows split into a pin per field (`Value` shown as
    /// `Value.x`, `Value.y`, ...). Only how the node is drawn: a wire from `Value.x` takes the
    /// field whether or not the pin is split.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub split: BTreeSet<String>,
    /// Struct inputs split into a pin per field (Phase 38c): `Value.x` takes a wire or a value
    /// of its own, and the compiler makes the struct from the fields (a field with neither
    /// takes its type's default). A split input takes no wire or value of its own.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub split_inputs: BTreeSet<String>,
}

impl Node {
    pub fn new(id: NodeId, key: impl Into<String>, pos: [f32; 2]) -> Self {
        Self {
            id,
            key: key.into(),
            pos,
            pins: BTreeMap::new(),
            settings: BTreeMap::new(),
            comment: None,
            split: BTreeSet::new(),
            split_inputs: BTreeSet::new(),
        }
    }
}

/// One end of a link: a node and one of its pins, by name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PinRef(pub NodeId, pub String);

impl PinRef {
    pub fn new(node: NodeId, pin: impl Into<String>) -> Self {
        Self(node, pin.into())
    }

    pub const fn node(&self) -> NodeId {
        self.0
    }

    pub fn pin(&self) -> &str {
        &self.1
    }
}

/// A wire from an output pin to an input pin (execution flows the same way).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub from: PinRef,
    pub to: PinRef,
}

impl Link {
    pub fn new(from: PinRef, to: PinRef) -> Self {
        Self { from, to }
    }
}

/// A comment box drawn behind nodes. Comments share the id space of their graph's nodes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Comment {
    pub id: NodeId,
    pub pos: [f32; 2],
    pub size: [f32; 2],
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[f32; 4]>,
}

/// An event graph: event nodes and what they do.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EventGraph {
    pub name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<Node>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<Comment>,
}

/// A function: inputs, outputs, locals and a body graph that runs to completion.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Function {
    pub name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<Param>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<Param>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<FunctionFlag>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub locals: Vec<Local>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<Node>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<Comment>,
}

impl Function {
    pub fn has_flag(&self, flag: FunctionFlag) -> bool {
        self.flags.contains(&flag)
    }

    pub fn function_flags(&self) -> FunctionFlags {
        self.flags
            .iter()
            .fold(FunctionFlags::GRAPH_CALLABLE, |acc, f| {
                acc | f.function_flags()
            })
    }
}

/// A macro: a graph expanded in place where it's used, with explicit execution pins.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Macro {
    pub name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<Param>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<Param>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<Node>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<Comment>,
}

/// The nodes, links and comments of an event graph, function or macro.
pub trait GraphBody {
    fn name(&self) -> &str;
    fn nodes(&self) -> &[Node];
    fn links(&self) -> &[Link];
    fn comments(&self) -> &[Comment];
    fn nodes_mut(&mut self) -> &mut Vec<Node>;
    fn links_mut(&mut self) -> &mut Vec<Link>;
    fn comments_mut(&mut self) -> &mut Vec<Comment>;

    fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes().iter().find(|n| n.id == id)
    }

    fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes_mut().iter_mut().find(|n| n.id == id)
    }

    /// An id no node or comment of the graph uses: one past the highest, or the lowest free
    /// one when the highest is `u32::MAX`.
    fn next_id(&self) -> NodeId {
        let ids = || {
            self.nodes()
                .iter()
                .map(|n| n.id.0)
                .chain(self.comments().iter().map(|c| c.id.0))
        };
        match ids().max() {
            None => NodeId(1),
            Some(highest) if highest < u32::MAX => NodeId(highest + 1),
            Some(_) => {
                let used: std::collections::BTreeSet<u32> = ids().collect();
                NodeId((1..=u32::MAX).find(|id| !used.contains(id)).unwrap_or(0))
            }
        }
    }

    /// Links that start at `pin` of `node`.
    fn links_from<'a>(
        &'a self,
        node: NodeId,
        pin: &'a str,
    ) -> Box<dyn Iterator<Item = &'a Link> + 'a> {
        Box::new(
            self.links()
                .iter()
                .filter(move |l| l.from.0 == node && l.from.1 == pin),
        )
    }

    /// Links that end at `pin` of `node`.
    fn links_to<'a>(
        &'a self,
        node: NodeId,
        pin: &'a str,
    ) -> Box<dyn Iterator<Item = &'a Link> + 'a> {
        Box::new(
            self.links()
                .iter()
                .filter(move |l| l.to.0 == node && l.to.1 == pin),
        )
    }

    /// Removes a node, and the links to and from it. Returns the node.
    fn remove_node(&mut self, id: NodeId) -> Option<Node> {
        let index = self.nodes().iter().position(|n| n.id == id)?;
        self.links_mut().retain(|l| l.from.0 != id && l.to.0 != id);
        Some(self.nodes_mut().remove(index))
    }

    /// Sorts nodes and comments by id and links by their ends, dropping duplicate links.
    fn normalize(&mut self) {
        self.nodes_mut().sort_by_key(|n| n.id);
        self.comments_mut().sort_by_key(|c| c.id);
        let links = self.links_mut();
        links.sort();
        links.dedup();
    }
}

macro_rules! impl_graph_body {
    ($($ty:ty),*) => {
        $(
            impl GraphBody for $ty {
                fn name(&self) -> &str {
                    &self.name
                }
                fn nodes(&self) -> &[Node] {
                    &self.nodes
                }
                fn links(&self) -> &[Link] {
                    &self.links
                }
                fn comments(&self) -> &[Comment] {
                    &self.comments
                }
                fn nodes_mut(&mut self) -> &mut Vec<Node> {
                    &mut self.nodes
                }
                fn links_mut(&mut self) -> &mut Vec<Link> {
                    &mut self.links
                }
                fn comments_mut(&mut self) -> &mut Vec<Comment> {
                    &mut self.comments
                }
            }
        )*
    };
}

impl_graph_body!(EventGraph, Function, Macro);

/// Why an asset can't be read or written.
#[derive(Debug)]
pub enum GraphError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Parse {
        path: PathBuf,
        message: String,
    },
    /// Written by a newer (or broken) build.
    Version {
        path: PathBuf,
        found: u32,
    },
    Write {
        path: PathBuf,
        message: String,
    },
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "cannot read `{}`: {source}", path.display()),
            Self::Parse { path, message } => {
                write!(f, "invalid graph file `{}`: {message}", path.display())
            }
            Self::Version { path, found } => write!(
                f,
                "graph file `{}` has version {found}; this build reads version {GRAPH_VERSION}",
                path.display()
            ),
            Self::Write { path, message } => {
                write!(f, "cannot write `{}`: {message}", path.display())
            }
        }
    }
}

impl std::error::Error for GraphError {}

/// Only the version, read before the rest so a newer file is refused by version instead of
/// by whatever field it added.
/// Writes the canonical layout. Items (variables, nodes, links...) go through ron one per
/// line; the outline around them is written here so its shape never depends on nesting depth.
#[derive(Default)]
struct Writer {
    text: String,
    indent: usize,
}

impl Writer {
    fn line(&mut self, content: &str) {
        for _ in 0..self.indent {
            self.text.push_str("    ");
        }
        self.text.push_str(content);
        self.text.push('\n');
    }

    fn open(&mut self, content: &str) {
        self.line(content);
        self.indent += 1;
    }

    fn close(&mut self, content: &str) {
        self.indent -= 1;
        self.line(content);
    }

    fn value(&mut self, name: &str, value: &impl Serialize) {
        self.line(&format!("{name}: {},", inline(value)));
    }

    fn option(&mut self, name: &str, value: &Option<impl Serialize>) {
        if value.is_some() {
            self.value(name, value);
        }
    }

    fn inline_list<T: Serialize>(&mut self, name: &str, items: &[T]) {
        if !items.is_empty() {
            self.value(name, &items);
        }
    }

    fn list<T: Serialize>(&mut self, name: &str, items: &[T]) {
        if items.is_empty() {
            return;
        }
        self.open(&format!("{name}: ["));
        for item in items {
            self.line(&format!("{},", inline(item)));
        }
        self.close("],");
    }

    fn structs<T>(&mut self, name: &str, items: &[T], mut fields: impl FnMut(&mut Self, &T)) {
        if items.is_empty() {
            return;
        }
        self.open(&format!("{name}: ["));
        for item in items {
            self.open("(");
            fields(self, item);
            self.close("),");
        }
        self.close("],");
    }

    /// A behaviour tree node, one line per field, with its children indented under it.
    fn tree(&mut self, opening: &str, node: &crate::behaviour::TreeNode) {
        self.open(opening);
        self.value("id", &node.id);
        if !node.name.is_empty() {
            self.value("name", &node.name);
        }
        self.value("kind", &node.kind);
        self.inline_list("decorators", &node.decorators);
        if !node.completed.is_empty() {
            self.value("completed", &node.completed);
        }
        if !node.children.is_empty() {
            self.open("children: [");
            for child in &node.children {
                self.tree("(", child);
            }
            self.close("],");
        }
        self.close("),");
    }

    fn body(&mut self, body: &dyn GraphBody) {
        self.list("nodes", body.nodes());
        self.list("links", body.links());
        self.list("comments", body.comments());
    }
}

/// A value on one line: `(id: 3, key: "flow.Branch", pos: (320.0, 80.0))`.
fn inline(value: &impl Serialize) -> String {
    let config = ron::ser::PrettyConfig::new()
        .depth_limit(0)
        .struct_names(false)
        .new_line("\n");
    ron::ser::to_string_pretty(value, config).expect("graph assets always serialize")
}

/// A missing version reads as 0.
#[derive(Deserialize)]
struct VersionProbe {
    #[serde(default)]
    version: u32,
}

impl GraphAsset {
    pub fn new(kind: GraphKind) -> Self {
        Self {
            version: GRAPH_VERSION,
            kind,
            ..Self::default()
        }
    }

    pub fn load(path: &Path) -> Result<Self, GraphError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| GraphError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }

    /// Reads an asset (normalized, see [`GraphBody::normalize`]). `path` is for messages.
    pub fn parse(text: &str, path: &Path) -> Result<Self, GraphError> {
        let parse_error = |e: ron::error::SpannedError| GraphError::Parse {
            path: path.into(),
            message: e.to_string(),
        };
        let probe: VersionProbe = ron::from_str(text).map_err(parse_error)?;
        match probe.version {
            0 => {
                return Err(GraphError::Parse {
                    path: path.into(),
                    message: "missing `version`".into(),
                });
            }
            found if found != GRAPH_VERSION => {
                return Err(GraphError::Version {
                    path: path.into(),
                    found,
                });
            }
            _ => {}
        }
        // `tree: (...)` as `to_ron` writes a behaviour graph's tree, not `tree: Some((...))`.
        let mut asset: Self = ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
            .from_str(text)
            .map_err(parse_error)?;
        asset.normalize();
        Ok(asset)
    }

    /// The canonical text of the asset: normalized, with `\n` line ends, and one line per
    /// variable, parameter, local, node, link and comment.
    pub fn to_ron(&self) -> String {
        let mut asset = self.clone();
        asset.normalize();
        let mut w = Writer::default();
        w.open("(");
        w.value("version", &asset.version);
        w.value("kind", &asset.kind);
        w.list("variables", &asset.variables);
        w.structs("state_machines", &asset.state_machines, |w, machine| {
            w.value("name", &machine.name);
            w.value("entry", &machine.entry);
            w.list("states", &machine.states);
            w.list("transitions", &machine.transitions);
        });
        w.structs("event_graphs", &asset.event_graphs, |w, graph| {
            w.value("name", &graph.name);
            w.body(graph);
        });
        w.structs("functions", &asset.functions, |w, function| {
            w.value("name", &function.name);
            w.list("inputs", &function.inputs);
            w.list("outputs", &function.outputs);
            w.inline_list("flags", &function.flags);
            w.list("locals", &function.locals);
            w.option("tooltip", &function.tooltip);
            w.option("category", &function.category);
            w.body(function);
        });
        w.structs("macros", &asset.macros, |w, def| {
            w.value("name", &def.name);
            w.list("inputs", &def.inputs);
            w.list("outputs", &def.outputs);
            w.option("tooltip", &def.tooltip);
            w.option("category", &def.category);
            w.body(def);
        });
        w.list("events", &asset.events);
        w.inline_list("requires", &asset.requires);
        w.list("structs", &asset.structs);
        w.list("enums", &asset.enums);
        if let Some(tree) = &asset.tree {
            w.tree("tree: (", tree);
        }
        // A state graph's machine (Phase 87a): a line a state, transition and event binding.
        if let Some(machine) = &asset.machine {
            w.open("machine: (");
            w.value("entry", &machine.entry);
            w.list("states", &machine.states);
            w.list("transitions", &machine.transitions);
            w.list("events", &machine.events);
            w.option("utility", &machine.utility);
            w.close("),");
        }
        w.close(")");
        w.text
    }

    pub fn save(&self, path: &Path) -> Result<(), GraphError> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(path, self.to_ron()).map_err(|e| GraphError::Write {
            path: path.into(),
            message: e.to_string(),
        })
    }

    /// Puts the asset in canonical order: every graph's nodes, comments and links sorted,
    /// flags sorted without repeats. Variables, functions and macros keep their order.
    pub fn normalize(&mut self) {
        for variable in &mut self.variables {
            variable.flags.sort();
            variable.flags.dedup();
        }
        for function in &mut self.functions {
            function.flags.sort();
            function.flags.dedup();
        }
        self.for_each_body_mut(|body| body.normalize());
    }

    pub fn variable(&self, name: &str) -> Option<&Variable> {
        self.variables.iter().find(|v| v.name == name)
    }

    pub fn function(&self, name: &str) -> Option<&Function> {
        self.functions.iter().find(|f| f.name == name)
    }

    pub fn event_graph(&self, name: &str) -> Option<&EventGraph> {
        self.event_graphs.iter().find(|g| g.name == name)
    }

    pub fn macro_def(&self, name: &str) -> Option<&Macro> {
        self.macros.iter().find(|m| m.name == name)
    }

    pub fn state_machine(&self, name: &str) -> Option<&StateMachine> {
        self.state_machines.iter().find(|m| m.name == name)
    }

    pub fn is_animation(&self) -> bool {
        self.kind == GraphKind::Animation
    }

    pub fn is_behaviour(&self) -> bool {
        self.kind == GraphKind::Behaviour
    }

    pub fn is_synth(&self) -> bool {
        self.kind == GraphKind::Synth
    }

    pub fn is_material(&self) -> bool {
        self.kind == GraphKind::Material
    }

    pub fn is_state_machine(&self) -> bool {
        self.kind == GraphKind::StateMachine
    }

    /// Every event graph, function and macro, with the section that names it.
    pub fn bodies(&self) -> Vec<(crate::Section, &dyn GraphBody)> {
        use crate::Section;
        let mut bodies: Vec<(Section, &dyn GraphBody)> = Vec::new();
        for graph in &self.event_graphs {
            bodies.push((Section::EventGraph(graph.name.clone()), graph));
        }
        for function in &self.functions {
            bodies.push((Section::Function(function.name.clone()), function));
        }
        for def in &self.macros {
            bodies.push((Section::Macro(def.name.clone()), def));
        }
        bodies
    }

    fn for_each_body_mut(&mut self, mut f: impl FnMut(&mut dyn GraphBody)) {
        for graph in &mut self.event_graphs {
            f(graph);
        }
        for function in &mut self.functions {
            f(function);
        }
        for def in &mut self.macros {
            f(def);
        }
    }

    /// The node keys the asset uses, sorted, without repeats.
    pub fn node_keys(&self) -> Vec<&str> {
        let mut keys: Vec<&str> = self
            .bodies()
            .into_iter()
            .flat_map(|(_, body)| body.nodes().iter().map(|n| n.key.as_str()))
            .collect();
        keys.sort_unstable();
        keys.dedup();
        keys
    }
}

#[cfg(test)]
mod tests {
    use ackee_reflect::PropertyType;

    use super::*;

    fn f32_type() -> TypeExpr {
        TypeExpr::Simple(PropertyType::F32)
    }

    #[test]
    fn bodies_hand_out_ids_and_remove_nodes_with_their_links() {
        let mut graph = EventGraph {
            name: "EventGraph".into(),
            ..EventGraph::default()
        };
        assert_eq!(graph.next_id(), NodeId(1));
        graph
            .nodes
            .push(Node::new(NodeId(4), "event.BeginPlay", [0.0, 0.0]));
        graph
            .nodes
            .push(Node::new(NodeId(2), "flow.Branch", [200.0, 0.0]));
        graph.comments.push(Comment {
            id: NodeId(9),
            pos: [0.0, 0.0],
            size: [400.0, 200.0],
            text: "Start".into(),
            color: None,
        });
        assert_eq!(graph.next_id(), NodeId(10));
        graph.comments[0].id = NodeId(u32::MAX);
        assert_eq!(graph.next_id(), NodeId(1));
        graph.comments[0].id = NodeId(9);
        let link = Link::new(
            PinRef::new(NodeId(4), "then"),
            PinRef::new(NodeId(2), "exec"),
        );
        graph.links.push(link.clone());
        graph.links.push(link.clone());
        graph.normalize();
        assert_eq!(graph.nodes[0].id, NodeId(2));
        assert_eq!(graph.links.len(), 1);
        assert_eq!(graph.links_from(NodeId(4), "then").count(), 1);
        assert_eq!(graph.links_to(NodeId(2), "exec").count(), 1);
        assert_eq!(graph.links_to(NodeId(2), "Condition").count(), 0);
        assert_eq!(graph.remove_node(NodeId(2)).unwrap().key, "flow.Branch");
        assert!(graph.links.is_empty());
        assert!(graph.node(NodeId(2)).is_none());
    }

    #[test]
    fn variables_become_reflected_fields() {
        let mut health = Variable::new("health", f32_type());
        health.default = Some(PropertyLiteral::Number(100.0));
        health.flags = vec![VariableFlag::Replicated, VariableFlag::SaveGame];
        health.notify = Some("OnHealth".into());
        health.range = Some((0.0, 100.0));
        health.quantization = Some(QuantizationDesc(0.0, 100.0, 10));
        health.tooltip = Some("Hit points".into());
        let field = health.field(&|_| None).unwrap();
        assert_eq!(field.ty, TypeDesc::F32);
        assert!(
            field
                .meta
                .flags
                .contains(FieldFlags::REPLICATED | FieldFlags::REP_NOTIFY | FieldFlags::SAVE_GAME)
        );
        assert!(!field.meta.flags.contains(FieldFlags::HIDDEN));
        assert_eq!(field.meta.notify.as_deref(), Some("OnHealth"));
        assert_eq!(field.meta.quantization.unwrap().bits, 10);
        assert_eq!(field.meta.tooltip.as_deref(), Some("Hit points"));
        assert_eq!(
            health.default_value(&field.ty),
            Some(PropertyValue::F32(100.0))
        );
        assert_eq!(
            Variable::new("q", TypeExpr::Simple(PropertyType::Quat)).default_value(&TypeDesc::Quat),
            Some(PropertyValue::Quat([0.0, 0.0, 0.0, 1.0]))
        );
        health.default = Some(PropertyLiteral::Text("full".into()));
        assert_eq!(health.default_value(&TypeDesc::F32), None);
    }

    #[test]
    fn function_flags_include_graph_callable() {
        let function = Function {
            name: "Fire".into(),
            flags: vec![FunctionFlag::RpcServer, FunctionFlag::Reliable],
            ..Function::default()
        };
        let flags = function.function_flags();
        assert!(flags.contains(
            FunctionFlags::GRAPH_CALLABLE | FunctionFlags::RPC_SERVER | FunctionFlags::RELIABLE
        ));
        assert!(!flags.contains(FunctionFlags::PURE));
        assert!(function.has_flag(FunctionFlag::Reliable));
    }
}
