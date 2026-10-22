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

/// An animation graph with one machine, its pose function and its condition, and the Evaluate
/// chain ending in Output Pose.
fn animation(name: &str) -> GraphDocument {
    let mut asset = GraphAsset::new(GraphKind::Animation);
    asset.event_graphs.push(ackee_engine::graph::EventGraph {
        name: "EventGraph".into(),
        nodes: vec![
            ackee_engine::graph::Node::new(NodeId(1), "event.Evaluate", [0.0, 0.0]),
            ackee_engine::graph::Node::new(NodeId(2), "anim.Output", [400.0, 0.0]),
        ],
        links: vec![Link::new(pin(NodeId(1), "then"), pin(NodeId(2), "exec"))],
        ..Default::default()
    });
    asset.functions.push(ackee_engine::graph::Function {
        name: "IdlePose".into(),
        outputs: vec![ackee_engine::graph::Param::new(
            "Pose",
            ackee_engine::graph::PinType::Pose,
        )],
        flags: vec![ackee_engine::graph::FunctionFlag::Pure],
        nodes: vec![
            ackee_engine::graph::Node::new(NodeId(1), "function.Entry", [0.0, 0.0]),
            ackee_engine::graph::Node::new(NodeId(2), "anim.Clip", [200.0, 120.0]),
            ackee_engine::graph::Node::new(NodeId(3), "function.Return", [400.0, 0.0]),
        ],
        links: vec![
            Link::new(pin(NodeId(1), "then"), pin(NodeId(3), "exec")),
            Link::new(pin(NodeId(2), "Pose"), pin(NodeId(3), "Pose")),
        ],
        ..Default::default()
    });
    GraphDocument::with_asset(&scratch(name).join("Locomotion.animgraph.ron"), asset)
}

#[test]
fn animation_documents_edit_state_machines_with_undo() {
    let mut doc = animation("machines");
    assert!(doc.is_animation());
    assert_eq!(
        doc.add_event_graph("Another").unwrap_err(),
        "an animation graph has one event graph, Evaluate"
    );

    doc.add_state_machine("Locomotion").unwrap();
    assert_eq!(
        doc.add_state_machine("Locomotion").unwrap_err(),
        "there is already a state machine `Locomotion`"
    );
    assert_eq!(
        doc.add_state_machine("2fast").unwrap_err(),
        "`2fast` may only use letters, digits and `_`"
    );
    // The first state becomes the entry.
    doc.add_state("Locomotion", "Idle", "IdlePose").unwrap();
    doc.add_state("Locomotion", "Move", "IdlePose").unwrap();
    let machine = |doc: &GraphDocument| doc.asset().state_machine("Locomotion").unwrap().clone();
    assert_eq!(machine(&doc).entry, "Idle");
    assert_eq!(machine(&doc).states.len(), 2);

    doc.add_transition(
        "Locomotion",
        ackee_engine::graph::Transition::new("Idle", "Move", "IsMoving", 0.2),
    )
    .unwrap();
    assert_eq!(
        doc.add_transition(
            "Locomotion",
            ackee_engine::graph::Transition::new("Idle", "Nope", "", 0.2)
        )
        .unwrap_err(),
        "no state `Nope`"
    );
    doc.set_transition("Locomotion", 0, |t| t.priority = 3)
        .unwrap();
    assert_eq!(machine(&doc).transitions[0].priority, 3);

    // Renaming a state carries the entry and the transitions with it.
    doc.rename_state("Locomotion", "Idle", "Stand").unwrap();
    assert_eq!(machine(&doc).entry, "Stand");
    assert_eq!(machine(&doc).transitions[0].from, "Stand");
    // Removing one takes its transitions, and moves the entry to what is left.
    doc.remove_state("Locomotion", "Stand").unwrap();
    assert!(machine(&doc).transitions.is_empty());
    assert_eq!(machine(&doc).entry, "Move");
    assert!(doc.undo());
    assert_eq!(machine(&doc).entry, "Stand");

    // A machine a node drives can't be deleted, and renaming it renames the node's setting.
    let node = doc
        .add_node(&event(), "anim.StateMachine", [0.0, 300.0], BTreeMap::new())
        .unwrap();
    doc.set_setting(
        &event(),
        node,
        "machine",
        Some(PropertyLiteral::Text("Locomotion".into())),
    )
    .unwrap();
    assert_eq!(doc.state_machine_nodes("Locomotion").len(), 1);
    assert_eq!(
        doc.remove_state_machine("Locomotion").unwrap_err(),
        "`Locomotion` is used by 1 node(s)"
    );
    doc.rename_state_machine("Locomotion", "Gait").unwrap();
    assert_eq!(doc.state_machine_nodes("Gait").len(), 1);
    assert!(doc.asset().state_machine("Locomotion").is_none());
    doc.remove(&event(), &[node]).unwrap();
    doc.remove_state_machine("Gait").unwrap();
    assert!(doc.asset().state_machines.is_empty());

    // A component document has none of this.
    let mut component = document("machines_component");
    assert_eq!(
        component.add_state_machine("Locomotion").unwrap_err(),
        "only an animation graph has state machines"
    );
}

