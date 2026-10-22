//! Phase 38's Done-when: a designer builds the Phase 37 probe graphs without writing RON or
//! calling MCP. The bell that declares and raises an event (37f), the `Types` asset that
//! declares a struct and an enum (37g) and the chest that keeps one are built here through the
//! graph editor's own operations -- what its panels and canvas call -- and come out as the
//! files the script host's tests load (`crates/ackee_script_host/tests/probe_graphs`), compiling
//! to the same bytecode.
//!
//! The declaration operations themselves (events, structs, enums) are checked too: each
//! undoes in one step, and names and kinds are refused where the compiler would refuse them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ackee_editor_core::graph_editor::{
    GraphDocument, enum_values_text, fields_text, starting_asset, text_enum_values, text_fields,
};
use ackee_editor_core::pin_values;
use ackee_engine::ScriptHost;
use ackee_engine::ecs::World;
use ackee_engine::graph::{
    GraphAsset, GraphBody, GraphContext, GraphKind, NodeId, NodeRegistry, PinRef, PropertyLiteral,
    Section, TypeExpr, VariableFlag,
};
use ackee_engine::reflect::TypeDesc;

const BELL: &str = include_str!("../../ackee_script_host/tests/probe_graphs/Bell.graph.ron");
const SHARED: &str = include_str!("../../ackee_script_host/tests/probe_graphs/Shared.graph.ron");
const CHEST: &str = include_str!("../../ackee_script_host/tests/probe_graphs/Chest.graph.ron");

fn registry() -> NodeRegistry {
    ScriptHost::new().graph_registry(&World::new())
}

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/graph_declarations")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn event() -> Section {
    Section::EventGraph("EventGraph".into())
}

fn pin(node: NodeId, name: &str) -> PinRef {
    PinRef::new(node, name)
}

/// A new graph of a kind, as the content browser's New Graph menu makes one.
fn new_document(dir: &Path, file: &str, kind: GraphKind) -> GraphDocument {
    GraphDocument::with_asset(&dir.join(file), starting_asset(kind))
}

/// What the file says, leaving out what only places things on the canvas: node positions,
/// which pins are drawn split (a wire from `Value.kind` takes the field either way) and the
/// order wires were drawn in.
fn substance(asset: &GraphAsset) -> GraphAsset {
    let mut asset = asset.clone();
    for graph in &mut asset.event_graphs {
        for node in &mut graph.nodes {
            node.pos = [0.0, 0.0];
            node.split.clear();
        }
        graph.links.sort();
    }
    asset
}

/// The settings the palette gives a node it adds.
fn palette_settings(
    registry: &NodeRegistry,
    doc: &GraphDocument,
    key: &str,
) -> BTreeMap<String, PropertyLiteral> {
    let section = event();
    registry
        .catalog(&GraphContext::new(doc.asset(), &section))
        .into_iter()
        .find(|entry| entry.key == key)
        .unwrap_or_else(|| panic!("`{key}` is not in the palette"))
        .settings
}

fn add(registry: &NodeRegistry, doc: &mut GraphDocument, key: &str) -> NodeId {
    let settings = palette_settings(registry, doc, key);
    doc.add_node(&event(), key, [0.0, 0.0], settings)
        .unwrap_or_else(|e| panic!("`{key}`: {e}"))
}

fn assert_same_program(made: &GraphAsset, written: &GraphAsset, registry: &NodeRegistry) {
    let made = made.compile(registry);
    let written = written.compile(registry);
    let made = made
        .graph
        .unwrap_or_else(|| panic!("{:?}", made.diagnostics));
    let written = written
        .graph
        .unwrap_or_else(|| panic!("{:?}", written.diagnostics));
    assert_eq!(made, written);
}

