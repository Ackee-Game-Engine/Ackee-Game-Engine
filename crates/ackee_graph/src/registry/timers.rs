//! Timer nodes (Phase 37e): `timer.Set` runs one of the graph's custom events after a time,
//! once or again and again, and answers a handle that `timer.Clear`, `timer.Pause`,
//! `timer.Unpause`, `timer.IsActive`, `timer.IsPaused` and `timer.Remaining` take.
//!
//! A graph's timers are a table in a hidden variable, [`TIMERS_VARIABLE`], that the compiler
//! adds to a graph using any timer node. It is a reflected, save-game field like any other
//! variable, so saves, hot reload and the inspector's reflection carry the timers with the
//! instance, and each holds the seconds left rather than a time on a clock that a save would
//! not carry.

use std::collections::BTreeMap;
use std::sync::Arc;

use ackee_reflect::{FieldDesc, PropertyValue, StructDesc, TypeDesc};

use super::{
    GraphContext, NodeDef, NodeKind, NodeOp, PinDef, PropertyLiteral, ResolveError, custom_events,
    invalid,
};
use crate::asset::{GraphAsset, Node, NodeId};

/// The hidden variable holding a graph's timers.
pub const TIMERS_VARIABLE: &str = "__timers";

/// What a timer node does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimerOp {
    Set,
    Clear,
    Pause,
    Unpause,
    IsActive,
    IsPaused,
    Remaining,
}

/// The type of [`TIMERS_VARIABLE`]: an array of
/// `GraphTimer { Handle: i32, Event: i32, Left: f32, Period: f32, Looping: bool, Paused: bool }`.
pub fn timer_table_type() -> TypeDesc {
    TypeDesc::Array(Box::new(TypeDesc::Struct(Arc::new(StructDesc {
        name: "GraphTimer".into(),
        size: 20,
        align: 4,
        fields: vec![
            FieldDesc::new("Handle", TypeDesc::I32, 0),
            FieldDesc::new("Event", TypeDesc::I32, 4),
            FieldDesc::new("Left", TypeDesc::F32, 8),
            FieldDesc::new("Period", TypeDesc::F32, 12),
            FieldDesc::new("Looping", TypeDesc::Bool, 16),
            FieldDesc::new("Paused", TypeDesc::Bool, 17),
        ],
    }))))
}

/// Whether any node of the asset is a timer node.
pub fn uses_timers(asset: &GraphAsset) -> bool {
    asset
        .bodies()
        .into_iter()
        .any(|(_, body)| body.nodes().iter().any(|n| n.key.starts_with("timer.")))
}

fn handle_in() -> PinDef {
    PinDef::input("Handle", TypeDesc::I32).with_default(PropertyValue::I32(0))
}

/// `timer.<Op>`.
pub(super) fn node(
    rest: &str,
    settings: &BTreeMap<String, PropertyLiteral>,
    ctx: &GraphContext<'_>,
) -> Result<NodeDef, ResolveError> {
    let exec = || [PinDef::exec_in("exec"), PinDef::exec_out("then")];
    let (op, title, kind, pins, event) = match rest {
        "Set" => {
            let Some(PropertyLiteral::Text(event)) = settings.get("event") else {
                return Err(invalid("`event` names the custom event the timer runs"));
            };
            let found = custom_events(ctx.asset)
                .into_iter()
                .find(|e| &e.name == event)
                .ok_or_else(|| invalid(format!("the graph has no custom event `{event}`")))?;
            if !found.params.is_empty() {
                return Err(invalid(format!(
                    "`{event}` takes parameters, which a timer has none to give"
                )));
            }
            let mut pins = exec().to_vec();
            pins.extend([
                PinDef::input("Time", TypeDesc::F32).with_default(PropertyValue::F32(1.0)),
                PinDef::input("Looping", TypeDesc::Bool).with_default(PropertyValue::Bool(false)),
                PinDef::output("Handle", TypeDesc::I32),
            ]);
            (
                TimerOp::Set,
                format!("Set Timer for {event}"),
                NodeKind::Impure,
                pins,
                Some(event.clone()),
            )
        }
        "Clear" | "Pause" | "Unpause" => {
            let op = match rest {
                "Clear" => TimerOp::Clear,
                "Pause" => TimerOp::Pause,
                _ => TimerOp::Unpause,
            };
            let mut pins = exec().to_vec();
            pins.push(handle_in());
            (op, format!("{rest} Timer"), NodeKind::Impure, pins, None)
        }
        "IsActive" | "IsPaused" | "Remaining" => {
            let (op, out) = match rest {
                "IsActive" => (TimerOp::IsActive, TypeDesc::Bool),
                "IsPaused" => (TimerOp::IsPaused, TypeDesc::Bool),
                _ => (TimerOp::Remaining, TypeDesc::F32),
            };
            (
                op,
                format!("Timer {rest}"),
                NodeKind::Pure,
                vec![handle_in(), PinDef::output("Result", out)],
                None,
            )
        }
        _ => return Err(ResolveError::Unknown),
    };
    Ok(NodeDef {
        key: format!("timer.{rest}"),
        title,
        category: "Flow|Timers".to_owned(),
        tooltip: None,
        kind,
        pins,
        op: NodeOp::Timer { op, event },
    })
}

/// The timer nodes the editor offers in `asset`: Set for each custom event without
/// parameters, and the rest.
pub(super) fn catalog(asset: &GraphAsset) -> Vec<Node> {
    let mut out = Vec::new();
    for event in custom_events(asset) {
        if event.params.is_empty() {
            let mut n = Node::new(NodeId(0), "timer.Set", [0.0, 0.0]);
            n.settings
                .insert("event".into(), PropertyLiteral::Text(event.name.clone()));
            out.push(n);
        }
    }
    for op in [
        "Clear",
        "Pause",
        "Unpause",
        "IsActive",
        "IsPaused",
        "Remaining",
    ] {
        out.push(Node::new(NodeId(0), format!("timer.{op}"), [0.0, 0.0]));
    }
    out
}
