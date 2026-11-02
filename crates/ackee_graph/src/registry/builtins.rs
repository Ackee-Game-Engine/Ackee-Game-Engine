//! Flow control, events, latent actions, and the ends of functions and macros.

use std::collections::{BTreeMap, BTreeSet};

use ackee_reflect::{PropertyValue, TypeDesc};
use ackee_scene::format::PropertyLiteral;

use super::{
    Accepts, CustomEvent, EventOp, FlowOp, GraphContext, LatentOp, NetQuery, NodeDef, NodeKind,
    NodeOp, NodeRegistry, Part, PinDef, PinDir, PinKind, ResolveError, RpcKind, Wildcard,
    identifier_setting, invalid, setting,
};
use crate::types::{PinType, TypeExpr};

/// The most outputs a Sequence, and options a Select, can have.
pub const MAX_BRANCHES: usize = 16;

/// A While loop's iteration cap when its `max_iterations` setting is left out.
pub const DEFAULT_MAX_ITERATIONS: u32 = 100_000;

fn def(
    key: &str,
    title: &str,
    category: &str,
    kind: NodeKind,
    pins: Vec<PinDef>,
    op: NodeOp,
) -> NodeDef {
    NodeDef {
        key: key.to_owned(),
        title: title.to_owned(),
        category: category.to_owned(),
        tooltip: None,
        kind,
        pins,
        op,
    }
}

fn f32_in(name: &str, default: f32) -> PinDef {
    PinDef::input(name, TypeDesc::F32).with_default(PropertyValue::F32(default))
}

/// The engine component whose events carry physics contacts and triggers
/// (`ackee_engine::PHYSICS_EVENTS`).
pub const PHYSICS_COMPONENT: &str = "physics";

/// The engine component whose events carry the weather's
/// (`ackee_engine::weather::WEATHER_EVENTS`).
///
/// The weather is a resource and happens to the world rather than to an entity, so there is no
/// real component to declare these on and nothing for a handler to hang off. A made-up
/// component name is what the event registry already understands, and the engine delivers the
/// event to every scripted entity whose graph handles it rather than to one entity it happened
/// to — under a bolt of lightning, everybody is.
pub const WEATHER_COMPONENT: &str = "weather";