#[test]
fn pose_wires_join_pose_pins_only_and_the_catalog_follows_the_kind() {
    let registry = registry();
    let mut doc = animation("poses");
    let clip = doc
        .add_node(&event(), "anim.Clip", [0.0, 200.0], BTreeMap::new())
        .unwrap();
    doc.connect(
        &registry,
        &event(),
        pin(clip, "Pose"),
        pin(NodeId(2), "Pose"),
    )
    .unwrap();
    assert_eq!(links(&doc, &event()).len(), 2);

    // A float doesn't reach a pose pin, in either direction.
    doc.add_variable("speed", TypeExpr::parse("f32").unwrap())
        .unwrap();
    let speed = doc
        .add_node(&event(), "self.get.speed", [0.0, 400.0], BTreeMap::new())
        .unwrap();
    let refused = doc
        .connect(&registry, &event(), pin(speed, "Value"), pin(clip, "Speed"))
        .is_ok();
    assert!(refused, "an f32 still reaches an f32 pin");
    assert!(
        doc.connect(
            &registry,
            &event(),
            pin(speed, "Value"),
            pin(NodeId(2), "Pose")
        )
        .unwrap_err()
        .contains("can't connect")
    );

    // The pose pins are pose pins at the definition level too.
    let def = doc.resolve(&registry, &event(), clip).unwrap();
    assert!(
        def.pins
            .iter()
            .any(|p| p.name == "Pose" && p.kind == PinKind::Pose)
    );

    // Searching an animation graph offers the pose nodes and not the component ones.
    let hits: Vec<String> = doc
        .search(&registry, &event(), "blend", None)
        .into_iter()
        .map(|h| h.entry.key)
        .collect();
    assert!(hits.contains(&"anim.Blend".to_owned()));
    let hits: Vec<String> = doc
        .search(&registry, &event(), "tick", None)
        .into_iter()
        .map(|h| h.entry.key)
        .collect();
    assert!(!hits.contains(&"event.Tick".to_owned()));
}

#[test]
fn an_animation_document_saves_and_reopens_as_an_animgraph() {
    let mut doc = animation("saving");
    doc.add_state_machine("Locomotion").unwrap();
    doc.add_state("Locomotion", "Idle", "IdlePose").unwrap();
    doc.save().unwrap();
    assert!(!doc.is_dirty());
    let path = doc.path().to_owned();
    assert!(
        path.to_string_lossy()
            .ends_with(ackee_engine::graph::ANIMATION_GRAPH_EXTENSION)
    );
    let reopened = GraphDocument::open(&path).unwrap();
    assert_eq!(reopened.asset(), doc.asset());
    assert!(reopened.is_animation());
    // It compiles with no errors.
    let registry = registry();
    assert_eq!(
        reopened
            .compile(&registry)
            .iter()
            .filter(|d| d.is_error())
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        Vec::<String>::new()
    );
}

