//! Graph documents: editing with undo, wiring rules, node search, reroutes, comments, copy
//! and paste, collapsing into functions, renaming, references, compiling and saving.

use std::collections::BTreeMap;
use std::path::PathBuf;

use ackee_editor_core::graph_editor::{GraphDocument, Reference, fuzzy_score};
use ackee_engine::ScriptHost;
use ackee_engine::ecs::World;
use ackee_engine::graph::{
    GraphAsset, GraphBody, GraphKind, Link, NodeId, NodeRegistry, PinDir, PinKind, PinRef,
    PropertyLiteral, Section, TypeExpr,
};

fn registry() -> NodeRegistry {
    ScriptHost::new().graph_registry(&World::new())
}

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/graph_editor")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn event() -> Section {
    Section::EventGraph("EventGraph".into())
}

/// A component with an empty event graph and an `i32` variable `count`.
fn document(name: &str) -> GraphDocument {
    let mut asset = GraphAsset::new(GraphKind::Component);
    asset.event_graphs.push(ackee_engine::graph::EventGraph {
        name: "EventGraph".into(),
        ..Default::default()
    });
    let mut doc = GraphDocument::with_asset(&scratch(name).join("Counter.graph.ron"), asset);
    doc.add_variable("count", TypeExpr::parse("i32").unwrap())
        .unwrap();
    doc
}

fn nodes(doc: &GraphDocument, section: &Section) -> Vec<(NodeId, String)> {
    doc.asset()
        .bodies()
        .into_iter()
        .find(|(s, _)| s == section)
        .unwrap()
        .1
        .nodes()
        .iter()
        .map(|n| (n.id, n.key.clone()))
        .collect()
}

fn links(doc: &GraphDocument, section: &Section) -> Vec<Link> {
    doc.asset()
        .bodies()
        .into_iter()
        .find(|(s, _)| s == section)
        .unwrap()
        .1
        .links()
        .to_vec()
}

fn pin(node: NodeId, name: &str) -> PinRef {
    PinRef::new(node, name)
}

fn none() -> BTreeMap<String, PropertyLiteral> {
    BTreeMap::new()
}

#[test]
fn edits_undo_redo_and_save() {
    let registry = registry();
    let mut doc = document("edits");
    let e = event();
    let begin = doc
        .add_node(&e, "event.BeginPlay", [0.0, 0.0], none())
        .unwrap();
    let set = doc
        .add_node(&e, "self.set.count", [300.0, 0.0], none())
        .unwrap();
    // Either order works: wires always run from the output.
    doc.connect(&registry, &e, pin(set, "exec"), pin(begin, "then"))
        .unwrap();
    assert_eq!(
        links(&doc, &e),
        [Link::new(pin(begin, "then"), pin(set, "exec"))]
    );
    doc.set_pin_value(&e, set, "Value", Some(PropertyLiteral::Number(1.0)))
        .unwrap();
    doc.set_pin_value(&e, set, "Value", Some(PropertyLiteral::Number(2.0)))
        .unwrap();
    assert_eq!(
        doc.history().undo_labels().count(),
        5,
        "the pin edits merged"
    );
    assert!(
        doc.compile(&registry).is_empty(),
        "{:?}",
        doc.compile(&registry)
    );

    // A drag is one step; sealing starts the next.
    doc.move_items(&e, &[begin, set], [10.0, 0.0]).unwrap();
    doc.move_items(&e, &[begin, set], [10.0, 5.0]).unwrap();
    doc.end_interaction();
    doc.move_items(&e, &[set], [1.0, 1.0]).unwrap();
    assert_eq!(doc.history().undo_labels().count(), 7);
    let set_pos = |doc: &GraphDocument| {
        doc.asset()
            .event_graph("EventGraph")
            .unwrap()
            .node(set)
            .unwrap()
            .pos
    };
    assert_eq!(set_pos(&doc), [321.0, 6.0]);
    assert!(doc.undo() && doc.undo());
    assert_eq!(set_pos(&doc), [300.0, 0.0]);
    assert!(doc.redo());
    assert_eq!(set_pos(&doc), [320.0, 5.0]);

    // Saving writes the canonical file and clears the dirty flag.
    assert!(doc.is_dirty());
    doc.save().unwrap();
    assert!(!doc.is_dirty());
    let reopened = GraphDocument::open(doc.path()).unwrap();
    assert_eq!(reopened.asset(), doc.asset());
    while doc.undo() {}
    assert!(doc.asset().variables.is_empty());
    assert!(doc.is_dirty());
}