#[test]
fn the_bell_that_declares_and_raises_an_event_is_built_in_the_editor() {
    let registry = registry();
    let dir = scratch("bell");
    let mut doc = new_document(&dir, "Bell.graph.ron", GraphKind::Component);
    let e = event();

    // The Events card: a new event, renamed, and its parameters typed as a signature is.
    doc.add_event("NewEvent").unwrap();
    doc.rename_event("NewEvent", "Rang").unwrap();
    doc.set_event_params("Rang", text_fields("count: i32").unwrap())
        .unwrap();

    // A custom event from the palette, named and given its parameters in the details panel.
    let ring = add(&registry, &mut doc, "event.Custom");
    doc.set_custom_event(&e, ring, "Ring", &text_fields("count: i32").unwrap())
        .unwrap();
    // The Events card's Emit button.
    let emit = doc
        .add_node(&e, "event.Emit.Rang", [0.0, 0.0], BTreeMap::new())
        .unwrap();
    let destroyed = add(&registry, &mut doc, "event.Destroyed");
    let global = add(&registry, &mut doc, "native.set_global");
    // The typed pin editors: text for a string, a number field for an f64.
    doc.set_pin_value(
        &e,
        global,
        "name",
        Some(PropertyLiteral::Text("bell_down".into())),
    )
    .unwrap();
    let one = pin_values::typed_number(1.0, &TypeDesc::F64, None).unwrap();
    doc.set_pin_value(&e, global, "value", Some(one)).unwrap();
    doc.connect(&registry, &e, pin(ring, "then"), pin(emit, "exec"))
        .unwrap();
    doc.connect(&registry, &e, pin(ring, "count"), pin(emit, "count"))
        .unwrap();
    doc.connect(&registry, &e, pin(destroyed, "then"), pin(global, "exec"))
        .unwrap();

    let probe = GraphAsset::parse(BELL, Path::new("Bell.graph.ron")).unwrap();
    assert_eq!(substance(doc.asset()), substance(&probe));
    assert_same_program(doc.asset(), &probe, &registry);
    // Saved, it reads back as the same graph.
    doc.save().unwrap();
    let saved = GraphAsset::load(doc.path()).unwrap();
    assert_eq!(substance(&saved), substance(&probe));
}

#[test]
fn the_types_asset_and_the_chest_that_keeps_its_struct_are_built_in_the_editor() {
    let mut registry = registry();
    let dir = scratch("types");

    // A Types asset from the New Graph menu; the Enums and Structs cards.
    let mut types = new_document(&dir, "Shared.graph.ron", GraphKind::Types);
    types.add_enum("NewEnum").unwrap();
    types.rename_type("NewEnum", "Rarity").unwrap();
    types
        .set_enum_values("Rarity", text_enum_values("Common, Rare = 5").unwrap())
        .unwrap();
    types.add_struct("Loot").unwrap();
    types
        .set_struct_fields("Loot", text_fields("count: i32, kind: Rarity").unwrap())
        .unwrap();
    let probe_types = GraphAsset::parse(SHARED, Path::new("Shared.graph.ron")).unwrap();
    assert_eq!(substance(types.asset()), substance(&probe_types));
    assert!(types.compile(&registry).is_empty());
    // The fields read back as the cards show them.
    assert_eq!(
        fields_text(&types.asset().structs[0].fields),
        "count: i32, kind: Rarity"
    );
    assert_eq!(
        enum_values_text(&types.asset().enums[0].values),
        "Common = 0, Rare = 5"
    );

    // The module's types, as the script host describes them. The host registers them under
    // the module's name too (`graphs.Loot`), so its palette offers `struct.Make.graphs.Loot`,
    // which resolves to the same node; registered by their own names here, the palette's keys
    // are the probe's.
    let (declared, errors) =
        ackee_engine::graph::registry::declared_types(types.asset(), &|n| registry.named_type(n));
    assert!(errors.is_empty(), "{errors:?}");
    for (name, ty) in declared {
        match ty {
            TypeDesc::Struct(desc) => registry.add_struct(&name, desc),
            TypeDesc::Enum(desc) => registry.add_enum(&name, desc),
            other => panic!("{other:?}"),
        }
    }

    // The chest: variables with their flags, a Make node with typed pin values, and a field
    // of a struct output wired after splitting the pin.
    let mut chest = new_document(&dir, "Chest.graph.ron", GraphKind::Component);
    let e = event();
    chest
        .add_variable("prize", TypeExpr::parse("Loot").unwrap())
        .unwrap();
    chest
        .set_variable("prize", |v| {
            v.flags = vec![VariableFlag::Replicated, VariableFlag::SaveGame];
        })
        .unwrap();
    chest
        .add_variable("label", TypeExpr::parse("string").unwrap())
        .unwrap();
    let begin = add(&registry, &mut chest, "event.BeginPlay");
    let set_prize = add(&registry, &mut chest, "self.set.prize");
    let make = add(&registry, &mut chest, "struct.Make.Loot");
    let three = pin_values::typed_number(3.0, &TypeDesc::I32, None).unwrap();
    chest.set_pin_value(&e, make, "count", Some(three)).unwrap();
    let rarity: Vec<String> = match registry.named_type("Rarity") {
        Some(TypeDesc::Enum(desc)) => desc.values.iter().map(|(n, _)| n.clone()).collect(),
        other => panic!("{other:?}"),
    };
    let rare = pin_values::enum_value(&rarity, "Rare").unwrap();
    chest.set_pin_value(&e, make, "kind", Some(rare)).unwrap();
    let tick = add(&registry, &mut chest, "event.Tick");
    let set_label = add(&registry, &mut chest, "self.set.label");
    let to_string = add(&registry, &mut chest, "enum.ToString.Rarity");
    let get_prize = add(&registry, &mut chest, "self.get.prize");
    chest
        .connect(&registry, &e, pin(begin, "then"), pin(set_prize, "exec"))
        .unwrap();
    chest
        .connect(&registry, &e, pin(make, "Result"), pin(set_prize, "Value"))
        .unwrap();
    chest
        .connect(&registry, &e, pin(tick, "then"), pin(set_label, "exec"))
        .unwrap();
    chest.split_pin(&registry, &e, get_prize, "Value").unwrap();
    chest
        .connect(
            &registry,
            &e,
            pin(get_prize, "Value.kind"),
            pin(to_string, "Value"),
        )
        .unwrap();
    chest
        .connect(
            &registry,
            &e,
            pin(to_string, "Result"),
            pin(set_label, "Value"),
        )
        .unwrap();

    let probe_chest = GraphAsset::parse(CHEST, Path::new("Chest.graph.ron")).unwrap();
    assert_eq!(substance(chest.asset()), substance(&probe_chest));
    assert_same_program(chest.asset(), &probe_chest, &registry);
}