/// Phase 38a: a macro, a function's signature, flags and locals, all made through the editor,
/// undo and redo to the same file and compile to the bytecode of the graph written by hand.
#[test]
fn macros_signatures_and_locals_are_edits_like_any_other() {
    use ackee_engine::graph::{Local, Param, PinType};
    let registry = registry();
    let mut doc = document("macros");
    let e = event();
    // The document starts with `count` added: an undo step of its own, before the first file.
    let base = doc.history().undo_labels().count();
    // The file after every edit, so each undo step is checked on its own and not only the
    // first and last.
    let mut files = vec![doc.asset().to_ron()];
    macro_rules! step {
        ($edit:expr) => {{
            let made = $edit;
            files.push(doc.asset().to_ron());
            made
        }};
    }

    let f = step!(doc.add_function("Scaled").unwrap());
    step!({
        doc.set_function_signature("Scaled", |f| {
            f.inputs = vec![Param::new("value", PinType::parse("i32").unwrap())];
            f.outputs = vec![Param::new("result", PinType::parse("i32").unwrap())];
            f.flags = vec![ackee_engine::graph::FunctionFlag::Pure];
        })
        .unwrap();
        doc.end_interaction();
    });
    step!({
        doc.set_locals(
            "Scaled",
            vec![Local {
                name: "factor".into(),
                ty: TypeExpr::parse("i32").unwrap(),
                default: Some(PropertyLiteral::Number(3.0)),
            }],
        )
        .unwrap();
        doc.end_interaction();
    });
    assert!(
        doc.set_locals(
            "Scaled",
            vec![Local {
                name: "value".into(),
                ty: TypeExpr::parse("i32").unwrap(),
                default: None,
            }],
        )
        .is_err(),
        "a local can't take a parameter's name"
    );
    assert_eq!(
        files.last(),
        Some(&doc.asset().to_ron()),
        "a refused edit changes nothing"
    );
    let get = step!(
        doc.add_node(&f, "local.get.factor", [0.0, 100.0], none())
            .unwrap()
    );
    let times = step!(
        doc.add_node(&f, "math.Multiply.i32", [200.0, 0.0], none())
            .unwrap()
    );
    let ret = step!(
        doc.add_node(&f, "function.Return", [400.0, 0.0], none())
            .unwrap()
    );
    step!(
        doc.connect(&registry, &f, pin(NodeId(1), "then"), pin(ret, "exec"))
            .unwrap()
    );
    step!(
        doc.connect(&registry, &f, pin(NodeId(1), "value"), pin(times, "A"))
            .unwrap()
    );
    step!(
        doc.connect(&registry, &f, pin(get, "Value"), pin(times, "B"))
            .unwrap()
    );
    step!(
        doc.connect(&registry, &f, pin(times, "Result"), pin(ret, "result"))
            .unwrap()
    );

    let m = step!(doc.add_macro("Twice").unwrap());
    step!({
        doc.set_macro_signature("Twice", |m| {
            m.outputs = vec![
                Param::new("then", PinType::Exec),
                Param::new("again", PinType::Exec),
            ];
        })
        .unwrap();
        doc.end_interaction();
    });
    let sequence = step!(
        doc.add_node(&m, "flow.Sequence", [200.0, 0.0], none())
            .unwrap()
    );
    step!(
        doc.connect(&registry, &m, pin(NodeId(1), "exec"), pin(sequence, "exec"))
            .unwrap()
    );
    step!(
        doc.connect(
            &registry,
            &m,
            pin(sequence, "then_0"),
            pin(NodeId(2), "then"),
        )
        .unwrap()
    );
    step!(
        doc.connect(
            &registry,
            &m,
            pin(sequence, "then_1"),
            pin(NodeId(2), "again"),
        )
        .unwrap()
    );

    let begin = step!(
        doc.add_node(&e, "event.BeginPlay", [0.0, 0.0], none())
            .unwrap()
    );
    let twice = step!(
        doc.add_node(&e, "self.macro.Twice", [200.0, 0.0], none())
            .unwrap()
    );
    let set = step!(
        doc.add_node(&e, "self.set.count", [400.0, 0.0], none())
            .unwrap()
    );
    let call = step!(
        doc.add_node(&e, "self.call.Scaled", [200.0, 200.0], none())
            .unwrap()
    );
    let get_count = step!(
        doc.add_node(&e, "self.get.count", [0.0, 200.0], none())
            .unwrap()
    );
    step!(
        doc.connect(&registry, &e, pin(begin, "then"), pin(twice, "exec"))
            .unwrap()
    );
    step!(
        doc.connect(&registry, &e, pin(twice, "then"), pin(set, "exec"))
            .unwrap()
    );
    step!(
        doc.connect(&registry, &e, pin(get_count, "Value"), pin(call, "value"))
            .unwrap()
    );
    step!(
        doc.connect(&registry, &e, pin(call, "result"), pin(set, "Value"))
            .unwrap()
    );
    let messages = doc.compile(&registry);
    assert!(messages.is_empty(), "{messages:?}");

    // Each edit is one undo step, every one of which undoes to the file before it and redoes
    // to the file after it.
    let built = doc.asset().to_ron();
    assert_eq!(
        doc.history().undo_labels().count() - base,
        files.len() - 1,
        "one undo step an edit"
    );
    for (index, before) in files.iter().enumerate().rev().skip(1) {
        assert!(doc.undo());
        assert_eq!(&doc.asset().to_ron(), before, "undoing edit {}", index + 1);
    }
    assert_eq!(doc.history().undo_labels().count(), base);
    for (index, after) in files.iter().enumerate().skip(1) {
        assert!(doc.redo());
        assert_eq!(&doc.asset().to_ron(), after, "redoing edit {index}");
    }
    assert!(!doc.redo());
    assert_eq!(doc.asset().to_ron(), built);

    // The same graph, written by hand, compiles to the same bytecode.
    let by_hand = GraphAsset::parse(
        r#"(
    version: 1,
    kind: Component,
    variables: [(name: "count", type: "i32")],
    event_graphs: [(
        name: "EventGraph",
        nodes: [
            (id: 1, key: "event.BeginPlay"),
            (id: 2, key: "self.macro.Twice"),
            (id: 3, key: "self.set.count"),
            (id: 4, key: "self.call.Scaled"),
            (id: 5, key: "self.get.count"),
        ],
        links: [
            (from: (1, "then"), to: (2, "exec")),
            (from: (2, "then"), to: (3, "exec")),
            (from: (5, "Value"), to: (4, "value")),
            (from: (4, "result"), to: (3, "Value")),
        ],
    )],
    functions: [(
        name: "Scaled",
        inputs: [(name: "value", type: "i32")],
        outputs: [(name: "result", type: "i32")],
        flags: [pure],
        locals: [(name: "factor", type: "i32", default: Some(3.0))],
        nodes: [
            (id: 1, key: "function.Entry"),
            (id: 2, key: "local.get.factor"),
            (id: 3, key: "math.Multiply.i32"),
            (id: 4, key: "function.Return"),
        ],
        links: [
            (from: (1, "then"), to: (4, "exec")),
            (from: (1, "value"), to: (3, "A")),
            (from: (2, "Value"), to: (3, "B")),
            (from: (3, "Result"), to: (4, "result")),
        ],
    )],
    macros: [(
        name: "Twice",
        inputs: [(name: "exec", type: "exec")],
        outputs: [(name: "then", type: "exec"), (name: "again", type: "exec")],
        nodes: [
            (id: 1, key: "macro.Entry"),
            (id: 2, key: "macro.Exit"),
            (id: 3, key: "flow.Sequence"),
        ],
        links: [
            (from: (1, "exec"), to: (3, "exec")),
            (from: (3, "then_0"), to: (2, "then")),
            (from: (3, "then_1"), to: (2, "again")),
        ],
    )],
)"#,
        std::path::Path::new("by_hand.graph.ron"),
    )
    .unwrap();
    let made = doc.asset().compile(&registry).graph.expect("compiles");
    let written = by_hand.compile(&registry).graph.expect("compiles");
    assert_eq!(made, written);
}