#[test]
fn wires_follow_pin_rules() {
    let registry = registry();
    let mut doc = document("wires");
    let e = event();
    let begin = doc
        .add_node(&e, "event.BeginPlay", [0.0, 0.0], none())
        .unwrap();
    let log = doc
        .add_node(&e, "native.log", [300.0, 0.0], none())
        .unwrap();
    let get = doc
        .add_node(&e, "self.get.count", [0.0, 200.0], none())
        .unwrap();
    let text = doc
        .add_node(&e, "string.From.i32", [150.0, 200.0], none())
        .unwrap();

    let refused = |doc: &mut GraphDocument, a: PinRef, b: PinRef| {
        doc.connect(&registry, &e, a, b).unwrap_err()
    };
    assert!(refused(&mut doc, pin(begin, "then"), pin(log, "message")).contains("can't connect"));
    assert!(refused(&mut doc, pin(get, "Value"), pin(log, "message")).contains("can't connect"));
    assert!(refused(&mut doc, pin(log, "exec"), pin(text, "Value")).contains("output to an input"));
    assert!(refused(&mut doc, pin(log, "nope"), pin(begin, "then")).contains("no pin"));

    doc.set_pin_value(&e, log, "message", Some(PropertyLiteral::Text("hi".into())))
        .unwrap();
    doc.connect(&registry, &e, pin(get, "Value"), pin(text, "Value"))
        .unwrap();
    doc.connect(&registry, &e, pin(text, "Result"), pin(log, "message"))
        .unwrap();
    let log_node = |doc: &GraphDocument| {
        doc.asset()
            .event_graph("EventGraph")
            .unwrap()
            .node(log)
            .unwrap()
            .clone()
    };
    assert!(
        log_node(&doc).pins.is_empty(),
        "a wired input loses its literal"
    );
    // A value input holds one wire: connecting another replaces it.
    let other = doc
        .add_node(&e, "string.From.i32", [150.0, 300.0], none())
        .unwrap();
    doc.connect(&registry, &e, pin(other, "Result"), pin(log, "message"))
        .unwrap();
    assert_eq!(
        links(&doc, &e)
            .iter()
            .filter(|l| l.to == pin(log, "message"))
            .count(),
        1
    );
    doc.disconnect(&e, &pin(log, "message")).unwrap();
    assert!(links(&doc, &e).iter().all(|l| l.to != pin(log, "message")));

    // Dragging a wire out of BeginPlay into a new Log node wires it up.
    let second = doc
        .add_connected_node(
            &registry,
            &e,
            &pin(begin, "then"),
            PinDir::Out,
            "native.log",
            none(),
            [300.0, 100.0],
        )
        .unwrap();
    assert!(links(&doc, &e).contains(&Link::new(pin(begin, "then"), pin(second, "exec"))));

    // A reroute on an execution wire keeps it flowing.
    let wire = Link::new(pin(begin, "then"), pin(second, "exec"));
    let reroute = doc
        .insert_reroute(&registry, &e, &wire, [150.0, 50.0])
        .unwrap();
    assert!(links(&doc, &e).contains(&Link::new(pin(begin, "then"), pin(reroute, "In"))));
    assert!(links(&doc, &e).contains(&Link::new(pin(reroute, "Out"), pin(second, "exec"))));
    assert_eq!(
        doc.asset()
            .event_graph("EventGraph")
            .unwrap()
            .node(reroute)
            .unwrap()
            .settings["exec"],
        PropertyLiteral::Bool(true)
    );
    let errors: Vec<_> = doc
        .compile(&registry)
        .into_iter()
        .filter(|d| d.is_error())
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn search_ranks_and_filters_the_registry() {
    let registry = registry();
    let doc = document("search");
    let e = event();
    let hits = doc.search(&registry, &e, "add i32", None);
    assert_eq!(hits[0].entry.key, "math.Add.i32", "{:?}", &hits[..3]);
    assert!(
        doc.search(&registry, &e, "get count", None)
            .iter()
            .any(|h| h.entry.key == "self.get.count")
    );
    assert!(doc.search(&registry, &e, "zzqqx", None).is_empty());

    // From an execution output, only nodes with an execution input.
    let from_exec = doc.search(&registry, &e, "", Some((PinDir::Out, &PinKind::Exec)));
    assert!(!from_exec.is_empty());
    for hit in &from_exec {
        let mut node = ackee_engine::graph::Node::new(NodeId(0), hit.entry.key.clone(), [0.0, 0.0]);
        node.settings.clone_from(&hit.entry.settings);
        let def = registry
            .resolve(
                &node,
                &ackee_engine::graph::GraphContext::new(doc.asset(), &e),
            )
            .unwrap();
        assert!(
            def.pins
                .iter()
                .any(|p| p.dir == PinDir::In && p.kind.is_exec()),
            "{}",
            hit.entry.key
        );
    }
    assert!(
        fuzzy_score("gc", "GetCount").unwrap()
            > fuzzy_score("gc", "flag count").unwrap_or(i32::MIN)
    );
}

#[test]
fn copy_paste_and_comments() {
    let registry = registry();
    let mut doc = document("paste");
    let e = event();
    let begin = doc
        .add_node(&e, "event.BeginPlay", [0.0, 0.0], none())
        .unwrap();
    let log = doc
        .add_node(&e, "native.log", [300.0, 0.0], none())
        .unwrap();
    doc.connect(&registry, &e, pin(begin, "then"), pin(log, "exec"))
        .unwrap();
    let get = doc
        .add_node(&e, "self.get.count", [0.0, 200.0], none())
        .unwrap();
    let text = doc
        .add_node(&e, "string.From.i32", [200.0, 200.0], none())
        .unwrap();
    doc.connect(&registry, &e, pin(get, "Value"), pin(text, "Value"))
        .unwrap();
    doc.connect(&registry, &e, pin(text, "Result"), pin(log, "message"))
        .unwrap();

    let copied = doc.copy(&e, &[get, text]).unwrap();
    let pasted = doc.paste(&e, &copied, [1000.0, 500.0]).unwrap();
    assert_eq!(pasted.len(), 2);
    let graph = doc.asset().event_graph("EventGraph").unwrap();
    assert_eq!(graph.node(pasted[0]).unwrap().key, "self.get.count");
    assert_eq!(graph.node(pasted[0]).unwrap().pos, [1000.0, 500.0]);
    assert_eq!(graph.node(pasted[1]).unwrap().pos, [1200.0, 500.0]);
    assert!(links(&doc, &e).contains(&Link::new(pin(pasted[0], "Value"), pin(pasted[1], "Value"))));
    assert_eq!(
        links(&doc, &e)
            .iter()
            .filter(|l| l.to.pin() == "message")
            .count(),
        1,
        "wires leaving the copied nodes stay behind"
    );
    assert!(doc.paste(&e, "not a graph", [0.0, 0.0]).is_err());

    let comment = doc.comment_selection(&e, &[begin, log], "Start").unwrap();
    doc.update_comment_box(&e, comment, |c| c.text = "Starting up".into())
        .unwrap();
    let graph = doc.asset().event_graph("EventGraph").unwrap();
    let boxed = graph.comments().iter().find(|c| c.id == comment).unwrap();
    assert_eq!(boxed.text, "Starting up");
    assert!(boxed.pos[0] < 0.0 && boxed.pos[0] + boxed.size[0] > 300.0);
    doc.remove(&e, &[comment, log]).unwrap();
    let graph = doc.asset().event_graph("EventGraph").unwrap();
    assert!(graph.comments().is_empty() && graph.node(log).is_none());
    assert!(links(&doc, &e).iter().all(|l| l.to.node() != log));
}

#[test]
fn selections_collapse_into_functions() {
    let registry = registry();
    let mut doc = document("collapse");
    let e = event();
    // BeginPlay -> Set count (count + 1) -> Log (count as text)
    let begin = doc
        .add_node(&e, "event.BeginPlay", [0.0, 0.0], none())
        .unwrap();
    let set = doc
        .add_node(&e, "self.set.count", [300.0, 0.0], none())
        .unwrap();
    let add = doc
        .add_node(&e, "math.Add.i32", [150.0, 150.0], none())
        .unwrap();
    let get = doc
        .add_node(&e, "self.get.count", [0.0, 150.0], none())
        .unwrap();
    let log = doc
        .add_node(&e, "native.log", [600.0, 0.0], none())
        .unwrap();
    let text = doc
        .add_node(&e, "string.From.i32", [450.0, 150.0], none())
        .unwrap();
    for (a, b) in [
        (pin(begin, "then"), pin(set, "exec")),
        (pin(get, "Value"), pin(add, "A")),
        (pin(add, "Result"), pin(set, "Value")),
        (pin(set, "then"), pin(log, "exec")),
        (pin(set, "Value"), pin(text, "Value")),
        (pin(text, "Result"), pin(log, "message")),
    ] {
        doc.connect(&registry, &e, a, b).unwrap();
    }
    doc.set_pin_value(&e, add, "B", Some(PropertyLiteral::Number(1.0)))
        .unwrap();
    assert!(doc.compile(&registry).iter().all(|d| !d.is_error()));

    // Set + Add + Get: one execution wire in and out, and `Set`'s value read outside.
    assert!(
        doc.collapse_to_function(&registry, &e, &[begin, set], "Nope")
            .unwrap_err()
            .contains("can't move into a function")
    );
    let call = doc
        .collapse_to_function(&registry, &e, &[set, add, get], "Increment")
        .unwrap();
    let errors: Vec<_> = doc
        .compile(&registry)
        .into_iter()
        .filter(|d| d.is_error())
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        nodes(&doc, &e)
            .iter()
            .find(|(id, _)| *id == call)
            .unwrap()
            .1,
        "self.call.Increment"
    );
    let graph_links = links(&doc, &e);
    assert!(graph_links.contains(&Link::new(pin(begin, "then"), pin(call, "exec"))));
    assert!(graph_links.contains(&Link::new(pin(call, "then"), pin(log, "exec"))));
    assert!(graph_links.contains(&Link::new(pin(call, "Value"), pin(text, "Value"))));
    let function = doc.asset().function("Increment").unwrap();
    assert_eq!(function.outputs.len(), 1);
    assert!(function.inputs.is_empty());
    let keys: Vec<&str> = function.nodes.iter().map(|n| n.key.as_str()).collect();
    for key in [
        "self.set.count",
        "math.Add.i32",
        "self.get.count",
        "function.Entry",
        "function.Return",
    ] {
        assert!(keys.contains(&key), "{keys:?}");
    }

    // A pure selection becomes a pure function.
    let pure_call = doc
        .collapse_to_function(&registry, &e, &[text], "Describe")
        .unwrap();
    assert!(
        doc.asset()
            .function("Describe")
            .unwrap()
            .has_flag(ackee_engine::graph::FunctionFlag::Pure)
    );
    assert!(links(&doc, &e).contains(&Link::new(pin(pure_call, "Result"), pin(log, "message"))));
    let errors: Vec<_> = doc
        .compile(&registry)
        .into_iter()
        .filter(|d| d.is_error())
        .collect();
    assert!(errors.is_empty(), "{errors:?}");

    // One undo puts it back.
    assert!(doc.undo());
    assert!(doc.asset().function("Describe").is_none());
    assert!(nodes(&doc, &e).iter().any(|(id, _)| *id == text));
}

