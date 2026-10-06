//! Animation graphs: pose pins, the pose nodes, state machines, and what reaches the host.

mod support;

use std::path::{Path, PathBuf};

use ackee_graph::compile::SlotType;
use ackee_graph::{
    ANIMATION_GRAPH_EXTENSION, CompileOutput, EventOp, Function, GraphAsset, GraphKind, Host, Link,
    Node, NodeId, Param, PinRef, PinType, Program, PropertyLiteral, RuntimeError, State,
    StateMachine, Transition, TransitionBlend, TypeExpr, Value, Variable, animation_nodes, vm,
};
use ackee_reflect::PropertyType;

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

fn locomotion() -> GraphAsset {
    GraphAsset::load(&data("locomotion.animgraph.ron")).unwrap_or_else(|e| panic!("{e}"))
}

fn compile(asset: &GraphAsset) -> CompileOutput {
    asset.compile(&support::registry())
}

fn built(asset: &GraphAsset) -> Program {
    let output = compile(asset);
    let graph = output
        .graph
        .clone()
        .unwrap_or_else(|| panic!("compile failed: {:#?}", support::messages(&output)));
    Program::new(graph)
}

fn errors(asset: &GraphAsset) -> Vec<String> {
    compile(asset)
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(ToString::to_string)
        .collect()
}

/// A host that writes down every call and hands back a fresh pose handle, so a test can see
/// the expression tree the graph builds and check that one node's handle reaches the next.
#[derive(Debug, Default)]
struct Recorder {
    calls: Vec<(String, Vec<Value>)>,
    next: u32,
}

impl Recorder {
    /// Every call as `name(arg, arg)`, for comparing a whole tick at once.
    fn transcript(&self) -> Vec<String> {
        self.calls
            .iter()
            .map(|(name, args)| {
                let args: Vec<String> = args.iter().map(ToString::to_string).collect();
                format!("{name}({})", args.join(", "))
            })
            .collect()
    }

    fn call(&self, name: &str) -> &(String, Vec<Value>) {
        self.calls
            .iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("`{name}` was never called; got {:?}", self.transcript()))
    }
}

impl Host for Recorder {
    fn call_native(&mut self, name: &str, args: &[Value]) -> Result<Option<Value>, String> {
        self.calls.push((name.to_owned(), args.to_vec()));
        if name == "anim.output" {
            return Ok(None);
        }
        self.next += 1;
        Ok(Some(Value::Pose(self.next)))
    }

    fn call_component(
        &mut self,
        _: u64,
        c: &str,
        f: &str,
        _: &[Value],
    ) -> Result<Vec<Value>, String> {
        Err(format!("no component function `{c}.{f}`"))
    }

    fn call_library(&mut self, l: &str, f: &str, _: &[Value]) -> Result<Vec<Value>, String> {
        Err(format!("no library function `{l}.{f}`"))
    }

    fn get_field(&mut self, _: u64, c: &str, f: &str) -> Result<Value, String> {
        Err(format!("no field `{c}.{f}`"))
    }

    fn set_field(&mut self, _: u64, c: &str, f: &str, _: &Value) -> Result<(), String> {
        Err(format!("no field `{c}.{f}`"))
    }
}

fn evaluate(
    program: &Program,
    instance: &mut ackee_graph::Instance,
    delta: f32,
) -> (Recorder, Result<(), RuntimeError>) {
    let mut host = Recorder::default();
    let result = vm::evaluate(program, instance, &mut host, delta);
    (host, result)
}