/// Nodes whose pins never change: lifecycle and physics events, latent actions.
pub(super) fn fixed() -> Vec<NodeDef> {
    let event = |name: &str, extra: Vec<PinDef>, op: EventOp| {
        let mut pins = vec![PinDef::exec_out("then")];
        pins.extend(extra);
        def(
            &format!("event.{name}"),
            &format!("Event {name}"),
            "Events",
            NodeKind::Entry,
            pins,
            NodeOp::Event(op),
        )
    };
    let other = || vec![PinDef::output("Other", TypeDesc::Entity)];
    let physics = |name: &str| EventOp::Component {
        component: PHYSICS_COMPONENT.to_owned(),
        event: name.to_owned(),
    };
    let mut nodes = vec![
        event("BeginPlay", Vec::new(), EventOp::BeginPlay),
        event(
            "Tick",
            vec![PinDef::output("DeltaSeconds", TypeDesc::F32)],
            EventOp::Tick,
        ),
        event(
            "FixedTick",
            vec![PinDef::output("StepSeconds", TypeDesc::F32)],
            EventOp::FixedTick,
        ),
        event("EndPlay", Vec::new(), EventOp::EndPlay),
    ];
    for name in [
        "CollisionBegin",
        "CollisionEnd",
        "TriggerEnter",
        "TriggerExit",
        "JointBroken",
    ] {
        nodes.push(event(name, other(), physics(name)));
    }
    nodes.push(event(
        "ContactForce",
        vec![
            PinDef::output("Other", TypeDesc::Entity),
            PinDef::output("Magnitude", TypeDesc::F32),
            PinDef::output("Force", TypeDesc::Vec3),
        ],
        physics("ContactForce"),
    ));

    // Every entity's last event, heard by its own graphs before `EndPlay` and by bindings
    // to it after it has gone; and a server's clients coming and going.
    nodes.push(event(
        "Destroyed",
        Vec::new(),
        EventOp::Component {
            component: super::dispatch::ENTITY_COMPONENT.to_owned(),
            event: "Destroyed".to_owned(),
        },
    ));
    for name in ["ClientConnected", "ClientDisconnected"] {
        nodes.push(event(
            name,
            vec![PinDef::output("Client", TypeDesc::I32)],
            EventOp::Component {
                component: super::dispatch::NET_COMPONENT.to_owned(),
                event: name.to_owned(),
            },
        ));
    }

    // The weather's, raised once on the edge rather than every tick. `Distance` is measured
    // from the entity the handler is on, so a bolt a kilometre off is near for whoever is
    // standing under it.
    let weather = |name: &str| EventOp::Component {
        component: WEATHER_COMPONENT.to_owned(),
        event: name.to_owned(),
    };
    nodes.push(event(
        "WeatherChanged",
        Vec::new(),
        weather("WeatherChanged"),
    ));
    nodes.push(event(
        "Lightning",
        vec![
            PinDef::output("Position", TypeDesc::Vec3),
            PinDef::output("Distance", TypeDesc::F32),
        ],
        weather("Lightning"),
    ));

    let target =
        || PinDef::input("Target", TypeDesc::Entity).with_default(PropertyValue::Entity(0));
    nodes.push(def(
        "net.HasAuthority",
        "Has Authority",
        "Networking",
        NodeKind::Impure,
        vec![
            PinDef::exec_in("exec"),
            target(),
            PinDef::exec_out("Authority"),
            PinDef::exec_out("Remote"),
        ],
        NodeOp::Net(NetQuery::HasAuthority),
    ));
    nodes.push(def(
        "net.IsLocallyControlled",
        "Is Locally Controlled",
        "Networking",
        NodeKind::Pure,
        vec![target(), PinDef::output("Result", TypeDesc::Bool)],
        NodeOp::Net(NetQuery::IsLocallyControlled),
    ));
    nodes.push(def(
        "net.IsServer",
        "Is Server",
        "Networking",
        NodeKind::Pure,
        vec![PinDef::output("Result", TypeDesc::Bool)],
        NodeOp::Net(NetQuery::IsServer),
    ));

    let blend = PinKind::Wildcard(Wildcard {
        group: 0,
        array: false,
        accepts: Accepts::Blendable,
        part: Part::Whole,
    });
    nodes.push(def(
        "latent.Delay",
        "Delay",
        "Flow|Latent",
        NodeKind::Latent,
        vec![
            PinDef::exec_in("exec"),
            f32_in("Duration", 1.0),
            PinDef::exec_out("then"),
        ],
        NodeOp::Latent(LatentOp::Delay),
    ));
    nodes.push(def(
        "latent.RetriggerableDelay",
        "Retriggerable Delay",
        "Flow|Latent",
        NodeKind::Latent,
        vec![
            PinDef::exec_in("exec"),
            f32_in("Duration", 1.0),
            PinDef::exec_out("then"),
        ],
        NodeOp::Latent(LatentOp::RetriggerableDelay),
    ));
    nodes.push(def(
        "latent.WaitUntil",
        "Wait Until",
        "Flow|Latent",
        NodeKind::Latent,
        vec![
            PinDef::exec_in("exec"),
            PinDef::input("Condition", TypeDesc::Bool).with_default(PropertyValue::Bool(false)),
            PinDef::exec_out("then"),
        ],
        NodeOp::Latent(LatentOp::WaitUntil),
    ));
    nodes.push(def(
        "latent.NextTick",
        "Next Tick",
        "Flow|Latent",
        NodeKind::Latent,
        vec![PinDef::exec_in("exec"), PinDef::exec_out("then")],
        NodeOp::Latent(LatentOp::NextTick),
    ));
    nodes.push(def(
        "latent.Tween",
        "Tween",
        "Flow|Latent",
        NodeKind::Latent,
        vec![
            PinDef::exec_in("exec"),
            f32_in("Duration", 1.0),
            PinDef::new("From", PinDir::In, blend.clone()),
            PinDef::new("To", PinDir::In, blend.clone()),
            // The curve the value follows; `Alpha` stays the time's share of the duration.
            super::ease_pin(),
            PinDef::exec_out("Update"),
            PinDef::exec_out("Finished"),
            PinDef::new("Value", PinDir::Out, blend),
            PinDef::output("Alpha", TypeDesc::F32),
        ],
        NodeOp::Latent(LatentOp::Tween),
    ));
    nodes
}