#[test]
fn declarations_undo_in_one_step_and_are_refused_where_the_compiler_would_refuse_them() {
    let dir = scratch("refusals");
    let mut component = new_document(&dir, "Door.graph.ron", GraphKind::Component);
    let e = event();
    let before = component.asset().clone();
    component.add_event("Opened").unwrap();
    assert!(component.add_event("Opened").is_err(), "declared twice");
    assert!(component.add_event("not an event").is_err());
    assert!(
        component
            .set_event_params("Opened", text_fields("a: i32, a: f32").unwrap())
            .is_err(),
        "a parameter twice"
    );
    assert!(
        component
            .set_event_params("Opened", text_fields("names: map<string, i32>").unwrap())
            .is_err(),
        "other languages can't take a map"
    );
    assert!(
        component.add_struct("Loot").is_err(),
        "a component has no structs"
    );
    // An event an Emit node raises stays until the node goes, and renaming it renames the node.
    let emit = component
        .add_node(&e, "event.Emit.Opened", [0.0, 0.0], BTreeMap::new())
        .unwrap();
    assert!(component.remove_event("Opened").is_err());
    component.rename_event("Opened", "Swung").unwrap();
    let key = |doc: &GraphDocument| {
        doc.asset()
            .event_graph("EventGraph")
            .unwrap()
            .node(emit)
            .unwrap()
            .key
            .clone()
    };
    assert_eq!(key(&component), "event.Emit.Swung");
    component.remove(&e, &[emit]).unwrap();
    component.remove_event("Swung").unwrap();
    assert!(component.asset().events.is_empty());
    while component.undo() {}
    assert_eq!(component.asset(), &before);

    let mut types = new_document(&dir, "Types.graph.ron", GraphKind::Types);
    assert!(
        types.add_event("Opened").is_err(),
        "a types asset has no events"
    );
    types.add_enum("Mode").unwrap();
    assert!(types.add_struct("Mode").is_err(), "one name, one type");
    assert!(
        types
            .set_enum_values("Mode", vec![("A".into(), 0), ("A".into(), 1)])
            .is_err()
    );
    assert!(text_enum_values("A = x").is_err());
    types.add_struct("Pair").unwrap();
    types
        .set_struct_fields("Pair", text_fields("mode: Mode, count: i32").unwrap())
        .unwrap();
    assert!(
        types
            .set_struct_fields("Pair", text_fields("inner: Pair").unwrap())
            .is_err(),
        "a struct can't hold itself"
    );
    // A type a field uses stays; renaming it renames the field's type.
    assert!(types.remove_type("Mode").is_err());
    types.rename_type("Mode", "Stance").unwrap();
    assert_eq!(
        fields_text(&types.asset().structs[0].fields),
        "mode: Stance, count: i32"
    );
    // Each step undoes alone.
    let renamed = types.asset().clone();
    assert!(types.undo());
    assert_eq!(
        fields_text(&types.asset().structs[0].fields),
        "mode: Mode, count: i32"
    );
    assert!(types.redo());
    assert_eq!(types.asset(), &renamed);
}
