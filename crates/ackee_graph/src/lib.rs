//! Visual scripting: node graphs as a third gameplay language next to C++ and Rust.
//!
//! Phase 10 builds this crate up in steps. So far:
//! - [`asset`]: the `*.graph.ron` file format. A [`GraphAsset`] is a component, function
//!   library or macro library holding [`Variable`]s (reflection v2 types and flags),
//!   [`EventGraph`]s, [`Function`]s and [`Macro`]s made of [`Node`]s with stable ids and
//!   string keys, [`Link`]s and [`Comment`]s. Files are written in a canonical order.
//! - [`types`]: [`TypeExpr`], how graph files name reflection types, resolved against the
//!   loaded modules' enums and structs.
//! - Structural validation ([`GraphAsset::validate`], [`GraphAsset::unknown_keys`]) that
//!   reports [`Diagnostic`]s pointing at a section, node and pin.
//! - [`registry`]: the [`NodeRegistry`], which resolves a node's key and settings to a
//!   [`NodeDef`] (pins, kind and [`NodeOp`]) from the built-in nodes and the engine
//!   functions, components, types and graphs added to it, lists what can be placed
//!   ([`NodeRegistry::catalog`]), and checks an asset's nodes and links
//!   ([`GraphAsset::check_nodes`]).
//! - [`mod@compile`]: the compiler, from an asset to a [`CompiledGraph`] of register bytecode
//!   ([`compile::bytecode`]) through macro expansion, typing with wildcard inference and
//!   implicit conversions, and code generation, with diagnostics at node and pin.
//! - [`vm`]: the register interpreter that runs a [`Program`] for an [`Instance`], reaching the
//!   engine through a [`Host`], with suspended events, an instruction budget and
//!   [`RuntimeError`]s that name the node.
//! - [`fuzzing`]: fuzz targets for the loader, compiler and VM, with seeds and mutations.
//!
//! Phase 20 adds animation graphs ([`GraphKind::Animation`], `*.animgraph.ron`): the same
//! files, compiler, VM and editor, with a pose pin type. A pose pin carries a handle, not a
//! pose, so running the graph builds an expression tree in the host through `anim.*` native
//! calls and the engine evaluates only what the output pose reaches. See
//! [`registry::animation_nodes`] for the pose nodes and [`vm::evaluate`] for running one.
//!
//! Phase 45 adds behaviour graphs ([`GraphKind::Behaviour`], `*.behaviour.ron`): a
//! [`behaviour::TreeNode`] of composites, decorators and tasks over the asset's functions,
//! run by a [`behaviour::TreeRunner`] once a fixed step.
//!
//! Phase 87a adds state graphs ([`GraphKind::StateMachine`], `*.states.ron`): a
//! [`state_graph::StateGraph`] of states, transitions on events, conditions and timers, and
//! utility scoring over the asset's functions, run by a [`state_graph::StateRunner`] once a
//! fixed step on the same VM and debugger as behaviour trees.
//!
//! Phase 74 adds material graphs ([`GraphKind::Material`], `*.matgraph.ron`): value nodes
//! from [`material_nodes`] wired output to input, compiled to WGSL by `ackee_material` and
//! never to bytecode.
//!
//! The crate has no UI and no `unsafe`, and builds for the web.

#![forbid(unsafe_code)]

pub mod asset;
pub mod behaviour;
pub mod compile;
pub mod diagnostic;
pub mod fuzzing;
pub mod registry;
pub mod state_graph;
pub mod types;
pub mod vm;

mod validate;

pub use ackee_scene::format::PropertyLiteral;
pub use asset::{
    ANIMATION_GRAPH_EXTENSION, Comment, EnumDecl, EventDecl, EventGraph, FieldDecl, Function,
    FunctionFlag, GRAPH_EXTENSION, GRAPH_VERSION, GraphAsset, GraphBody, GraphError, GraphKind,
    Link, Local, MATERIAL_GRAPH_EXTENSION, Macro, Node, NodeId, Param, PinRef, QuantizationDesc,
    SYNTH_GRAPH_EXTENSION, State, StateMachine, StructDecl, Transition, TransitionBlend, Variable,
    VariableFlag,
};
pub use compile::{CompileOutput, CompiledGraph, compile};
pub use diagnostic::{Diagnostic, Location, Section, Severity};
pub use registry::{
    Accepts, AnimOp, AnimPin, AnimSetting, AnimValue, AnimationNode, AssetType, CatalogEntry,
    ComponentDesc, CustomEvent, EventOp, FlowOp, GraphContext, LatentOp, MathFn, MathOp,
    NativeNode, NetQuery, NodeDef, NodeKind, NodeOp, NodeRegistry, Part, PinDef, PinDir, PinKind,
    ResolveError, RpcKind, SettingKind, SynthNode, SynthSetting, SynthSettingKind, Wildcard,
    animation_nodes, custom_events, latent_cancel_name, latent_poll_name, synth_node, synth_nodes,
};
pub use registry::{
    MaterialDomain, MaterialNode, MaterialPin, MaterialSetting, MaterialSettingKind, material_node,
    material_nodes, material_pins,
};
pub use types::{POSE, PinType, TypeError, TypeExpr, is_identifier};
pub use vm::{Host, Instance, Program, RuntimeError, Value};