#[test]
fn the_sample_graph_loads_compiles_and_is_written_back_byte_for_byte() {
    let asset = locomotion();
    assert_eq!(asset.kind, GraphKind::Animation);
    assert!(asset.is_animation());
    assert_eq!(GraphKind::Animation.extension(), ANIMATION_GRAPH_EXTENSION);
    assert_eq!(
        GraphKind::of_file("Locomotion.animgraph.ron"),
        Some(GraphKind::Animation)
    );
    assert_eq!(
        GraphKind::of_file("Door.graph.ron"),
        Some(GraphKind::Component)
    );
    assert_eq!(GraphKind::of_file("Door.ron"), None);
    assert_eq!(asset.validate(), []);
    assert_eq!(errors(&asset), Vec::<String>::new());

    let text = asset.to_ron();
    let path = data("locomotion.animgraph.ron");
    if std::env::var_os("ACKEE_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let canonical = std::fs::read_to_string(&path)
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(
        text, canonical,
        "the canonical form changed; rerun with ACKEE_BLESS=1 if that is intended"
    );
    assert_eq!(GraphAsset::parse(&text, &path).unwrap(), asset);

    // A machine keeps the order it was written in: earlier transitions win at equal priority.
    let machine = asset.state_machine("Locomotion").unwrap();
    assert_eq!(machine.entry, "Idle");
    assert_eq!(
        machine
            .states
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["Idle", "Move"]
    );
    assert_eq!(machine.transitions[1].priority, 1);
    assert!(!machine.transitions[0].automatic);
    assert!(machine.state("Nope").is_none());
}

#[test]
fn graphs_written_before_animation_graphs_are_unchanged() {
    // `state_machines` is left out when empty, so every existing file keeps its bytes.
    for name in ["door.graph.ron", "door_unsorted.graph.ron"] {
        let asset = GraphAsset::load(&data(name)).unwrap_or_else(|e| panic!("{e}"));
        assert!(asset.state_machines.is_empty());
        assert!(!asset.to_ron().contains("state_machines"));
    }
    let door = GraphAsset::load(&data("door.graph.ron")).unwrap();
    let canonical = std::fs::read_to_string(data("door.graph.ron"))
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(door.to_ron(), canonical);
}

#[test]
fn a_blend_space_and_a_state_machine_build_one_pose_expression() {
    let asset = locomotion();
    let program = built(&asset);
    let mut instance = program.instantiate();
    instance
        .set_variable(&program, "speed", &ackee_reflect::PropertyValue::F32(3.25))
        .unwrap();
    instance
        .set_variable(
            &program,
            "is_moving",
            &ackee_reflect::PropertyValue::Bool(true),
        )
        .unwrap();

    let (host, result) = evaluate(&program, &mut instance, 1.0 / 60.0);
    result.unwrap();
    // Every state's pose and every transition's condition is built, in file order, and the
    // output is the one thing the graph hands back.
    assert_eq!(
        host.transcript(),
        [
            "anim.clip(3870564319, idle, 1, true, 0, )",
            "anim.blend_space_1d(1902865267, [walk, run], [1.5, 5], 3.25, 1, )",
            "anim.state_machine(902308111, Locomotion, [pose 1, pose 2], [true, false])",
            "anim.output(885530492, pose 3)",
        ]
    );

    // The handle one native returns is the one the next receives: the poses the state machine
    // is given are the clip's and the blend space's, and the output takes the machine's.
    let clip = host.call("anim.clip").1[0].clone();
    let blend = host.call("anim.blend_space_1d").1[0].clone();
    let machine = host.call("anim.state_machine").1.clone();
    assert_ne!(clip, blend);
    assert_eq!(
        machine[2],
        Value::Array(vec![Value::Pose(1), Value::Pose(2)].into())
    );
    assert_eq!(
        machine[3],
        Value::Array(vec![Value::Bool(true), Value::Bool(false)].into())
    );
    assert_eq!(host.call("anim.output").1[1], Value::Pose(3));

    // The ids are the node's own, and the same node has the same id on the next tick, so the
    // host can keep that clip player's playback time.
    let (again, result) = evaluate(&program, &mut instance, 1.0 / 60.0);
    result.unwrap();
    let ids = |host: &Recorder| -> Vec<Value> {
        host.calls.iter().map(|(_, args)| args[0].clone()).collect()
    };
    assert_eq!(ids(&host), ids(&again));
    // The pose handles, on the other hand, are this tick's.
    assert_eq!(again.call("anim.output").1[1], Value::Pose(3));

    // Turning the parameter changes what the graph passes, not what it calls.
    instance
        .set_variable(
            &program,
            "is_moving",
            &ackee_reflect::PropertyValue::Bool(false),
        )
        .unwrap();
    let (still, result) = evaluate(&program, &mut instance, 1.0 / 60.0);
    result.unwrap();
    assert_eq!(
        still.call("anim.state_machine").1[3],
        Value::Array(vec![Value::Bool(false), Value::Bool(true)].into())
    );
    assert_eq!(still.transcript().len(), host.transcript().len());
}

#[test]
fn every_pose_node_reaches_the_host_under_its_own_id() {
    // A graph with one of each blending node, so the table and the compiler are checked
    // together: the engine implements exactly these natives, in these argument orders.
    let mut asset = GraphAsset::new(GraphKind::Animation);
    asset
        .variables
        .push(Variable::new("blend", TypeExpr::Simple(PropertyType::F32)));
    let mut graph = ackee_graph::EventGraph {
        name: "EventGraph".into(),
        ..Default::default()
    };
    let node = |id: u32, key: &str| Node::new(NodeId(id), key, [0.0, 0.0]);
    graph.nodes = vec![
        node(1, "event.Evaluate"),
        node(2, "anim.RestPose"),
        node(3, "anim.Clip"),
        node(4, "anim.Blend"),
        node(5, "anim.LayeredBlend"),
        node(6, "anim.Additive"),
        node(7, "anim.RagdollBlend"),
        node(8, "anim.Output"),
        node(9, "anim.BlendSpace2D"),
    ];
    graph.nodes[2]
        .pins
        .insert("Clip".into(), PropertyLiteral::Text("walk".into()));
    graph.nodes[8].settings.insert(
        "samples".into(),
        PropertyLiteral::List(vec![PropertyLiteral::Map(
            [
                ("clip".to_owned(), PropertyLiteral::Text("strafe".into())),
                (
                    "position".to_owned(),
                    PropertyLiteral::Vector(vec![1.0, -2.0]),
                ),
            ]
            .into_iter()
            .collect(),
        )]),
    );
    graph.links = vec![
        Link::new(
            PinRef::new(NodeId(1), "then"),
            PinRef::new(NodeId(8), "exec"),
        ),
        Link::new(PinRef::new(NodeId(2), "Pose"), PinRef::new(NodeId(4), "A")),
        Link::new(PinRef::new(NodeId(3), "Pose"), PinRef::new(NodeId(4), "B")),
        Link::new(
            PinRef::new(NodeId(4), "Pose"),
            PinRef::new(NodeId(5), "Base"),
        ),
        Link::new(
            PinRef::new(NodeId(9), "Pose"),
            PinRef::new(NodeId(5), "Layer"),
        ),
        Link::new(
            PinRef::new(NodeId(5), "Pose"),
            PinRef::new(NodeId(6), "Base"),
        ),
        Link::new(
            PinRef::new(NodeId(6), "Pose"),
            PinRef::new(NodeId(7), "Pose"),
        ),
        Link::new(
            PinRef::new(NodeId(7), "Pose"),
            PinRef::new(NodeId(8), "Pose"),
        ),
    ];
    asset.event_graphs.push(graph);

    let output = compile(&asset);
    let compiled = output
        .graph
        .clone()
        .unwrap_or_else(|| panic!("{:#?}", support::messages(&output)));
    // Every pose node is listed with the id it gives the host, and no two share one.
    let mut ids: Vec<u32> = compiled.anim_nodes.iter().map(|n| n.id).collect();
    let listed = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), listed);
    // The rest pose calls nothing, so it is not in the table.
    assert_eq!(listed, 7);

    let program = Program::new(compiled);
    let mut instance = program.instantiate();
    let (host, result) = evaluate(&program, &mut instance, 0.5);
    result.unwrap();
    let names: Vec<&str> = host.calls.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        [
            "anim.clip",
            "anim.blend",
            "anim.blend_space_2d",
            "anim.layer",
            "anim.additive",
            "anim.ragdoll_blend",
            "anim.output",
        ]
    );
    // An unconnected pose input is the rest pose, handle 0.
    assert_eq!(host.call("anim.blend").1[1], Value::Pose(0));
    let transcript = host.transcript();
    let without_ids: Vec<String> = transcript
        .iter()
        .map(|call| {
            let (name, rest) = call.split_once('(').expect("a call");
            let rest = rest.split_once(", ").map_or("", |(_, rest)| rest);
            format!("{name}(<node>, {rest}")
        })
        .collect();
    assert_eq!(
        without_ids,
        [
            "anim.clip(<node>, walk, 1, true, 0, )",
            "anim.blend(<node>, rest pose, pose 1, 0)",
            "anim.blend_space_2d(<node>, [strafe], [(1, -2)], (0, 0), 1, )",
            "anim.layer(<node>, pose 2, pose 3, 1, )",
            "anim.additive(<node>, pose 4, rest pose, 1)",
            "anim.ragdoll_blend(<node>, pose 5, 0)",
            "anim.output(<node>, pose 6)",
        ]
    );

    // Every native the compiler can emit comes from the table.
    let natives: Vec<&str> = animation_nodes().iter().filter_map(|n| n.native).collect();
    for (name, _) in &host.calls {
        assert!(natives.contains(&name.as_str()), "{name}");
    }
}