/// The parametric nodes with the settings a new one starts with (for the catalog).
pub(super) fn parametric_defaults() -> Vec<(&'static str, BTreeMap<String, PropertyLiteral>)> {
    let with = |entries: &[(&str, PropertyLiteral)]| {
        entries
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect::<BTreeMap<_, _>>()
    };
    vec![
        ("flow.Branch", BTreeMap::new()),
        ("flow.Sequence", BTreeMap::new()),
        ("flow.ForLoop", BTreeMap::new()),
        ("flow.ForEach", BTreeMap::new()),
        ("flow.ForEachWithBreak", BTreeMap::new()),
        ("flow.ReverseForEach", BTreeMap::new()),
        ("flow.ForLoopWithBreak", BTreeMap::new()),
        ("flow.MultiGate", BTreeMap::new()),
        ("array.Make", BTreeMap::new()),
        ("string.Format", BTreeMap::new()),
        ("flow.While", BTreeMap::new()),
        ("flow.Gate", BTreeMap::new()),
        ("flow.DoOnce", BTreeMap::new()),
        ("flow.FlipFlop", BTreeMap::new()),
        ("flow.Select", BTreeMap::new()),
        (
            "flow.SwitchInt",
            with(&[("cases", PropertyLiteral::Vector(vec![0.0, 1.0]))]),
        ),
        (
            "flow.SwitchString",
            with(&[(
                "cases",
                PropertyLiteral::List(vec![
                    PropertyLiteral::Text("A".into()),
                    PropertyLiteral::Text("B".into()),
                ]),
            )]),
        ),
        ("flow.Reroute", BTreeMap::new()),
        (
            "event.InputPressed",
            with(&[("action", PropertyLiteral::Text("Jump".into()))]),
        ),
        (
            "event.InputReleased",
            with(&[("action", PropertyLiteral::Text("Jump".into()))]),
        ),
        (
            "event.ConsoleCommand",
            with(&[("command", PropertyLiteral::Text("give".into()))]),
        ),
        (
            "event.Custom",
            with(&[("name", PropertyLiteral::Text("CustomEvent".into()))]),
        ),
    ]
}

pub(super) fn count_setting(
    settings: &BTreeMap<String, PropertyLiteral>,
    name: &str,
    default: usize,
    min: usize,
) -> Result<usize, ResolveError> {
    let count = setting(settings, name, &TypeDesc::U32, default, |v| match v {
        PropertyValue::U32(n) => Some(n as usize),
        _ => None,
    })?;
    if (min..=MAX_BRANCHES).contains(&count) {
        Ok(count)
    } else {
        Err(invalid(format!(
            "the setting `{name}` must be {min} to {MAX_BRANCHES}"
        )))
    }
}