#[test]
fn selections_collapse_into_macros_that_may_wait() {
    let registry = registry();
    let mut doc = document("collapse_macro");
    let e = event();
    let begin = doc
        .add_node(&e, "event.BeginPlay", [0.0, 0.0], none())
        .unwrap();
    let delay = doc
        .add_node(&e, "latent.Delay", [200.0, 0.0], none())
        .unwrap();
    let set = doc
        .add_node(&e, "self.set.count", [400.0, 0.0], none())
        .unwrap();
    doc.connect(&registry, &e, pin(begin, "then"), pin(delay, "exec"))
        .unwrap();
    doc.connect(&registry, &e, pin(delay, "then"), pin(set, "exec"))
        .unwrap();
    assert!(
        doc.collapse_to_function(&registry, &e, &[delay, set], "Later")
            .is_err(),
        "a function can't wait"
    );
    let node = doc
        .collapse_to_macro(&registry, &e, &[delay, set], "Later")
        .unwrap();
    let def = doc.asset().macro_def("Later").unwrap();
    assert_eq!(
        def.inputs
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["exec"]
    );
    assert!(def.outputs.is_empty());
    assert_eq!(
        links(&doc, &e),
        [Link::new(pin(begin, "then"), pin(node, "exec"))]
    );
    assert!(
        doc.compile(&registry).is_empty(),
        "{:?}",
        doc.compile(&registry)
    );
    assert!(doc.remove_macro("Later").is_err(), "it is used");
    doc.rename_macro("Later", "Afterwards").unwrap();
    assert_eq!(
        nodes(&doc, &e).last().map(|(_, k)| k.as_str()),
        Some("self.macro.Afterwards")
    );
}