#[test]
fn a_pose_is_a_handle_at_every_layer() {
    // In the file it is `pose`; resolved it is a pose pin, not a reflected type; in the VM it
    // is a handle, and a register of one starts at the rest pose.
    assert_eq!(PinType::parse("pose").unwrap(), PinType::Pose);
    assert_eq!(PinType::Pose.to_string(), "pose");
    assert!(TypeExpr::parse("pose").is_err());
    assert!(SlotType::Pose.value().is_none());
    assert_eq!(Value::default_for_slot(&SlotType::Pose), Value::Pose(0));

    let program = built(&locomotion());
    let body = program
        .graph()
        .bodies
        .iter()
        .find(|b| b.section == ackee_graph::Section::Function("IdlePose".into()))
        .unwrap();
    assert!(body.registers.iter().any(SlotType::is_pose));
    assert!(matches!(
        &body.kind,
        ackee_graph::compile::BodyKind::Function { outputs, .. } if outputs == &[SlotType::Pose]
    ));
}

/// A graph that compiles, to break in one way per test below.
fn sound() -> GraphAsset {
    let mut asset = GraphAsset::new(GraphKind::Animation);
    asset.state_machines.push(StateMachine {
        name: "Machine".into(),
        entry: "Idle".into(),
        states: vec![State::new("Idle", "IdlePose")],
        transitions: Vec::new(),
    });
    asset.functions.push(Function {
        name: "IdlePose".into(),
        outputs: vec![Param::new("Pose", PinType::Pose)],
        flags: vec![ackee_graph::FunctionFlag::Pure],
        nodes: vec![
            Node::new(NodeId(1), "function.Entry", [0.0, 0.0]),
            Node::new(NodeId(2), "anim.Clip", [0.0, 0.0]),
            Node::new(NodeId(3), "function.Return", [0.0, 0.0]),
        ],
        links: vec![
            Link::new(
                PinRef::new(NodeId(1), "then"),
                PinRef::new(NodeId(3), "exec"),
            ),
            Link::new(
                PinRef::new(NodeId(2), "Pose"),
                PinRef::new(NodeId(3), "Pose"),
            ),
        ],
        ..Function::default()
    });
    asset.event_graphs.push(ackee_graph::EventGraph {
        name: "EventGraph".into(),
        nodes: vec![
            Node::new(NodeId(1), "event.Evaluate", [0.0, 0.0]),
            Node::new(NodeId(2), "anim.Output", [0.0, 0.0]),
        ],
        links: vec![Link::new(
            PinRef::new(NodeId(1), "then"),
            PinRef::new(NodeId(2), "exec"),
        )],
        ..Default::default()
    });
    asset
}