pub(super) fn flow(
    registry: &NodeRegistry,
    rest: &str,
    settings: &BTreeMap<String, PropertyLiteral>,
) -> Result<NodeDef, ResolveError> {
    let exec = PinDef::exec_in("exec");
    let key = format!("flow.{rest}");
    let node = |title: &str, kind: NodeKind, pins: Vec<PinDef>, op: FlowOp| {
        def(&key, title, "Flow", kind, pins, NodeOp::Flow(op))
    };
    let int = |name: &str, default: i32| {
        PinDef::input(name, TypeDesc::I32).with_default(PropertyValue::I32(default))
    };
    let flag =
        |name: &str| PinDef::input(name, TypeDesc::Bool).with_default(PropertyValue::Bool(false));
    Ok(match rest {
        "Branch" => node(
            "Branch",
            NodeKind::Impure,
            vec![
                exec,
                flag("Condition"),
                PinDef::exec_out("True"),
                PinDef::exec_out("False"),
            ],
            FlowOp::Branch,
        ),
        "Sequence" => {
            let outputs = count_setting(settings, "outputs", 2, 1)?;
            let mut pins = vec![exec];
            pins.extend((0..outputs).map(|i| PinDef::exec_out(&format!("then_{i}"))));
            node(
                "Sequence",
                NodeKind::Impure,
                pins,
                FlowOp::Sequence(outputs),
            )
        }
        "MultiGate" => {
            let outputs = count_setting(settings, "outputs", 2, 1)?;
            let mut pins = vec![
                exec,
                PinDef::exec_in("Reset"),
                flag("IsRandom"),
                flag("Loop"),
                int("StartIndex", -1),
            ];
            pins.extend((0..outputs).map(|i| PinDef::exec_out(&format!("Out_{i}"))));
            node(
                "MultiGate",
                NodeKind::Impure,
                pins,
                FlowOp::MultiGate(outputs),
            )
        }
        "ForLoop" => node(
            "For Loop",
            NodeKind::Impure,
            vec![
                exec,
                int("First", 0),
                int("Last", 0),
                PinDef::exec_out("LoopBody"),
                PinDef::output("Index", TypeDesc::I32),
                PinDef::exec_out("Completed"),
            ],
            FlowOp::ForLoop,
        ),
        "ForLoopWithBreak" => node(
            "For Loop with Break",
            NodeKind::Impure,
            vec![
                exec,
                int("First", 0),
                int("Last", 0),
                PinDef::exec_in("Break"),
                PinDef::exec_out("LoopBody"),
                PinDef::output("Index", TypeDesc::I32),
                PinDef::exec_out("Completed"),
            ],
            FlowOp::ForLoopWithBreak,
        ),
        "ForEachWithBreak" | "ReverseForEach" => {
            let breaks = rest == "ForEachWithBreak";
            let mut pins = vec![
                exec,
                PinDef::new(
                    "Array",
                    PinDir::In,
                    PinKind::Wildcard(Wildcard {
                        array: true,
                        ..Wildcard::any(0)
                    }),
                ),
            ];
            if breaks {
                pins.push(PinDef::exec_in("Break"));
            }
            pins.extend([
                PinDef::exec_out("LoopBody"),
                PinDef::new("Element", PinDir::Out, PinKind::Wildcard(Wildcard::any(0))),
                PinDef::output("Index", TypeDesc::I32),
                PinDef::exec_out("Completed"),
            ]);
            if breaks {
                node(
                    "For Each with Break",
                    NodeKind::Impure,
                    pins,
                    FlowOp::ForEachWithBreak,
                )
            } else {
                node(
                    "Reverse For Each",
                    NodeKind::Impure,
                    pins,
                    FlowOp::ReverseForEach,
                )
            }
        }
        "ForEach" => node(
            "For Each",
            NodeKind::Impure,
            vec![
                exec,
                PinDef::new(
                    "Array",
                    PinDir::In,
                    PinKind::Wildcard(Wildcard {
                        array: true,
                        ..Wildcard::any(0)
                    }),
                ),
                PinDef::exec_out("LoopBody"),
                PinDef::new("Element", PinDir::Out, PinKind::Wildcard(Wildcard::any(0))),
                PinDef::output("Index", TypeDesc::I32),
                PinDef::exec_out("Completed"),
            ],
            FlowOp::ForEach,
        ),
        "While" => {
            let max_iterations = setting(
                settings,
                "max_iterations",
                &TypeDesc::U32,
                DEFAULT_MAX_ITERATIONS,
                |v| match v {
                    PropertyValue::U32(n) if n > 0 => Some(n),
                    _ => None,
                },
            )?;
            node(
                "While",
                NodeKind::Impure,
                vec![
                    exec,
                    flag("Condition"),
                    PinDef::exec_out("LoopBody"),
                    PinDef::exec_out("Completed"),
                ],
                FlowOp::While { max_iterations },
            )
        }
        "Gate" => node(
            "Gate",
            NodeKind::Impure,
            vec![
                PinDef::exec_in("Enter"),
                PinDef::exec_in("Open"),
                PinDef::exec_in("Close"),
                PinDef::exec_in("Toggle"),
                flag("StartClosed"),
                PinDef::exec_out("Exit"),
            ],
            FlowOp::Gate,
        ),
        "DoOnce" => node(
            "Do Once",
            NodeKind::Impure,
            vec![
                exec,
                PinDef::exec_in("Reset"),
                flag("StartClosed"),
                PinDef::exec_out("Completed"),
            ],
            FlowOp::DoOnce,
        ),
        "FlipFlop" => node(
            "Flip Flop",
            NodeKind::Impure,
            vec![
                exec,
                PinDef::exec_out("A"),
                PinDef::exec_out("B"),
                PinDef::output("IsA", TypeDesc::Bool),
            ],
            FlowOp::FlipFlop,
        ),
        "Select" => {
            let options = count_setting(settings, "options", 2, 2)?;
            let mut pins = vec![int("Index", 0)];
            pins.extend((0..options).map(|i| {
                PinDef::new(
                    &format!("Option_{i}"),
                    PinDir::In,
                    PinKind::Wildcard(Wildcard::any(0)),
                )
            }));
            pins.push(PinDef::new(
                "Result",
                PinDir::Out,
                PinKind::Wildcard(Wildcard::any(0)),
            ));
            node("Select", NodeKind::Pure, pins, FlowOp::Select(options))
        }
        "SwitchInt" => {
            let cases = setting(
                settings,
                "cases",
                &TypeDesc::Array(Box::new(TypeDesc::I32)),
                Vec::new(),
                |v| match v {
                    PropertyValue::Array(items) => items
                        .into_iter()
                        .map(|i| match i {
                            PropertyValue::I32(n) => Some(n),
                            _ => None,
                        })
                        .collect(),
                    _ => None,
                },
            )?;
            let names: Vec<String> = cases.iter().map(ToString::to_string).collect();
            let pins = switch_pins(PinDef::input("Selection", TypeDesc::I32), &names)?;
            node(
                "Switch on Int",
                NodeKind::Impure,
                pins,
                FlowOp::SwitchInt(cases),
            )
        }
        "SwitchString" => {
            let cases = setting(
                settings,
                "cases",
                &TypeDesc::Array(Box::new(TypeDesc::String)),
                Vec::new(),
                |v| match v {
                    PropertyValue::Array(items) => items
                        .into_iter()
                        .map(|i| match i {
                            PropertyValue::String(s) => Some(s),
                            _ => None,
                        })
                        .collect(),
                    _ => None,
                },
            )?;
            let pins = switch_pins(PinDef::input("Selection", TypeDesc::String), &cases)?;
            node(
                "Switch on String",
                NodeKind::Impure,
                pins,
                FlowOp::SwitchString(cases),
            )
        }
        "Reroute" => {
            let is_exec = setting(settings, "exec", &TypeDesc::Bool, false, |v| match v {
                PropertyValue::Bool(b) => Some(b),
                _ => None,
            })?;
            let kind = if is_exec {
                PinKind::Exec
            } else {
                PinKind::Wildcard(Wildcard::any(0))
            };
            node(
                "Reroute",
                if is_exec {
                    NodeKind::Impure
                } else {
                    NodeKind::Pure
                },
                vec![
                    PinDef::new("In", PinDir::In, kind.clone()),
                    PinDef::new("Out", PinDir::Out, kind),
                ],
                FlowOp::Reroute { exec: is_exec },
            )
        }
        _ if rest.starts_with("ForEachEnum.") => {
            let desc = super::structs::enum_type(registry, &rest["ForEachEnum.".len()..])?;
            def(
                &key,
                &format!("For Each {}", desc.name),
                "Flow",
                NodeKind::Impure,
                vec![
                    PinDef::exec_in("exec"),
                    PinDef::exec_out("LoopBody"),
                    PinDef::output("Element", TypeDesc::Enum(desc.clone())),
                    PinDef::output("Index", TypeDesc::I32),
                    PinDef::exec_out("Completed"),
                ],
                NodeOp::Flow(FlowOp::ForEachEnum(desc)),
            )
        }
        _ => {
            let Some(enum_name) = rest.strip_prefix("SwitchEnum.") else {
                return Err(ResolveError::Unknown);
            };
            let Some(TypeDesc::Enum(desc)) = registry.named_type(enum_name) else {
                return Err(ResolveError::Unknown);
            };
            let names: Vec<String> = desc.values.iter().map(|(n, _)| n.clone()).collect();
            let pins = switch_pins(
                PinDef::input("Selection", TypeDesc::Enum(desc.clone())),
                &names,
            )?;
            def(
                &key,
                &format!("Switch on {}", desc.name),
                "Flow",
                NodeKind::Impure,
                pins,
                NodeOp::Flow(FlowOp::SwitchEnum(desc)),
            )
        }
    })
}