/// A small event graph to arrange: BeginPlay sets `count` from an Add fed by a Get, and
/// Tick prints it, all piled at the origin.
fn untidy(name: &str) -> (GraphDocument, Vec<NodeId>) {
    let registry = registry();
    let mut doc = document(name);
    let e = event();
    let begin = doc
        .add_node(&e, "event.BeginPlay", [0.0, 0.0], none())
        .unwrap();
    let set = doc
        .add_node(&e, "self.set.count", [5.0, 5.0], none())
        .unwrap();
    let get = doc
        .add_node(&e, "self.get.count", [10.0, 10.0], none())
        .unwrap();
    let add = doc
        .add_node(&e, "math.Add.i32", [15.0, 15.0], none())
        .unwrap();
    doc.connect(&registry, &e, pin(begin, "then"), pin(set, "exec"))
        .unwrap();
    doc.connect(&registry, &e, pin(get, "Value"), pin(add, "A"))
        .unwrap();
    doc.connect(&registry, &e, pin(add, "Result"), pin(set, "Value"))
        .unwrap();
    doc.add_comment_box(&e, [-10.0, -10.0], [600.0, 400.0], "Start")
        .unwrap();
    (doc, vec![begin, set, get, add])
}

fn positions(doc: &GraphDocument) -> Vec<(NodeId, [f32; 2])> {
    doc.asset()
        .event_graph("EventGraph")
        .unwrap()
        .nodes()
        .iter()
        .map(|n| (n.id, n.pos))
        .collect()
}

#[test]
fn auto_arrange_is_deterministic_and_undoes_in_one_step() {
    let registry = registry();
    let e = event();
    let (mut doc, ids) = untidy("arrange");
    let [begin, set, get, add] = ids[..] else {
        unreachable!()
    };
    let before = doc.asset().clone();
    let steps = doc.history().undo_labels().count();
    doc.auto_arrange(&registry, &e).unwrap();
    assert_eq!(doc.history().undo_labels().count(), steps + 1);
    assert_eq!(doc.history().undo_label(), Some("Auto Arrange"));
    let arranged = positions(&doc);
    let at = |id: NodeId| arranged.iter().find(|(n, _)| *n == id).unwrap().1;
    // Left to right along the wires; the Get feeding the Add sits just before it.
    assert!(
        at(get)[0] < at(add)[0] && at(add)[0] < at(set)[0],
        "{arranged:?}"
    );
    assert!(at(begin)[0] < at(set)[0]);
    // No two nodes share a place.
    for (i, (_, a)) in arranged.iter().enumerate() {
        for (_, b) in &arranged[i + 1..] {
            assert_ne!(a, b, "{arranged:?}");
        }
    }
    // The comment box still holds every node it held.
    let comment = &doc.asset().event_graph("EventGraph").unwrap().comments[0];
    for (_, p) in &arranged {
        assert!(
            p[0] >= comment.pos[0] && p[1] >= comment.pos[1],
            "{comment:?}"
        );
    }

    // The same graph lands in the same place, wherever its nodes were.
    doc.auto_arrange(&registry, &e).unwrap();
    assert_eq!(positions(&doc), arranged, "arranging twice changes nothing");
    let (mut other, _) = untidy("arrange_other");
    other.move_items(&e, &[set, add], [700.0, -300.0]).unwrap();
    other
        .move_items(&e, &[begin, set, get, add], [-50.0, -40.0])
        .unwrap();
    other.auto_arrange(&registry, &e).unwrap();
    let shift = |p: &[(NodeId, [f32; 2])]| {
        let min = p
            .iter()
            .fold([f32::MAX; 2], |m, (_, q)| [m[0].min(q[0]), m[1].min(q[1])]);
        p.iter()
            .map(|(id, q)| (*id, [q[0] - min[0], q[1] - min[1]]))
            .collect::<Vec<_>>()
    };
    assert_eq!(shift(&positions(&other)), shift(&arranged));

    // The second arrange changed nothing, so it recorded no step: one undo takes both back.
    assert!(doc.undo());
    assert_eq!(doc.asset(), &before, "one undo step");
}