#[test]
fn a_sound_animation_graph_has_no_diagnostics() {
    let asset = sound();
    assert_eq!(asset.validate(), []);
    assert_eq!(errors(&asset), Vec::<String>::new());
}

#[test]
fn state_machines_are_checked_against_the_functions_they_name() {
    let messages = |change: fn(&mut GraphAsset)| -> Vec<String> {
        let mut asset = sound();
        change(&mut asset);
        asset
            .validate()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        messages(|a| a.state_machines.push(a.state_machines[0].clone())),
        ["error: state machine `Machine`: two state machines are named `Machine`"]
    );
    assert_eq!(
        messages(|a| a.state_machines[0].entry = "Walk".into()),
        ["error: state machine `Machine`: the entry state `Walk` is not one of the states"]
    );
    assert_eq!(
        messages(|a| a.state_machines[0]
            .states
            .push(State::new("Idle", "IdlePose"))),
        ["error: state machine `Machine`: two states are named `Idle`"]
    );
    assert_eq!(
        messages(|a| a.state_machines[0].states[0].pose = "Nope".into()),
        [
            "error: state machine `Machine`: state `Idle` names `Nope`, which is not a function \
             of this graph"
        ]
    );
    assert_eq!(
        messages(|a| a.functions[0]
            .inputs
            .push(Param::new("weight", TypeExpr::Simple(PropertyType::F32)))),
        [
            "error: state machine `Machine`: state `Idle` needs `IdlePose` to take nothing and \
             return one pose"
        ]
    );
    assert_eq!(
        messages(|a| a.state_machines[0]
            .transitions
            .push(Transition::new("Idle", "Walk", "IdlePose", -1.0))),
        [
            "error: state machine `Machine`: a transition's `to` names `Walk`, which is not a \
             state",
            "error: state machine `Machine`: the transition Idle -> Walk needs `IdlePose` to \
             take nothing and return one bool",
            "error: state machine `Machine`: the transition Idle -> Walk cross-fades over `-1` \
             seconds, which is not a length of time",
        ]
    );
    assert_eq!(
        messages(|a| a.state_machines[0]
            .transitions
            .push(Transition::new("Idle", "Idle", "", 0.1))),
        [
            "error: state machine `Machine`: the transition Idle -> Idle has no condition and \
             isn't automatic, so it never fires"
        ]
    );
    // An automatic transition may have none: the host fires it when the clips finish.
    let mut automatic = Transition::new("Idle", "Idle", "", 0.1);
    automatic.automatic = true;
    let mut asset = sound();
    asset.state_machines[0].transitions.push(automatic);
    assert_eq!(asset.validate(), []);

    // An inertialization says so, and one over no time is a cut, which it warns about.
    let inertialized = |duration: f32| {
        let mut transition = Transition::new("Idle", "Idle", "", duration);
        transition.automatic = true;
        transition.blend = TransitionBlend::Inertialize;
        let mut asset = sound();
        asset.state_machines[0].transitions.push(transition);
        asset
            .validate()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
    };
    assert_eq!(inertialized(0.2), Vec::<String>::new());
    assert_eq!(
        inertialized(-1.0),
        [
            "error: state machine `Machine`: the transition Idle -> Idle inertializes over `-1` seconds, which is not a length of time"
        ]
    );
    assert_eq!(
        inertialized(0.0),
        [
            "warning: state machine `Machine`: the transition Idle -> Idle inertializes over no time, which is a cut; give it a duration"
        ]
    );
}