/// `exec` and the selection in, one execution output per case, then `Default`.
fn switch_pins(selection: PinDef, cases: &[String]) -> Result<Vec<PinDef>, ResolveError> {
    let mut seen = BTreeSet::new();
    let mut pins = vec![PinDef::exec_in("exec"), selection];
    for case in cases {
        if case.is_empty() || case == "Default" {
            return Err(invalid(format!("`{case}` can't be a case")));
        }
        if !seen.insert(case.as_str()) {
            return Err(invalid(format!("the case `{case}` is listed twice")));
        }
        pins.push(PinDef::exec_out(case));
    }
    pins.push(PinDef::exec_out("Default"));
    Ok(pins)
}

/// A custom event's `name` and `params` settings: `params` is a list of
/// `{"name": ..., "type": ...}` maps.
pub(super) fn custom_event_settings(
    settings: &BTreeMap<String, PropertyLiteral>,
) -> Result<CustomEvent, ResolveError> {
    let name = identifier_setting(settings, "name")?;
    let mut params: Vec<(String, TypeExpr)> = Vec::new();
    match settings.get("params") {
        None => {}
        Some(PropertyLiteral::List(items)) => {
            for item in items {
                let PropertyLiteral::Map(entries) = item else {
                    return Err(invalid(
                        "each of `params` must be a map with `name` and `type`",
                    ));
                };
                let param = identifier_setting(entries, "name")?;
                let ty = match entries.get("type") {
                    Some(PropertyLiteral::Text(text)) => {
                        TypeExpr::parse(text).map_err(|e| invalid(e.to_string()))?
                    }
                    _ => return Err(invalid(format!("the parameter `{param}` needs a `type`"))),
                };
                if params.iter().any(|(n, _)| *n == param) {
                    return Err(invalid(format!("two parameters are named `{param}`")));
                }
                params.push((param, ty));
            }
        }
        Some(_) => return Err(invalid("the setting `params` must be a list")),
    }
    let rpc = match settings.get("rpc") {
        None => None,
        Some(PropertyLiteral::Text(kind)) => Some(RpcKind::parse(kind).ok_or_else(|| {
            invalid("the setting `rpc` must be `server`, `client` or `multicast`")
        })?),
        Some(_) => {
            return Err(invalid(
                "the setting `rpc` must be `server`, `client` or `multicast`",
            ));
        }
    };
    let reliable = setting(settings, "reliable", &TypeDesc::Bool, false, |v| match v {
        PropertyValue::Bool(b) => Some(b),
        _ => None,
    })?;
    if reliable && rpc.is_none() {
        return Err(invalid("only RPC events are `reliable`"));
    }
    if let Some((param, _)) = params.iter().find(|(_, ty)| ty.has_collection()) {
        return Err(invalid(format!(
            "`{param}` is a map or set, which other languages calling the event can't pass"
        )));
    }
    Ok(CustomEvent {
        name,
        params,
        rpc,
        reliable,
    })
}