#[test]
fn align_straighten_duplicate_and_promote() {
    let registry = registry();
    let e = event();
    let (mut doc, ids) = untidy("align");
    let [begin, set, get, add] = ids[..] else {
        unreachable!()
    };
    doc.move_items(&e, &[set], [300.0, 70.0]).unwrap();
    doc.end_interaction();

    use ackee_editor_core::graph_arrange::{Alignment, HEADER, ROW};
    doc.align(&registry, &e, &[get, add, set], Alignment::Top)
        .unwrap();
    let at = |doc: &GraphDocument, id| {
        positions(doc)
            .into_iter()
            .find(|(n, _)| *n == id)
            .unwrap()
            .1
    };
    assert_eq!(at(&doc, get)[1], at(&doc, add)[1]);
    assert_eq!(at(&doc, add)[1], at(&doc, set)[1]);
    doc.align(&registry, &e, &[get, add], Alignment::Left)
        .unwrap();
    assert_eq!(at(&doc, get)[0], at(&doc, add)[0]);
    assert!(doc.align(&registry, &e, &[get], Alignment::Left).is_err());

    // Straighten: Set's exec input (its first row) lines up with BeginPlay's `then`.
    doc.straighten(&registry, &e, &[set]).unwrap();
    assert_eq!(at(&doc, set)[1], at(&doc, begin)[1]);
    let _ = (HEADER, ROW);

    // Duplicate copies the selection and the wires inside it.
    let copies = doc.duplicate(&e, &[get, add]).unwrap();
    assert_eq!(copies.len(), 2);
    assert_eq!(doc.history().undo_label(), Some("Duplicate"));
    let copied = links(&doc, &e)
        .into_iter()
        .filter(|l| copies.contains(&l.from.0) && copies.contains(&l.to.0))
        .count();
    assert_eq!(copied, 1);

    // Promote an input: the pin's value becomes the variable's default, read by a Get.
    doc.set_pin_value(&e, add, "B", Some(PropertyLiteral::Number(5.0)))
        .unwrap();
    let getter = doc
        .promote_to_variable(&registry, &e, &pin(add, "B"), PinDir::In, "step")
        .unwrap();
    let step = doc.asset().variable("step").unwrap();
    assert_eq!(step.ty, TypeExpr::parse("i32").unwrap());
    assert_eq!(step.default, Some(PropertyLiteral::Number(5.0)));
    assert!(links(&doc, &e).contains(&Link::new(pin(getter, "Value"), pin(add, "B"))));
    assert!(
        doc.compile(&registry).is_empty(),
        "{:?}",
        doc.compile(&registry)
    );
    // An output is stored by a Set; a taken name is refused.
    let setter = doc
        .promote_to_variable(&registry, &e, &pin(add, "Result"), PinDir::Out, "total")
        .unwrap();
    assert!(links(&doc, &e).contains(&Link::new(pin(add, "Result"), pin(setter, "Value"))));
    assert!(
        doc.promote_to_variable(&registry, &e, &pin(add, "A"), PinDir::In, "count")
            .is_err()
    );
    assert!(
        doc.promote_to_variable(&registry, &e, &pin(set, "exec"), PinDir::In, "nope")
            .is_err()
    );
}