#[test]
fn a_transition_blends_by_cross_fade_unless_it_says_inertialize() {
    let text = r#"(
    version: 1,
    kind: Animation,
    state_machines: [
        (
            name: "M",
            entry: "A",
            states: [(name: "A", pose: "P"), (name: "B", pose: "P")],
            transitions: [
                (from: "A", to: "B", condition: "C", duration: 0.2),
                (from: "B", to: "A", condition: "C", duration: 0.3, blend: inertialize),
                (from: "B", to: "A", condition: "C", duration: 0.3, blend: cross_fade),
            ],
        ),
    ],
)"#;
    let asset = GraphAsset::parse(text, Path::new("m.animgraph.ron")).unwrap();
    let blends: Vec<TransitionBlend> = asset.state_machines[0]
        .transitions
        .iter()
        .map(|t| t.blend)
        .collect();
    assert_eq!(
        blends,
        [
            TransitionBlend::CrossFade,
            TransitionBlend::Inertialize,
            TransitionBlend::CrossFade,
        ]
    );
    // Written back, a cross-fade is left out (so every file written before keeps its
    // bytes) and an inertialization is spelled out.
    let written = asset.to_ron();
    assert_eq!(written.matches("blend: inertialize").count(), 1);
    assert!(!written.contains("cross_fade"));
    assert_eq!(
        GraphAsset::parse(&written, Path::new("m.animgraph.ron")).unwrap(),
        asset
    );
    assert!(
        GraphAsset::parse(
            &text.replace("blend: inertialize", "blend: snap"),
            Path::new("m.animgraph.ron")
        )
        .is_err()
    );
}

#[test]
fn a_motion_match_node_passes_its_clips_and_trajectory_and_clips_pass_their_sync_group() {
    let mut asset = GraphAsset::new(GraphKind::Animation);
    let mut graph = ackee_graph::EventGraph {
        name: "EventGraph".into(),
        ..Default::default()
    };
    let node = |id: u32, key: &str| Node::new(NodeId(id), key, [0.0, 0.0]);
    graph.nodes = vec![
        node(1, "event.Evaluate"),
        node(2, "anim.MotionMatch"),
        node(3, "anim.Clip"),
        node(4, "anim.Blend"),
        node(5, "anim.Output"),
    ];
    graph.nodes[1].settings.insert(
        "clips".into(),
        PropertyLiteral::List(vec![
            PropertyLiteral::Text("Run".into()),
            PropertyLiteral::Map(
                [
                    ("clip".to_owned(), PropertyLiteral::Text("Stop".into())),
                    ("looping".to_owned(), PropertyLiteral::Bool(false)),
                ]
                .into_iter()
                .collect(),
            ),
        ]),
    );
    graph.nodes[1]
        .pins
        .insert("Velocity".into(), PropertyLiteral::Vector(vec![0.0, -3.0]));
    graph.nodes[2]
        .pins
        .insert("Clip".into(), PropertyLiteral::Text("Walk".into()));
    graph.nodes[2]
        .pins
        .insert("SyncGroup".into(), PropertyLiteral::Text("feet".into()));
    graph.links = vec![
        Link::new(
            PinRef::new(NodeId(1), "then"),
            PinRef::new(NodeId(5), "exec"),
        ),
        Link::new(PinRef::new(NodeId(2), "Pose"), PinRef::new(NodeId(4), "A")),
        Link::new(PinRef::new(NodeId(3), "Pose"), PinRef::new(NodeId(4), "B")),
        Link::new(
            PinRef::new(NodeId(4), "Pose"),
            PinRef::new(NodeId(5), "Pose"),
        ),
    ];
    asset.event_graphs.push(graph);
    let program = built(&asset);
    let mut instance = program.instantiate();
    let (host, result) = evaluate(&program, &mut instance, 1.0 / 60.0);
    result.unwrap();
    let without_ids: Vec<String> = host
        .transcript()
        .iter()
        .map(|call| {
            let (name, rest) = call.split_once('(').expect("a call");
            let rest = rest.split_once(", ").map_or("", |(_, rest)| rest);
            format!("{name}(<node>, {rest}")
        })
        .collect();
    assert_eq!(
        without_ids,
        [
            "anim.motion_match(<node>, [Run, Stop], [true, false], (0, -3), (0, 0), false, 0.1, 0.1, 0.2)",
            "anim.clip(<node>, Walk, 1, true, 0, feet)",
            "anim.blend(<node>, pose 1, pose 2, 0)",
            "anim.output(<node>, pose 3)",
        ]
    );

    // Its clips are a setting the panel edits; its trajectory, pins a graph wires up.
    let entry = animation_nodes()
        .iter()
        .find(|n| n.key == "anim.MotionMatch")
        .unwrap();
    assert_eq!(entry.settings[0].what, ackee_graph::SettingKind::Clips);
    assert_eq!(entry.pins[0].name, "Velocity");

    // With no clips listed (every clip the character has) it compiles all the same.
    asset.event_graphs[0].nodes[1].settings.clear();
    let output = compile(&asset);
    assert!(output.graph.is_some(), "{:#?}", support::messages(&output));
}

