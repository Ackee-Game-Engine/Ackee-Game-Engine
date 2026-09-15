//! Visual scripting: Blueprint-style graphs as a third gameplay language next to C++ and
//! Rust.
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
//!
//! The crate has no UI and no `unsafe`, and builds for the web.

#![forbid(unsafe_code)]

pub mod asset;
pub mod diagnostic;
pub mod types;

mod validate;

pub use ackee_scene::format::PropertyLiteral;
pub use asset::{
    Comment, EventGraph, Function, FunctionFlag, GRAPH_EXTENSION, GRAPH_VERSION, GraphAsset,
    GraphBody, GraphError, GraphKind, Link, Local, Macro, Node, NodeId, Param, PinRef,
    QuantizationDesc, Variable, VariableFlag,
};
pub use diagnostic::{Diagnostic, Location, Section, Severity};
pub use types::{PinType, TypeError, TypeExpr, is_identifier};