#[test]
fn struct_outputs_split_and_recombine() {
    use ackee_engine::reflect::{FieldDesc, StructDesc, TypeDesc};
    let mut registry = registry();
    registry.add_struct(
        "stats.Stats",
        std::sync::Arc::new(StructDesc {
            name: "Stats".into(),
            size: 8,
            align: 4,
            fields: vec![
                FieldDesc::new("Health", TypeDesc::I32, 0),
                FieldDesc::new("Name", TypeDesc::String, 4),
            ],
        }),
    );
    let e = event();
    let mut doc = document("split");
    let make = doc
        .add_node(&e, "struct.Make.Stats", [0.0, 0.0], none())
        .unwrap();
    let set = doc
        .add_node(&e, "self.set.count", [300.0, 0.0], none())
        .unwrap();
    doc.split_pin(&registry, &e, make, "Result").unwrap();
    let node = doc
        .asset()
        .event_graph("EventGraph")
        .unwrap()
        .node(make)
        .unwrap()
        .clone();
    assert!(node.split.contains("Result"));
    let def = doc.resolve(&registry, &e, make).unwrap();
    let (_, outputs) = ackee_editor_core::graph_arrange::shown_pins(&node, &def);
    let names: Vec<_> = outputs.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Result.Health", "Result.Name"]);
    assert!(
        doc.split_pin(&registry, &e, set, "then").is_err(),
        "not a struct"
    );

    // A field wire keeps the pin split; with none it recombines.
    doc.connect(&registry, &e, pin(make, "Result.Health"), pin(set, "Value"))
        .unwrap();
    assert!(doc.recombine_pin(&e, make, "Result").is_err());
    doc.disconnect(&e, &pin(set, "Value")).unwrap();
    doc.recombine_pin(&e, make, "Result").unwrap();
    // The file only says so while it is split.
    doc.save().unwrap();
    assert!(
        !std::fs::read_to_string(doc.path())
            .unwrap()
            .contains("split")
    );
}

/// Phase 38c: a struct input splits into a pin per field, each taking a wire or a value; the
/// graph compiles to what a Make node in front of the input compiles to; and recombining
/// gathers the fields' values back into the struct's.
#[test]
fn struct_inputs_split_and_recombine() {
    use ackee_engine::reflect::{FieldDesc, StructDesc, TypeDesc};
    let mut registry = registry();
    registry.add_struct(
        "stats.Stats",
        std::sync::Arc::new(StructDesc {
            name: "Stats".into(),
            size: 8,
            align: 4,
            fields: vec![
                FieldDesc::new("Health", TypeDesc::I32, 0),
                FieldDesc::new("Name", TypeDesc::String, 4),
            ],
        }),
    );
    let e = event();
    let mut doc = document("split_inputs");
    doc.add_variable("stats", TypeExpr::parse("Stats").unwrap())
        .unwrap();
    let begin = doc
        .add_node(&e, "event.BeginPlay", [0.0, 0.0], none())
        .unwrap();
    let set = doc
        .add_node(&e, "self.set.stats", [300.0, 0.0], none())
        .unwrap();
    let get = doc
        .add_node(&e, "self.get.count", [0.0, 150.0], none())
        .unwrap();
    doc.connect(&registry, &e, pin(begin, "then"), pin(set, "exec"))
        .unwrap();
    // A value set on the whole struct is spread over its fields when it splits.
    let mut whole = BTreeMap::new();
    whole.insert("Name".to_owned(), PropertyLiteral::Text("Ada".into()));
    doc.set_pin_value(&e, set, "Value", Some(PropertyLiteral::Map(whole)))
        .unwrap();
    assert!(
        doc.split_input(&registry, &e, begin, "then").is_err(),
        "not a struct input"
    );
    doc.split_input(&registry, &e, set, "Value").unwrap();
    let node = doc
        .asset()
        .event_graph("EventGraph")
        .unwrap()
        .node(set)
        .unwrap()
        .clone();
    assert!(node.split_inputs.contains("Value"));
    assert_eq!(
        node.pins.get("Value.Name"),
        Some(&PropertyLiteral::Text("Ada".into()))
    );
    assert!(!node.pins.contains_key("Value"));
    let def = doc.resolve(&registry, &e, set).unwrap();
    let (inputs, _) = ackee_editor_core::graph_arrange::shown_pins(&node, &def);
    let names: Vec<_> = inputs.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["exec", "Value.Health", "Value.Name"]);
    assert!(
        ackee_editor_core::graph_arrange::pin_offset(&node, &def, "Value.Name", PinDir::In)
            .is_some()
    );

    // One field takes a wire; the whole struct no longer does.
    doc.connect(&registry, &e, pin(get, "Value"), pin(set, "Value.Health"))
        .unwrap();
    assert!(
        doc.connect(&registry, &e, pin(get, "Value"), pin(set, "Value"))
            .is_err(),
        "a split input takes no wire of its own"
    );
    let messages = doc.compile(&registry);
    assert!(messages.is_empty(), "{messages:?}");

    // The same graph with a Make node in front of the input compiles to the same bytecode.
    let by_hand = GraphAsset::parse(
        r#"(
    version: 1,
    kind: Component,
    variables: [(name: "count", type: "i32"), (name: "stats", type: "Stats")],
    event_graphs: [(
        name: "EventGraph",
        nodes: [
            (id: 1, key: "event.BeginPlay"),
            (id: 2, key: "self.set.stats"),
            (id: 3, key: "self.get.count"),
            (id: 4, key: "struct.Make.Stats", pins: {"Name": "Ada"}),
        ],
        links: [
            (from: (1, "then"), to: (2, "exec")),
            (from: (3, "Value"), to: (4, "Health")),
            (from: (4, "Result"), to: (2, "Value")),
        ],
    )],
)"#,
        std::path::Path::new("by_hand.graph.ron"),
    )
    .unwrap();
    let made = doc.asset().compile(&registry).graph.expect("compiles");
    let written = by_hand.compile(&registry).graph.expect("compiles");
    // Instruction for instruction; only the debugger's notes of which node each came from
    // differ, since the Make node answers for the node it serves.
    assert_eq!(made.constants, written.constants);
    assert_eq!(made.bodies.len(), written.bodies.len());
    for (a, b) in made.bodies.iter().zip(&written.bodies) {
        assert_eq!(a.code, b.code);
        assert_eq!(a.registers, b.registers);
        assert_eq!(a.initial, b.initial);
        assert_eq!(a.scratch, b.scratch);
    }

    // A wired field keeps the input split; with none it recombines, its values gathered back.
    assert!(doc.recombine_input(&e, set, "Value").is_err());
    doc.disconnect(&e, &pin(set, "Value.Health")).unwrap();
    doc.recombine_input(&e, set, "Value").unwrap();
    let node = doc
        .asset()
        .event_graph("EventGraph")
        .unwrap()
        .node(set)
        .unwrap()
        .clone();
    assert!(node.split_inputs.is_empty());
    let Some(PropertyLiteral::Map(fields)) = node.pins.get("Value") else {
        panic!("{:?}", node.pins);
    };
    assert_eq!(
        fields.get("Name"),
        Some(&PropertyLiteral::Text("Ada".into()))
    );
    // The split and the recombine each undo in one step.
    assert!(doc.undo());
    assert!(
        doc.asset()
            .event_graph("EventGraph")
            .unwrap()
            .node(set)
            .unwrap()
            .split_inputs
            .contains("Value")
    );
}