#[test]
fn an_animation_graph_reads_parameters_and_produces_one_pose() {
    let messages = |change: fn(&mut GraphAsset)| -> Vec<String> {
        let mut asset = sound();
        change(&mut asset);
        errors(&asset)
    };
    assert_eq!(
        messages(|a| {
            a.event_graphs[0].nodes.retain(|n| n.key != "anim.Output");
            a.event_graphs[0].links.clear();
        }),
        ["error: asset: an animation graph has exactly one Output Pose node, not 0"]
    );
    assert_eq!(
        messages(|a| {
            let node = Node::new(NodeId(9), "anim.Output", [0.0, 0.0]);
            a.event_graphs[0].nodes.push(node);
        }),
        ["error: asset: an animation graph has exactly one Output Pose node, not 2"]
    );
    // The one Output Pose has to be reachable from Evaluate, which only code generation can
    // say, so it is checked there rather than among the node checks.
    assert_eq!(
        messages(|a| a.event_graphs[0].links.clear()),
        [
            "error: event graph `EventGraph`, node 2: no execution wire reaches Output Pose, so \
             the graph produces no pose"
        ]
    );
    assert_eq!(
        messages(|a| {
            a.variables
                .push(Variable::new("gait", TypeExpr::Simple(PropertyType::F32)));
            let node = Node::new(NodeId(9), "self.set.gait", [0.0, 0.0]);
            a.event_graphs[0].nodes.push(node);
        }),
        [
            "error: event graph `EventGraph`, node 9: `gait` is a parameter of the animation \
             graph: the engine sets it, the graph reads it"
        ]
    );
    assert_eq!(
        messages(|a| {
            let node = Node::new(NodeId(9), "latent.Delay", [0.0, 0.0]);
            a.event_graphs[0].nodes.push(node);
        }),
        [
            "error: event graph `EventGraph`, node 9: an animation graph is evaluated in one \
             tick: latent nodes can't wait in one"
        ]
    );
    assert_eq!(
        messages(|a| {
            let node = Node::new(NodeId(9), "event.Tick", [0.0, 0.0]);
            a.event_graphs[0].nodes.push(node);
        }),
        [
            "error: event graph `EventGraph`, node 9: an animation graph has one event, \
             Evaluate, and no others"
        ]
    );
    assert_eq!(
        messages(|a| {
            let node = Node::new(NodeId(9), "native.log", [0.0, 0.0]);
            a.event_graphs[0].nodes.push(node);
        }),
        [
            "error: event graph `EventGraph`, node 9: `log` doesn't belong in an animation \
             graph, which only reads parameters and builds a pose"
        ]
    );
    assert_eq!(
        messages(|a| a.variables.push(Variable::new(
            "bones",
            TypeExpr::parse("array<f32>").unwrap()
        ))),
        [
            "error: variable `bones`: an animation parameter is a bool, i32, f32, vec2, vec3, \
             string or enum, not `array<f32>`"
        ]
    );
    assert_eq!(
        messages(|a| {
            let mut variable = Variable::new("gait", TypeExpr::Simple(PropertyType::F32));
            variable.flags = vec![ackee_graph::VariableFlag::Replicated];
            a.variables.push(variable);
        }),
        ["error: variable `gait`: the engine replicates an animator's parameters itself"]
    );
    assert_eq!(
        messages(|a| a.event_graphs.push(ackee_graph::EventGraph {
            name: "Second".into(),
            ..Default::default()
        })),
        ["error: asset: an animation graph has one event graph, not 2"]
    );
    assert_eq!(
        messages(|a| {
            a.event_graphs[0].nodes[1]
                .settings
                .insert("machine".into(), PropertyLiteral::Text("Nope".into()));
        }),
        Vec::<String>::new(),
        "settings of a node that doesn't read them are ignored"
    );
    assert_eq!(
        messages(|a| {
            let mut node = Node::new(NodeId(9), "anim.StateMachine", [0.0, 0.0]);
            node.settings
                .insert("machine".into(), PropertyLiteral::Text("Nope".into()));
            a.event_graphs[0].nodes.push(node);
        }),
        ["error: event graph `EventGraph`, node 9: this graph has no state machine `Nope`"]
    );
}