#[test]
fn renames_update_references() {
    let registry = registry();
    let mut doc = document("rename");
    let e = event();
    doc.add_node(&e, "self.get.count", [0.0, 0.0], none())
        .unwrap();
    doc.add_node(&e, "self.set.count", [0.0, 100.0], none())
        .unwrap();
    let f = doc.add_function("Reset").unwrap();
    let call = doc
        .add_node(&e, "self.call.Reset", [0.0, 200.0], none())
        .unwrap();
    assert_eq!(
        doc.find_references(&Reference::Variable("count".into()))
            .len(),
        2
    );
    assert_eq!(
        doc.find_references(&Reference::Function("Reset".into())),
        [(e.clone(), call)]
    );
    assert!(
        doc.remove_variable("count")
            .unwrap_err()
            .contains("used by 2")
    );
    assert!(
        doc.add_variable("Reset", TypeExpr::parse("f32").unwrap())
            .is_err()
    );

    doc.rename_variable("count", "total").unwrap();
    doc.rename_function("Reset", "Clear").unwrap();
    let keys: Vec<String> = nodes(&doc, &e).into_iter().map(|(_, k)| k).collect();
    assert_eq!(
        keys,
        ["self.get.total", "self.set.total", "self.call.Clear"]
    );
    assert!(doc.asset().function("Clear").is_some() && f == Section::Function("Reset".into()));
    doc.set_variable("total", |v| v.default = Some(PropertyLiteral::Number(5.0)))
        .unwrap();
    assert_eq!(
        doc.asset().variable("total").unwrap().default,
        Some(PropertyLiteral::Number(5.0))
    );
    let errors: Vec<_> = doc
        .compile(&registry)
        .into_iter()
        .filter(|d| d.is_error())
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
}
