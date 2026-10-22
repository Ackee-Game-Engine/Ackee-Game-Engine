//! Map and set nodes (Phase 37g): `map.<Op>` and `set.<Op>`, generic over key and value types
//! through wildcard pins.
//!
//! A `map<K, V>` is held as an array of `{Key, Value}` entries sorted by key, and a `set<T>` as
//! an array of `{Key}` entries, so iterating one goes in key order on every machine. Like
//! arrays they are values: a node that changes one answers a new one. Maps and sets are graph
//! types only: locals and transient, unreplicated variables can be them, but parameters other
//! languages see and saved or replicated variables can't (`validate`).

use ackee_reflect::TypeDesc;

use super::math::MathFn;
use super::{Accepts, MathOp, NodeDef, NodeKind, NodeOp, Part, PinDef, PinDir, PinKind, Wildcard};

fn whole(name: &str, dir: PinDir, accepts: Accepts) -> PinDef {
    PinDef::new(
        name,
        dir,
        PinKind::Wildcard(Wildcard {
            group: 0,
            array: true,
            accepts,
            part: Part::Whole,
        }),
    )
}

fn part(name: &str, dir: PinDir, part: Part, array: bool) -> PinDef {
    PinDef::new(
        name,
        dir,
        PinKind::Wildcard(Wildcard {
            group: 0,
            array,
            accepts: Accepts::Any,
            part,
        }),
    )
}

fn node(family: &str, op: &str, func: MathFn, pins: Vec<PinDef>) -> NodeDef {
    NodeDef {
        key: format!("{family}.{op}"),
        title: format!("{} {op}", if family == "map" { "Map" } else { "Set" }),
        category: if family == "map" { "Maps" } else { "Sets" }.to_owned(),
        tooltip: None,
        kind: NodeKind::Pure,
        pins,
        op: NodeOp::Math(MathOp {
            func,
            ty: TypeDesc::Array(Box::new(TypeDesc::Bool)),
        }),
    }
}

/// Every map and set node.
pub(super) fn nodes() -> Vec<NodeDef> {
    use MathFn::*;
    use PinDir::{In, Out};
    let map_in = || whole("Map", In, Accepts::Map);
    let map_out = || whole("Result", Out, Accepts::Map);
    let key_in = || part("Key", In, Part::Key, false);
    let set_in = |name: &str| whole(name, In, Accepts::Set);
    let set_out = || whole("Result", Out, Accepts::Set);
    let length = || PinDef::output("Result", TypeDesc::I32);
    let flag = || PinDef::output("Result", TypeDesc::Bool);
    vec![
        node(
            "map",
            "Add",
            MapAdd,
            vec![
                map_in(),
                key_in(),
                part("Value", In, Part::Value, false),
                map_out(),
            ],
        ),
        node(
            "map",
            "Remove",
            MapRemove,
            vec![map_in(), key_in(), map_out()],
        ),
        node(
            "map",
            "Find",
            MapFind,
            vec![
                map_in(),
                key_in(),
                part("Value", Out, Part::Value, false),
                PinDef::output("Found", TypeDesc::Bool),
            ],
        ),
        node(
            "map",
            "Contains",
            MapContains,
            vec![map_in(), key_in(), flag()],
        ),
        node("map", "Length", MapLength, vec![map_in(), length()]),
        node(
            "map",
            "Keys",
            MapKeys,
            vec![map_in(), part("Result", Out, Part::Key, true)],
        ),
        node(
            "map",
            "Values",
            MapValues,
            vec![map_in(), part("Result", Out, Part::Value, true)],
        ),
        node("map", "Clear", MapClear, vec![map_in(), map_out()]),
        node(
            "set",
            "Add",
            SetAdd,
            vec![set_in("Set"), key_in(), set_out()],
        ),
        node(
            "set",
            "Remove",
            SetRemove,
            vec![set_in("Set"), key_in(), set_out()],
        ),
        node(
            "set",
            "Contains",
            SetContains,
            vec![set_in("Set"), key_in(), flag()],
        ),
        node("set", "Length", SetLength, vec![set_in("Set"), length()]),
        node(
            "set",
            "ToArray",
            SetToArray,
            vec![set_in("Set"), part("Result", Out, Part::Key, true)],
        ),
        node("set", "Clear", SetClear, vec![set_in("Set"), set_out()]),
        node(
            "set",
            "Union",
            SetUnion,
            vec![set_in("A"), set_in("B"), set_out()],
        ),
        node(
            "set",
            "Intersection",
            SetIntersection,
            vec![set_in("A"), set_in("B"), set_out()],
        ),
        node(
            "set",
            "Difference",
            SetDifference,
            vec![set_in("A"), set_in("B"), set_out()],
        ),
    ]
}