#[test]
fn poses_connect_only_to_poses_and_live_only_in_animation_graphs() {
    let mut asset = sound();
    asset
        .variables
        .push(Variable::new("gait", TypeExpr::Simple(PropertyType::F32)));
    asset.event_graphs[0]
        .nodes
        .push(Node::new(NodeId(3), "self.get.gait", [0.0, 0.0]));
    asset.event_graphs[0].links.push(Link::new(
        PinRef::new(NodeId(3), "Value"),
        PinRef::new(NodeId(2), "Pose"),
    ));
    assert_eq!(
        errors(&asset),
        [
            "error: event graph `EventGraph`, node 2, pin `Pose`: a pose and a `f32` don't \
             connect: a pose pin takes a pose and nothing else"
        ]
    );

    // A pose can't be written down as a value either.
    let mut literal = sound();
    literal.event_graphs[0].nodes[1]
        .pins
        .insert("Pose".into(), PropertyLiteral::Number(0.0));
    assert_eq!(
        errors(&literal),
        [
            "error: event graph `EventGraph`, node 2, pin `Pose`: a pose pin has no value: leave \
             it for the rest pose"
        ]
    );

    // And a component graph has no poses at all: not as a parameter of a function or a macro,
    // and not as a node.
    let mut component = GraphAsset::new(GraphKind::Component);
    component.functions.push(Function {
        name: "Stand".into(),
        inputs: vec![Param::new("Base", PinType::Pose)],
        outputs: vec![Param::new("Pose", PinType::Pose)],
        ..Function::default()
    });
    component.macros.push(ackee_graph::Macro {
        name: "Layer".into(),
        inputs: vec![Param::new("Base", PinType::Pose)],
        ..Default::default()
    });
    component.event_graphs.push(ackee_graph::EventGraph {
        name: "EventGraph".into(),
        nodes: vec![Node::new(NodeId(1), "anim.Clip", [0.0, 0.0])],
        ..Default::default()
    });
    assert_eq!(
        component
            .validate()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        [
            "error: function `Stand`: the input `Base` is a pose, and only an animation graph's \
             functions pass poses",
            "error: function `Stand`: the output `Pose` is a pose, and only an animation \
             graph's functions pass poses",
            "error: macro `Layer`: the input `Base` is a pose, and only an animation graph's \
             macros pass poses",
        ]
    );
    // A pose node is not a node a component graph knows.
    assert_eq!(
        component.unknown_keys(&|key| key != "anim.Clip").len(),
        1,
        "pose nodes resolve nowhere but animation graphs"
    );

    // Nor is a pose a reflected value, so it can't be a variable or an array element.
    assert!(TypeExpr::parse("pose").is_err());
    let text = "(version: 1, kind: Animation, variables: [(name: \"p\", type: \"pose\")])";
    let error = GraphAsset::parse(text, Path::new("p.animgraph.ron")).unwrap_err();
    assert!(error.to_string().contains("only a pin type"), "{error}");

    // And only an animation graph has state machines.
    let mut machines = GraphAsset::new(GraphKind::Component);
    machines.state_machines.push(StateMachine::default());
    assert!(
        machines
            .validate()
            .iter()
            .any(|d| d.to_string() == "error: asset: only an animation graph has state machines")
    );
}

#[test]
fn the_catalog_offers_pose_nodes_only_in_animation_graphs() {
    let registry = support::registry();
    let asset = locomotion();
    let section = ackee_graph::Section::EventGraph("EventGraph".into());
    let ctx = ackee_graph::GraphContext::new(&asset, &section);
    let keys: Vec<String> = registry.catalog(&ctx).into_iter().map(|e| e.key).collect();
    for entry in animation_nodes() {
        assert!(keys.contains(&entry.key.to_owned()), "{}", entry.key);
    }
    assert!(keys.contains(&"event.Evaluate".to_owned()));
    assert!(keys.contains(&"self.get.speed".to_owned()));
    // Everything an animation graph may not hold is left out.
    for hidden in [
        "event.Tick",
        "event.BeginPlay",
        "latent.Delay",
        "net.IsServer",
        "native.log",
        "self.set.speed",
        "get.Transform.translation",
    ] {
        assert!(!keys.contains(&hidden.to_owned()), "{hidden}");
    }
    // The State Machine node is offered once per machine, ready to place.
    let machines: Vec<ackee_graph::CatalogEntry> = registry
        .catalog(&ctx)
        .into_iter()
        .filter(|e| e.key == "anim.StateMachine")
        .collect();
    assert!(machines.iter().any(|e| e.settings.get("machine")
        == Some(&PropertyLiteral::Text("Locomotion".into()))));

    // A component graph is offered none of them, and keeps everything it had.
    let component = GraphAsset::new(GraphKind::Component);
    let ctx = ackee_graph::GraphContext::new(&component, &section);
    let keys: Vec<String> = registry.catalog(&ctx).into_iter().map(|e| e.key).collect();
    assert!(keys.contains(&"event.Tick".to_owned()));
    assert!(!keys.contains(&"event.Evaluate".to_owned()));
    for entry in animation_nodes() {
        assert!(!keys.contains(&entry.key.to_owned()), "{}", entry.key);
    }
}

#[test]
fn the_evaluate_event_carries_the_delta_and_fires_once() {
    let program = built(&locomotion());
    assert_eq!(program.event(&EventOp::Evaluate), Some(0));
    assert_eq!(program.graph().events.len(), 1);
    assert_eq!(program.graph().events[0].params.len(), 1);
    assert_eq!(program.graph().state_machines.len(), 1);

    // Two Evaluate nodes are one event graph too many.
    let mut asset = locomotion();
    asset.event_graphs[0]
        .nodes
        .push(Node::new(NodeId(9), "event.Evaluate", [0.0, 0.0]));
    assert_eq!(
        errors(&asset),
        [
            "error: event graph `EventGraph`, node 9: Evaluate is already handled (event graph \
             `EventGraph`, node 1)"
        ]
    );
}