#[test]
fn project_search_finds_nodes_in_graphs_that_are_not_open() {
    let registry = registry();
    let root = scratch("project_search");
    let e = event();
    let mut doc = GraphDocument::with_asset(&root.join("scripts/Door.graph.ron"), {
        let mut asset = GraphAsset::new(GraphKind::Component);
        asset.event_graphs.push(ackee_engine::graph::EventGraph {
            name: "EventGraph".into(),
            ..Default::default()
        });
        asset
    });
    doc.add_variable("open_angle", TypeExpr::parse("f32").unwrap())
        .unwrap();
    let begin = doc
        .add_node(&e, "event.BeginPlay", [0.0, 0.0], none())
        .unwrap();
    doc.set_node_comment(&e, begin, Some("swings the door open".into()))
        .unwrap();
    doc.add_comment_box(&e, [0.0, 0.0], [100.0, 100.0], "Hinge maths")
        .unwrap();
    doc.save().unwrap();
    drop(doc);
    // Hidden folders are not searched.
    std::fs::create_dir_all(root.join(".ackee")).unwrap();
    std::fs::copy(
        root.join("scripts/Door.graph.ron"),
        root.join(".ackee/Copy.graph.ron"),
    )
    .unwrap();

    use ackee_editor_core::graph_search::{HitKind, search_project};
    let hits = search_project(&root, Some(&registry), "beginplay");
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].kind, HitKind::Node);
    assert_eq!(hits[0].node, Some(begin));
    assert_eq!(hits[0].section, e);
    assert!(hits[0].path.ends_with("scripts/Door.graph.ron"));
    let kinds = |query: &str| {
        search_project(&root, Some(&registry), query)
            .into_iter()
            .map(|h| h.kind)
            .collect::<Vec<_>>()
    };
    assert_eq!(kinds("open"), [HitKind::Note, HitKind::Variable]);
    assert_eq!(kinds("HINGE"), [HitKind::Comment]);
    assert_eq!(kinds("event.BeginPlay"), [HitKind::Node], "keys match too");
    assert!(kinds("   ").is_empty());
}
