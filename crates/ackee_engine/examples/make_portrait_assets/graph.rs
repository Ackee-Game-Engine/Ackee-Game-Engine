//! `portrait.animgraph.ron`: the graph Ada plays.
//!
//! Three states — Idle, Stroll and GetUp — with a one-dimensional blend space on `speed`
//! carrying the stroll, and the generated breath added over all three as a layer. The graph is
//! written here rather than by hand so that the file in `samples/portrait_assets` is whatever
//! `ackee_graph` writes: the text below is parsed into a [`GraphAsset`] and the asset's own
//! `to_ron` is what lands on disk, so the committed file is canonical by construction and the
//! graph editor reopens it without reformatting it.

use std::path::Path;

use ackee_graph::{GraphAsset, NodeRegistry};

/// The file's name at the asset root; the character file names it.
pub const FILE: &str = "portrait.animgraph.ron";

/// The graph, canonical.
pub fn build() -> String {
    let asset = GraphAsset::parse(SOURCE, Path::new(FILE)).expect("the graph parses");
    let diagnostics = asset.validate();
    assert!(
        diagnostics.is_empty(),
        "{FILE} does not validate: {diagnostics:?}"
    );
    // And it compiles, here rather than the first time a scene opens: a graph that does not is
    // something to fix, and the generator is where it can still be fixed cheaply.
    let output = asset.compile(&NodeRegistry::with_builtins());
    assert!(
        output.graph.is_some(),
        "{FILE} does not compile: {}",
        output
            .errors()
            .map(|error| error.to_string())
            .collect::<Vec<_>>()
            .join("; ")
    );
    asset.to_ron()
}

const SOURCE: &str = r#"(
    version: 1,
    kind: Animation,
    variables: [
        (name: "speed", type: "f32", range: Some((0.0, 2.0)), tooltip: Some("Metres a second along the path")),
        (name: "moving", type: "bool", tooltip: Some("Whether the stroll is under way")),
        (name: "getting_up", type: "bool", tooltip: Some("Set for one step when a knockdown ends")),
    ],
    state_machines: [
        (
            name: "Body",
            entry: "Idle",
            states: [
                (name: "Idle", pose: "IdlePose"),
                (name: "Stroll", pose: "StrollPose"),
                (name: "GetUp", pose: "GetUpPose"),
            ],
            transitions: [
                (from: "Idle", to: "GetUp", condition: "GettingUp", duration: 0.1, priority: 2),
                (from: "Stroll", to: "GetUp", condition: "GettingUp", duration: 0.1, priority: 2),
                (from: "Idle", to: "Stroll", condition: "Moving", duration: 0.25),
                (from: "Stroll", to: "Idle", condition: "Still", duration: 0.3),
                (from: "GetUp", to: "Idle", duration: 0.25, automatic: true),
            ],
        ),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Evaluate", pos: (0.0, 0.0)),
                (id: 2, key: "anim.StateMachine", pos: (260.0, 140.0), settings: {"machine": "Body"}),
                (id: 3, key: "anim.Clip", pos: (260.0, 340.0), pins: {"Clip": "Breathe"}),
                (id: 4, key: "anim.Additive", pos: (540.0, 200.0), pins: {"Weight": 0.85}),
                (id: 5, key: "anim.Output", pos: (820.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (5, "exec")),
                (from: (2, "Pose"), to: (4, "Base")),
                (from: (3, "Pose"), to: (4, "Additive")),
                (from: (4, "Pose"), to: (5, "Pose")),
            ],
        ),
    ],
    functions: [
        (
            name: "IdlePose",
            outputs: [
                (name: "Pose", type: "pose"),
            ],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "anim.Clip", pos: (240.0, 120.0), pins: {"Clip": "Idle"}),
                (id: 3, key: "function.Return", pos: (560.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Pose"), to: (3, "Pose")),
            ],
        ),
        (
            name: "StrollPose",
            outputs: [
                (name: "Pose", type: "pose"),
            ],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "self.get.speed", pos: (0.0, 220.0)),
                (id: 3, key: "anim.BlendSpace1D", pos: (240.0, 120.0), settings: {"samples": [{"clip": "Idle", "position": 0.0}, {"clip": "Walk", "position": 1.1}]}),
                (id: 4, key: "function.Return", pos: (560.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (4, "exec")),
                (from: (2, "Value"), to: (3, "X")),
                (from: (3, "Pose"), to: (4, "Pose")),
            ],
        ),
        (
            name: "GetUpPose",
            outputs: [
                (name: "Pose", type: "pose"),
            ],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "anim.Clip", pos: (240.0, 120.0), pins: {"Clip": "GetUpFront", "Looping": false}),
                (id: 3, key: "function.Return", pos: (560.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Pose"), to: (3, "Pose")),
            ],
        ),
        (
            name: "Moving",
            outputs: [
                (name: "Result", type: "bool"),
            ],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "self.get.moving", pos: (160.0, 120.0)),
                (id: 3, key: "function.Return", pos: (480.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Value"), to: (3, "Result")),
            ],
        ),
        (
            name: "Still",
            outputs: [
                (name: "Result", type: "bool"),
            ],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "self.get.moving", pos: (160.0, 120.0)),
                (id: 3, key: "logic.Not", pos: (320.0, 120.0)),
                (id: 4, key: "function.Return", pos: (480.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (4, "exec")),
                (from: (2, "Value"), to: (3, "Value")),
                (from: (3, "Result"), to: (4, "Result")),
            ],
        ),
        (
            name: "GettingUp",
            outputs: [
                (name: "Result", type: "bool"),
            ],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "self.get.getting_up", pos: (160.0, 120.0)),
                (id: 3, key: "function.Return", pos: (480.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Value"), to: (3, "Result")),
            ],
        ),
    ],
)
"#;