#[test]
fn a_macro_instanced_twice_gives_the_host_two_nodes() {
    // A macro that plays one clip, used twice: each instance is its own clip player, so each
    // gets its own id and its own playback time. The id is hashed from the instance and the
    // node inside the macro, so it survives an unrelated edit elsewhere in the asset.
    let mut asset = sound();
    asset.macros.push(ackee_graph::Macro {
        name: "OneClip".into(),
        outputs: vec![Param::new("Pose", PinType::Pose)],
        nodes: vec![
            Node::new(NodeId(1), "anim.Clip", [0.0, 0.0]),
            Node::new(NodeId(2), "macro.Exit", [200.0, 0.0]),
        ],
        links: vec![Link::new(
            PinRef::new(NodeId(1), "Pose"),
            PinRef::new(NodeId(2), "Pose"),
        )],
        ..Default::default()
    });
    let graph = &mut asset.event_graphs[0];
    graph
        .nodes
        .push(Node::new(NodeId(3), "self.macro.OneClip", [0.0, 200.0]));
    graph
        .nodes
        .push(Node::new(NodeId(4), "self.macro.OneClip", [0.0, 300.0]));
    graph
        .nodes
        .push(Node::new(NodeId(5), "anim.Blend", [200.0, 250.0]));
    graph.links = vec![
        Link::new(
            PinRef::new(NodeId(1), "then"),
            PinRef::new(NodeId(2), "exec"),
        ),
        Link::new(PinRef::new(NodeId(3), "Pose"), PinRef::new(NodeId(5), "A")),
        Link::new(PinRef::new(NodeId(4), "Pose"), PinRef::new(NodeId(5), "B")),
        Link::new(
            PinRef::new(NodeId(5), "Pose"),
            PinRef::new(NodeId(2), "Pose"),
        ),
    ];

    let ids = |asset: &GraphAsset| -> Vec<(String, u32)> {
        let output = compile(asset);
        let graph = output
            .graph
            .clone()
            .unwrap_or_else(|| panic!("{:#?}", support::messages(&output)));
        let mut out: Vec<(String, u32)> = graph
            .anim_nodes
            .iter()
            .map(|node| {
                let inner = node
                    .origin
                    .inner
                    .map(|i| format!(".{i}"))
                    .unwrap_or_default();
                (
                    format!(
                        "{}#{}{inner}",
                        ackee_graph::Location::section(node.section.clone()),
                        node.origin.node
                    ),
                    node.id,
                )
            })
            .collect();
        out.sort();
        out
    };
    let before = ids(&asset);
    // The pose function's clip, the two macro instances' clips, the blend and the output,
    // each with its own id. A macro's node is named by the instance and its id inside.
    let names: Vec<&str> = before.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        [
            "event graph `EventGraph`#2",
            "event graph `EventGraph`#3.1",
            "event graph `EventGraph`#4.1",
            "event graph `EventGraph`#5",
            "function `IdlePose`#2",
        ]
    );

    // Adding an unrelated node changes nobody's id.
    let mut edited = asset.clone();
    edited.event_graphs[0]
        .nodes
        .push(Node::new(NodeId(9), "anim.RestPose", [0.0, 500.0]));
    assert_eq!(ids(&edited), before);
}

#[test]
fn the_debugger_stops_inside_an_animation_graph() {
    // The same debugger: a breakpoint on the Output Pose node pauses the tick, the stack names
    // where it is, the pose pin reads back as a handle, and continuing finishes the tick.
    let program = built(&locomotion());
    let mut instance = program.instantiate();
    let event = ackee_graph::Section::EventGraph("EventGraph".into());
    instance
        .debugger_mut()
        .set_breakpoint(event.clone(), NodeId(3), true);

    let mut host = Recorder::default();
    vm::fire(
        &program,
        &mut instance,
        &mut host,
        program.event(&EventOp::Evaluate).expect("Evaluate"),
        &[Value::F32(0.5)],
    )
    .unwrap();
    assert!(instance.debugger().is_some_and(|d| d.is_paused()));
    let stack = vm::paused_stack(&program, &instance).expect("a paused stack");
    assert_eq!(stack[0].section, event);
    assert_eq!(stack[0].node, NodeId(3));
    // A breakpoint stops before the node's pure inputs are evaluated, so the state machine
    // hasn't run yet and its pose pin still reads the rest pose a pose register starts at.
    assert_eq!(
        vm::pin_value(&program, &instance, &event, NodeId(2), "Pose"),
        Some(Value::Pose(0))
    );
    assert!(host.calls.iter().all(|(name, _)| name != "anim.output"));

    assert_eq!(
        vm::resume(&program, &mut instance, &mut host, vm::StepMode::Continue),
        Ok(ackee_graph::vm::Resumed::Finished)
    );
    assert_eq!(host.call("anim.output").1[1], Value::Pose(3));
    assert_eq!(
        vm::pin_value(&program, &instance, &event, NodeId(2), "Pose"),
        Some(Value::Pose(3))
    );
}
