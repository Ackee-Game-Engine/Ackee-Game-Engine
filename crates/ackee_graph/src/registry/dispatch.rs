//! Events a graph emits and binds (Phase 37f).
//!
//! `event.Emit.<name>` raises one of the events the component graph declares (its asset's
//! `events`), which C++, Rust and other graphs hear as they hear a module component's. Its
//! inputs are the event's parameters.
//!
//! `event.Bind.<Component>.<event>` binds one of the graph's custom events (the `handler`
//! setting, which must take what the event carries) to the event a component of the `Target`
//! entity raises; `event.Unbind.<Component>.<event>` ends it. `event.Bind.entity.Destroyed`
//! binds to any entity's despawn. The host calls bound handlers in the order they were bound,
//! and ends a binding when either entity goes.

use std::collections::BTreeMap;

use ackee_reflect::{EventDesc, PropertyValue, TypeDesc};

use super::{
    GraphContext, NodeDef, NodeKind, NodeOp, NodeRegistry, PinDef, PropertyLiteral, ResolveError,
    custom_events, invalid,
};
use crate::asset::{GraphAsset, Node, NodeId};

/// The made-up component whose `Destroyed` event every entity raises as it is despawned.
pub const ENTITY_COMPONENT: &str = "entity";
/// The made-up component of a server's `ClientConnected` and `ClientDisconnected`.
pub const NET_COMPONENT: &str = "net";

/// `event.Emit.<name>`: one of the asset's declared events.
pub(super) fn emit_node(
    registry: &NodeRegistry,
    name: &str,
    ctx: &GraphContext<'_>,
) -> Result<NodeDef, ResolveError> {
    let decl = ctx
        .asset
        .events
        .iter()
        .find(|e| e.name == name)
        .ok_or(ResolveError::Unknown)?;
    let mut pins = vec![PinDef::exec_in("exec"), PinDef::exec_out("then")];
    for param in &decl.params {
        let ty = registry
            .resolve_type(&param.ty)
            .map_err(|e| invalid(e.to_string()))?;
        pins.push(
            PinDef::input(&param.name, ty.clone()).with_default(PropertyValue::default_for(&ty)),
        );
    }
    Ok(NodeDef {
        key: format!("event.Emit.{name}"),
        title: format!("Emit {name}"),
        category: "Events|Emit".to_owned(),
        tooltip: None,
        kind: NodeKind::Impure,
        pins,
        op: NodeOp::Emit(name.to_owned()),
    })
}

/// The event a component (or `entity`) raises, by the names a node key uses.
fn bound_event(
    registry: &NodeRegistry,
    component: &str,
    event: &str,
) -> Result<(String, EventDesc), ResolveError> {
    if component == ENTITY_COMPONENT && event == "Destroyed" {
        return Ok((
            ENTITY_COMPONENT.to_owned(),
            EventDesc {
                name: event.to_owned(),
                params: Vec::new(),
            },
        ));
    }
    let desc = registry.component(component).ok_or(ResolveError::Unknown)?;
    let found = desc
        .events
        .iter()
        .find(|e| e.name == event)
        .ok_or(ResolveError::Unknown)?;
    Ok((desc.name.clone(), found.clone()))
}

/// `event.Bind.<Component>.<event>` and `event.Unbind.<Component>.<event>`.
pub(super) fn bind_node(
    registry: &NodeRegistry,
    bind: bool,
    rest: &str,
    settings: &BTreeMap<String, PropertyLiteral>,
    ctx: &GraphContext<'_>,
) -> Result<NodeDef, ResolveError> {
    let (component, event) = rest.rsplit_once('.').ok_or(ResolveError::Unknown)?;
    let (component, desc) = bound_event(registry, component, event)?;
    let Some(PropertyLiteral::Text(handler)) = settings.get("handler") else {
        return Err(invalid(
            "`handler` names the custom event of this graph the event calls",
        ));
    };
    let custom = custom_events(ctx.asset)
        .into_iter()
        .find(|e| &e.name == handler)
        .ok_or_else(|| invalid(format!("the graph has no custom event `{handler}`")))?;
    let takes: Option<Vec<TypeDesc>> = custom
        .params
        .iter()
        .map(|(_, ty)| registry.resolve_type(ty).ok())
        .collect();
    let carries: Vec<TypeDesc> = desc.params.iter().map(|p| p.ty.clone()).collect();
    if takes.as_ref() != Some(&carries) {
        return Err(invalid(format!(
            "`{handler}` must take what `{event}` carries: ({})",
            carries
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let verb = if bind { "Bind" } else { "Unbind" };
    Ok(NodeDef {
        key: format!("event.{verb}.{rest}"),
        title: format!("{verb} {handler} to {event}"),
        category: "Events|Bind".to_owned(),
        tooltip: None,
        kind: NodeKind::Impure,
        pins: vec![
            PinDef::exec_in("exec"),
            PinDef::exec_out("then"),
            PinDef::input("Target", TypeDesc::Entity).with_default(PropertyValue::Entity(0)),
        ],
        op: NodeOp::Bind {
            bind,
            component,
            event: event.to_owned(),
            handler: handler.clone(),
        },
    })
}

/// The emit and bind nodes the editor offers in `asset`.
pub(super) fn catalog(registry: &NodeRegistry, asset: &GraphAsset) -> Vec<Node> {
    let mut out = Vec::new();
    for event in &asset.events {
        out.push(Node::new(
            NodeId(0),
            format!("event.Emit.{}", event.name),
            [0.0, 0.0],
        ));
    }
    let handlers = custom_events(asset);
    let mut targets: Vec<(String, EventDesc)> = vec![(
        ENTITY_COMPONENT.to_owned(),
        EventDesc {
            name: "Destroyed".to_owned(),
            params: Vec::new(),
        },
    )];
    for component in registry.components.values() {
        for event in &component.events {
            targets.push((component.name.clone(), event.clone()));
        }
    }
    for (component, event) in targets {
        let carries: Vec<&TypeDesc> = event.params.iter().map(|p| &p.ty).collect();
        for handler in &handlers {
            let takes: Option<Vec<TypeDesc>> = handler
                .params
                .iter()
                .map(|(_, ty)| registry.resolve_type(ty).ok())
                .collect();
            if takes.is_some_and(|t| t.iter().collect::<Vec<_>>() == carries) {
                for verb in ["Bind", "Unbind"] {
                    let mut n = Node::new(
                        NodeId(0),
                        format!("event.{verb}.{component}.{}", event.name),
                        [0.0, 0.0],
                    );
                    n.settings.insert(
                        "handler".into(),
                        PropertyLiteral::Text(handler.name.clone()),
                    );
                    out.push(n);
                }
            }
        }
    }
    out
}