/// `event.RepNotify`, for the replicated variable its `variable` setting names.
pub(super) fn rep_notify(
    settings: &BTreeMap<String, PropertyLiteral>,
    ctx: &GraphContext<'_>,
) -> Result<NodeDef, ResolveError> {
    let name = identifier_setting(settings, "variable")?;
    let variable = ctx
        .asset
        .variable(&name)
        .ok_or_else(|| invalid(format!("no variable `{name}` to notify about")))?;
    if !variable.has_flag(crate::asset::VariableFlag::Replicated) {
        return Err(invalid(format!("`{name}` is not replicated")));
    }
    Ok(def(
        "event.RepNotify",
        &format!("On {name} Replicated"),
        "Events|Networking",
        NodeKind::Entry,
        vec![PinDef::exec_out("then")],
        NodeOp::Event(EventOp::RepNotify(name)),
    ))
}

pub(super) fn event(
    registry: &NodeRegistry,
    rest: &str,
    settings: &BTreeMap<String, PropertyLiteral>,
    ctx: &GraphContext<'_>,
) -> Result<NodeDef, ResolveError> {
    let key = format!("event.{rest}");
    match rest {
        // The only entry point of an animation graph, and unknown anywhere else.
        "Evaluate" if ctx.asset.is_animation() => Ok(def(
            &key,
            "Evaluate",
            "Animation",
            NodeKind::Entry,
            vec![
                PinDef::exec_out("then"),
                PinDef::output("DeltaSeconds", TypeDesc::F32),
            ],
            NodeOp::Event(EventOp::Evaluate),
        )),
        "InputPressed" | "InputReleased" => {
            let action = setting(
                settings,
                "action",
                &TypeDesc::String,
                String::new(),
                |v| match v {
                    PropertyValue::String(s) if !s.is_empty() => Some(s),
                    _ => None,
                },
            )
            .and_then(|a| {
                if a.is_empty() {
                    Err(invalid("the setting `action` must name an input action"))
                } else {
                    Ok(a)
                }
            })?;
            let (title, op) = if rest == "InputPressed" {
                (format!("{action} Pressed"), EventOp::InputPressed(action))
            } else {
                (format!("{action} Released"), EventOp::InputReleased(action))
            };
            Ok(def(
                &key,
                &title,
                "Events|Input",
                NodeKind::Entry,
                vec![PinDef::exec_out("then")],
                NodeOp::Event(op),
            ))
        }
        "ConsoleCommand" => {
            let command = setting(
                settings,
                "command",
                &TypeDesc::String,
                String::new(),
                |v| match v {
                    PropertyValue::String(s) => Some(s),
                    _ => None,
                },
            )?;
            if command.is_empty() || command.chars().any(char::is_whitespace) {
                return Err(invalid(
                    "the setting `command` must name a console command: one word",
                ));
            }
            Ok(def(
                &key,
                &format!("On Console Command ({command})"),
                "Events|Console",
                NodeKind::Entry,
                vec![
                    PinDef::exec_out("then"),
                    PinDef::output("Args", TypeDesc::String),
                ],
                NodeOp::Event(EventOp::ConsoleCommand(command)),
            ))
        }
        "Custom" => {
            let event = custom_event_settings(settings)?;
            let mut pins = vec![PinDef::exec_out("then")];
            for (name, ty) in &event.params {
                let ty = registry
                    .resolve_type(ty)
                    .map_err(|e| invalid(format!("parameter `{name}`: {e}")))?;
                pins.push(PinDef::output(name, ty));
            }
            Ok(def(
                &key,
                &event.name,
                "Events|Custom",
                NodeKind::Entry,
                pins,
                NodeOp::Event(EventOp::Custom(event.name.clone())),
            ))
        }
        _ => Err(ResolveError::Unknown),
    }
}

