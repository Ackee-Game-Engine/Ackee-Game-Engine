//! Array nodes (Phase 37a): `array.<Op>`, generic over the element type through wildcard pins.
//!
//! Arrays are values, as every other pin's are: a node that changes an array answers a new one
//! (the old one is shared, not copied, until it changes), so `self.set.items` after
//! `array.Add` is how a variable grows. Nothing here reaches the host.

use std::collections::BTreeMap;

use ackee_reflect::{PropertyValue, TypeDesc};

use super::math::MathFn;
use super::{
    MathOp, NodeDef, NodeKind, NodeOp, PinDef, PinDir, PinKind, PropertyLiteral, ResolveError,
    Wildcard,
};

/// The most items an `array.Make` node takes.
pub const MAX_ITEMS: usize = 16;

fn array_pin(name: &str, dir: PinDir) -> PinDef {
    PinDef::new(
        name,
        dir,
        PinKind::Wildcard(Wildcard {
            array: true,
            ..Wildcard::any(0)
        }),
    )
}

fn item_pin(name: &str, dir: PinDir) -> PinDef {
    PinDef::new(name, dir, PinKind::Wildcard(Wildcard::any(0)))
}

fn index_pin() -> PinDef {
    PinDef::input("Index", TypeDesc::I32).with_default(PropertyValue::I32(0))
}

fn node(op: &str, title: &str, func: MathFn, pins: Vec<PinDef>) -> NodeDef {
    NodeDef {
        key: format!("array.{op}"),
        title: title.to_owned(),
        category: "Arrays".to_owned(),
        tooltip: None,
        kind: NodeKind::Pure,
        pins,
        op: NodeOp::Math(MathOp {
            func,
            ty: TypeDesc::Array(Box::new(TypeDesc::Bool)),
        }),
    }
}

/// Every array node with a fixed shape.
pub(super) fn nodes() -> Vec<NodeDef> {
    use MathFn::*;
    let array_in = || array_pin("Array", PinDir::In);
    let array_out = || array_pin("Result", PinDir::Out);
    vec![
        node(
            "Get",
            "Get",
            ArrayGet,
            vec![array_in(), index_pin(), item_pin("Item", PinDir::Out)],
        ),
        node(
            "Set",
            "Set",
            ArraySet,
            vec![
                array_in(),
                index_pin(),
                item_pin("Item", PinDir::In),
                array_out(),
            ],
        ),
        node(
            "Length",
            "Length",
            ArrayLength,
            vec![array_in(), PinDef::output("Result", TypeDesc::I32)],
        ),
        node(
            "IsEmpty",
            "Is Empty",
            ArrayIsEmpty,
            vec![array_in(), PinDef::output("Result", TypeDesc::Bool)],
        ),
        node(
            "Last",
            "Last",
            ArrayLast,
            vec![array_in(), item_pin("Item", PinDir::Out)],
        ),
        node(
            "Add",
            "Add",
            ArrayAdd,
            vec![array_in(), item_pin("Item", PinDir::In), array_out()],
        ),
        node(
            "Insert",
            "Insert",
            ArrayInsert,
            vec![
                array_in(),
                index_pin(),
                item_pin("Item", PinDir::In),
                array_out(),
            ],
        ),
        node(
            "RemoveAt",
            "Remove At",
            ArrayRemoveAt,
            vec![array_in(), index_pin(), array_out()],
        ),
        node(
            "RemoveItem",
            "Remove Item",
            ArrayRemoveItem,
            vec![array_in(), item_pin("Item", PinDir::In), array_out()],
        ),
        node("Clear", "Clear", ArrayClear, vec![array_in(), array_out()]),
        node(
            "Find",
            "Find",
            ArrayFind,
            vec![
                array_in(),
                item_pin("Item", PinDir::In),
                PinDef::output("Result", TypeDesc::I32),
            ],
        ),
        node(
            "Contains",
            "Contains",
            ArrayContains,
            vec![
                array_in(),
                item_pin("Item", PinDir::In),
                PinDef::output("Result", TypeDesc::Bool),
            ],
        ),
        node(
            "Shuffle",
            "Shuffle",
            ArrayShuffle,
            vec![
                array_in(),
                PinDef::input("Seed", TypeDesc::U64).with_default(PropertyValue::U64(0)),
                array_out(),
            ],
        ),
        node("Sort", "Sort", ArraySort, vec![array_in(), array_out()]),
    ]
}

/// `array.Make`: `items` inputs (2 by default) into one array.
pub(super) fn make(
    rest: &str,
    settings: &BTreeMap<String, PropertyLiteral>,
) -> Result<NodeDef, ResolveError> {
    if rest != "Make" {
        return Err(ResolveError::Unknown);
    }
    let items = super::builtins::count_setting(settings, "items", 2, 1)?.min(MAX_ITEMS);
    let mut pins: Vec<PinDef> = (0..items)
        .map(|i| item_pin(&format!("Item{i}"), PinDir::In))
        .collect();
    pins.push(array_pin("Result", PinDir::Out));
    Ok(NodeDef {
        key: "array.Make".to_owned(),
        title: "Make Array".to_owned(),
        category: "Arrays".to_owned(),
        tooltip: None,
        kind: NodeKind::Pure,
        pins,
        op: NodeOp::MakeArray(items),
    })
}
