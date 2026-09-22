//! `seasons.animgraph.ron`: the graph the islander plays.
//!
//! Two states — Idle and Walk — with a one-dimensional blend space on `speed` carrying the
//! walk, and the generated breath added over both as a layer. A walk that is a blend space
//! rather than a clip is what lets the footstep notifies come out of it: the clip that carries
//! the most weight is the clip whose events fire, so a walker slowing to a stop stops stepping
//! without anything having to be told to.
//!
//! The graph is written here rather than by hand so that the file in `samples/seasons_assets`
//! is whatever `ackee_graph` writes: the text below is parsed into a [`GraphAsset`] and the
//! asset's own `to_ron` is what lands on disk, so the committed file is canonical by
//! construction and the graph editor reopens it without reformatting it.

use std::path::Path;

use ackee_graph::{GraphAsset, NodeRegistry};

/// The file's name at the asset root; the character file names it.
pub const FILE: &str = "seasons.animgraph.ron";

/// The graph, canonical.
pub fn build() -> String {
    let asset = GraphAsset::parse(SOURCE, Path::new(FILE)).expect("the graph parses");
    let diagnostics = asset.validate();
    assert!(
        diagnostics.is_empty(),
        "{FILE} does not validate: {diagnostics:?}"
    );
    // And it compiles, here rather than the first time a scene opens.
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
        (name: "speed", type: "f32", range: Some((0.0, 3.0)), tooltip: Some("Metres a second along the path")),
        (name: "moving", type: "bool", tooltip: Some("Whether the walk is under way")),
    ],
    state_machines: [
        (
            name: "Body",
            entry: "Idle",
            states: [
                (name: "Idle", pose: "IdlePose"),
                (name: "Walk", pose: "WalkPose"),
            ],
            transitions: [
                (from: "Idle", to: "Walk", condition: "Moving", duration: 0.25),
                (from: "Walk", to: "Idle", condition: "Still", duration: 0.3),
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
                (id: 4, key: "anim.Additive", pos: (540.0, 200.0), pins: {"Weight": 0.75}),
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
            name: "WalkPose",
            outputs: [
                (name: "Pose", type: "pose"),
            ],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "self.get.speed", pos: (0.0, 220.0)),
                (id: 3, key: "anim.BlendSpace1D", pos: (240.0, 120.0), settings: {"samples": [{"clip": "Idle", "position": 0.0}, {"clip": "Walk", "position": 1.4}]}),
                (id: 4, key: "function.Return", pos: (560.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (4, "exec")),
                (from: (2, "Value"), to: (3, "X")),
                (from: (3, "Pose"), to: (4, "Pose")),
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
    ],
)
"#;