/// Pins for a function's or macro's parameters, each wildcard in its own group.
fn param_pins(
    registry: &NodeRegistry,
    params: &[crate::Param],
    dir: PinDir,
) -> Result<Vec<PinDef>, ResolveError> {
    let mut group = 0u8;
    params
        .iter()
        .map(|p| {
            Ok(PinDef::new(
                &p.name,
                dir,
                match &p.ty {
                    PinType::Exec => PinKind::Exec,
                    PinType::Pose => PinKind::Pose,
                    PinType::Wildcard => {
                        let kind = PinKind::Wildcard(Wildcard::any(group));
                        group = group.saturating_add(1);
                        kind
                    }
                    PinType::Value(ty) => PinKind::Value(
                        registry
                            .resolve_type(ty)
                            .map_err(|e| invalid(format!("`{}`: {e}", p.name)))?,
                    ),
                },
            ))
        })
        .collect()
}

pub(super) fn function_end(
    registry: &NodeRegistry,
    rest: &str,
    ctx: &GraphContext<'_>,
) -> Result<NodeDef, ResolveError> {
    if rest != "Entry" && rest != "Return" {
        return Err(ResolveError::Unknown);
    }
    let function = ctx
        .function()
        .ok_or_else(|| invalid(format!("`function.{rest}` belongs in a function")))?;
    Ok(if rest == "Entry" {
        let mut pins = vec![PinDef::exec_out("then")];
        pins.extend(param_pins(registry, &function.inputs, PinDir::Out)?);
        def(
            "function.Entry",
            &function.name,
            "Functions",
            NodeKind::Entry,
            pins,
            NodeOp::FunctionEntry,
        )
    } else {
        let mut pins = vec![PinDef::exec_in("exec")];
        pins.extend(
            param_pins(registry, &function.outputs, PinDir::In)?
                .into_iter()
                .map(|p| match &p.kind {
                    PinKind::Value(ty) => {
                        let default = PropertyValue::default_for(ty);
                        p.with_default(default)
                    }
                    _ => p,
                }),
        );
        def(
            "function.Return",
            "Return",
            "Functions",
            NodeKind::Impure,
            pins,
            NodeOp::FunctionReturn,
        )
    })
}

pub(super) fn macro_end(
    registry: &NodeRegistry,
    rest: &str,
    ctx: &GraphContext<'_>,
) -> Result<NodeDef, ResolveError> {
    let def_ = ctx
        .macro_def()
        .ok_or_else(|| invalid(format!("`macro.{rest}` belongs in a macro")))?;
    Ok(if rest == "Entry" {
        def(
            "macro.Entry",
            &def_.name,
            "Macros",
            NodeKind::Entry,
            param_pins(registry, &def_.inputs, PinDir::Out)?,
            NodeOp::MacroEntry,
        )
    } else {
        def(
            "macro.Exit",
            "Exit",
            "Macros",
            NodeKind::Impure,
            param_pins(registry, &def_.outputs, PinDir::In)?,
            NodeOp::MacroExit,
        )
    })
}
