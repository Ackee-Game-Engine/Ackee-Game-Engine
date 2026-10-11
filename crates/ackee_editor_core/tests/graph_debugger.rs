//! Phase 38d's editor half: what the editor does with the graph debugger's stops. Breakpoint
//! conditions and hit counts and data breakpoints reach every instance through
//! `GraphDebug::apply` and pause play; watches read the paused run; a graph function called
//! from Rust stops as a held stop and the call carries on; profiling adds up node times; the
//! instance filter leaves other entities alone; and everything that lasts -- breakpoint
//! options, data breakpoints, watches, bookmarks, palette favourites and open tabs -- goes
//! through `.ackee/user.ron` and comes back when the project opens again.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_editor_core::graph_debug::{
    BreakpointOptions, GraphBookmark, GraphBreakpoint, GraphDataBreakpoint, GraphHitCount,
    GraphSection, UserFile,
};
use ackee_editor_core::{Editor, EditorOptions, PlayState};
use ackee_engine::ScriptHost;
use ackee_engine::ecs::{Entity, World};
use ackee_engine::graph::vm::{StepMode, StopReason, Value};
use ackee_engine::graph::{NodeId, Section};
use ackee_engine::reflect::PropertyValue;

const FRAME: Duration = Duration::from_millis(16);

/// A counter graph: Tick adds one to `count` (node 2 sets it), and `Bump(by)` adds `by` and
/// answers the new count (its node 2 sets it).
const COUNTER: &str = r#"(
    version: 1,
    kind: Component,
    variables: [(name: "count", type: "i32")],
    event_graphs: [(
        name: "EventGraph",
        nodes: [
            (id: 1, key: "event.Tick"),
            (id: 2, key: "self.set.count"),
            (id: 3, key: "math.Add.i32", pins: {"B": 1.0}),
            (id: 4, key: "self.get.count"),
        ],
        links: [
            (from: (1, "then"), to: (2, "exec")),
            (from: (4, "Value"), to: (3, "A")),
            (from: (3, "Result"), to: (2, "Value")),
        ],
    )],
    functions: [(
        name: "Bump",
        inputs: [(name: "by", type: "i32")],
        outputs: [(name: "result", type: "i32")],
        nodes: [
            (id: 1, key: "function.Entry"),
            (id: 2, key: "self.set.count"),
            (id: 3, key: "math.Add.i32"),
            (id: 4, key: "self.get.count"),
            (id: 5, key: "function.Return"),
        ],
        links: [
            (from: (1, "then"), to: (2, "exec")),
            (from: (4, "Value"), to: (3, "A")),
            (from: (1, "by"), to: (3, "B")),
            (from: (3, "Result"), to: (2, "Value")),
            (from: (2, "then"), to: (5, "exec")),
            (from: (2, "Value"), to: (5, "result")),
        ],
    )],
)
"#;

/// A graph project with two counters.
fn project(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/graph_debugger")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("graphs")).unwrap();
    std::fs::write(dir.join("graphs/Counter.graph.ron"), COUNTER).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (name: Some("First"), components: [(type: "probe.Counter")]),
    (name: Some("Second"), components: [(type: "probe.Counter")]),
])"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("ackee.toml"),
        "[project]\nname = \"probe\"\nlanguage = \"graph\"\n\n[game]\nscene = \"level.ron\"\n\n\
         [[graphs]]\nname = \"probe\"\ndir = \"graphs\"\n",
    )
    .unwrap();
    ackee_project::normalize(&dir).unwrap()
}

fn open(project: &Path) -> Editor {
    Editor::new(
        World::new(),
        EditorOptions {
            project: Some(project.to_path_buf()),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

fn find(editor: &Editor, name: &str) -> Entity {
    editor
        .hierarchy()
        .into_iter()
        .find(|row| row.label == name)
        .unwrap_or_else(|| panic!("no entity named {name}"))
        .entity
}

fn count(editor: &mut Editor, entity: Entity) -> i32 {
    let value = editor
        .world_mut()
        .resource_scope::<ScriptHost, _>(|world, host| {
            host.get_property(world, entity, "probe.Counter", "count")
        });
    match value {
        Some(PropertyValue::I32(n)) => n,
        other => panic!("{other:?}"),
    }
}

fn set_count() -> GraphBreakpoint {
    GraphBreakpoint {
        graph: "probe.Counter".into(),
        section: GraphSection::EventGraph("EventGraph".into()),
        node: 2,
    }
}

/// Plays frames until play pauses in a graph, at most `limit`; answers how many it took.
fn until_paused(editor: &mut Editor, limit: usize) -> usize {
    for frame in 1..=limit {
        editor.update(FRAME);
        if editor.state() == PlayState::Paused {
            return frame;
        }
    }
    panic!("play never paused in {limit} frames");
}

#[test]
fn conditions_and_hit_counts_pause_play_where_they_hold() {
    let project = project("conditions");
    let mut editor = open(&project);
    let breakpoint = set_count();
    // A condition that can't be read is refused before it reaches a game.
    assert!(
        editor
            .set_graph_breakpoint_options(
                breakpoint.clone(),
                BreakpointOptions {
                    condition: Some("count >=".into()),
                    hit_count: None,
                },
            )
            .is_err()
    );
    editor
        .set_graph_breakpoint_options(
            breakpoint.clone(),
            BreakpointOptions {
                condition: Some("count >= 2".into()),
                hit_count: None,
            },
        )
        .unwrap();
    // Only the first counter is debugged, so the second never stops play.
    editor.play();
    let first = find(&editor, "First");
    let second = find(&editor, "Second");
    editor.set_graph_debug_instance(Some(first));

    // Ticks one and two reach the node with `count` at 0 and 1; the third stops.
    assert_eq!(until_paused(&mut editor, 10), 3);
    let pause = editor.graph_pause().expect("paused").clone();
    assert_eq!(pause.entity, first);
    assert_eq!(pause.type_name, "probe.Counter");
    assert_eq!(pause.stack[0].node, NodeId(2));
    assert_eq!(editor.graph_stop_reason(), Some(StopReason::Breakpoint));
    // Stopped before the node runs, so `count` is still 2; the counted hit is the one where
    // the condition held.
    assert_eq!(count(&mut editor, first), 2);
    assert_eq!(editor.graph_breakpoint_hits(&breakpoint), 1);

    // Watches read the stopped run with the VM's own maths; one that can't be read says so.
    editor
        .set_graph_watches(vec![
            "count".into(),
            "count * 10 + 1".into(),
            "count >".into(),
        ])
        .unwrap();
    let values = editor.graph_watch_values();
    assert_eq!(values[0], ("count".into(), Ok("2".into())));
    assert_eq!(values[1], ("count * 10 + 1".into(), Ok("21".into())));
    assert!(values[2].1.is_err(), "{values:?}");

    // A hit count instead: every second time the node is reached.
    editor.graph_step(StepMode::Continue);
    editor
        .set_graph_breakpoint_options(
            breakpoint.clone(),
            BreakpointOptions {
                condition: None,
                hit_count: Some(GraphHitCount::MultipleOf(2)),
            },
        )
        .unwrap();
    assert_eq!(editor.state(), PlayState::Playing);
    let before = count(&mut editor, first);
    assert_eq!(until_paused(&mut editor, 10), 2);
    assert_eq!(
        count(&mut editor, first),
        before + 1,
        "stopped on the second hit"
    );
    editor.graph_step(StepMode::Continue);
    assert_eq!(until_paused(&mut editor, 10), 2);
    // The second counter ran every frame and was never stopped.
    assert!(count(&mut editor, second) >= count(&mut editor, first));
    assert_eq!(editor.graph_pause().unwrap().entity, first);
    editor.stop();

    // The options last in the user file, and come back with the project.
    let file = UserFile::load(&project);
    assert_eq!(file.graph_breakpoints, std::slice::from_ref(&breakpoint));
    assert_eq!(
        file.graph_breakpoint_options,
        [(
            breakpoint.clone(),
            BreakpointOptions {
                condition: None,
                hit_count: Some(GraphHitCount::MultipleOf(2)),
            }
        )]
    );
    let reopened = open(&project);
    assert_eq!(
        reopened.graph_breakpoint_options(&breakpoint).hit_count,
        Some(GraphHitCount::MultipleOf(2))
    );
    assert_eq!(
        reopened.graph_watches(),
        ["count", "count * 10 + 1", "count >"]
    );
}

#[test]
fn a_data_breakpoint_stops_after_the_write_and_not_on_reads() {
    let project = project("data");
    let mut editor = open(&project);
    let data = GraphDataBreakpoint {
        graph: "probe.Counter".into(),
        variable: "count".into(),
    };
    editor.set_graph_data_breakpoint(data.clone(), true);
    editor.play();
    let first = find(&editor, "First");
    editor.set_graph_debug_instance(Some(first));
    // The first Tick reads `count` (node 4) and writes it (node 2): it stops once, after the
    // write, naming the writer, with the value already changed.
    assert_eq!(until_paused(&mut editor, 3), 1);
    let pause = editor.graph_pause().expect("paused").clone();
    assert_eq!(pause.stack[0].node, NodeId(2));
    assert_eq!(
        editor.graph_stop_reason(),
        Some(StopReason::Write {
            variable: "count".into(),
            old: Value::I32(0),
            new: Value::I32(1),
        })
    );
    assert_eq!(count(&mut editor, first), 1);
    editor.graph_step(StepMode::Continue);
    assert_eq!(until_paused(&mut editor, 3), 1);
    assert_eq!(count(&mut editor, first), 2);

    // Off, play runs on.
    editor.set_graph_data_breakpoint(data.clone(), false);
    editor.graph_step(StepMode::Continue);
    for _ in 0..3 {
        editor.update(FRAME);
    }
    assert_eq!(editor.state(), PlayState::Playing);
    editor.stop();
    assert!(UserFile::load(&project).graph_data_breakpoints.is_empty());
}

#[test]
fn a_graph_function_called_from_rust_stops_as_a_held_stop() {
    let project = project("held");
    let mut editor = open(&project);
    let in_bump = GraphBreakpoint {
        graph: "probe.Counter".into(),
        section: GraphSection::Function("Bump".into()),
        node: 2,
    };
    editor.set_graph_breakpoint(in_bump, true);
    editor.play();
    let first = find(&editor, "First");
    editor.update(FRAME);
    let before = count(&mut editor, first);
    // Rust calls the graph function and waits for its answer: the stop can't hold the frame,
    // so the run carries on and the editor keeps what it was.
    let answer = editor
        .world_mut()
        .resource_scope::<ScriptHost, _>(|world, host| {
            host.call_function(
                world,
                first,
                "probe.Counter",
                "Bump",
                &[PropertyValue::I32(5)],
            )
        })
        .unwrap();
    assert_eq!(answer, Some(PropertyValue::I32(before + 5)));
    assert_eq!(
        editor.state(),
        PlayState::Playing,
        "a held stop doesn't pause play"
    );
    let held = editor.graph_held_stops();
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(held[0].entity, first);
    assert_eq!(held[0].graph, "probe.Counter");
    assert_eq!(held[0].stop.section, Section::Function("Bump".into()));
    assert_eq!(held[0].stop.node, NodeId(2));
    assert_eq!(held[0].stop.reason, StopReason::Breakpoint);
    assert!(
        held[0]
            .stop
            .variables
            .contains(&("count".into(), Value::I32(before))),
        "{:?}",
        held[0].stop.variables
    );
    editor.clear_graph_held_stops();
    assert!(editor.graph_held_stops().is_empty());
    editor.stop();
}

#[test]
fn profiling_adds_up_each_nodes_time() {
    let project = project("profiling");
    let mut editor = open(&project);
    editor.play();
    editor.set_graph_profiling(true);
    assert!(editor.graph_profiling());
    for _ in 0..5 {
        editor.update(FRAME);
    }
    let times = editor.graph_node_times();
    let set = times
        .iter()
        .find(|(ty, section, node, _)| {
            ty == "probe.Counter"
                && *section == Section::EventGraph("EventGraph".into())
                && *node == NodeId(2)
        })
        .unwrap_or_else(|| panic!("{times:?}"));
    // Two counters, five frames each.
    assert_eq!(set.3.runs, 10);
    assert!(
        times.windows(2).all(|w| w[0].3.seconds >= w[1].3.seconds),
        "slowest first"
    );
    editor.stop();
}

#[test]
fn bookmarks_favourites_and_open_tabs_round_trip_through_the_user_file() {
    let project = project("user_file");
    let editor = open(&project);
    let bookmark = GraphBookmark {
        name: "the tick".into(),
        graph: "graphs/Counter.graph.ron".into(),
        section: GraphSection::EventGraph("EventGraph".into()),
        offset: [120.0, -40.0],
        zoom: 1.5,
    };
    editor
        .update_user_file(|file| {
            file.graph_bookmarks.push(bookmark.clone());
            file.palette_favourites.insert("math.Add.i32".into());
            file.palette_favourites.insert("event.Tick".into());
            file.open_graphs.push("graphs/Counter.graph.ron".into());
        })
        .unwrap();
    // A second editor on the project, as the next session is, reads them back, and keeps what
    // it doesn't change.
    let reopened = open(&project);
    let file = reopened.user_file();
    assert_eq!(file.graph_bookmarks, [bookmark]);
    assert_eq!(
        file.palette_favourites.iter().collect::<Vec<_>>(),
        ["event.Tick", "math.Add.i32"]
    );
    assert_eq!(file.open_graphs, ["graphs/Counter.graph.ron"]);
    reopened
        .update_user_file(|file| file.open_graphs.clear())
        .unwrap();
    let file = UserFile::load(&project);
    assert!(file.open_graphs.is_empty());
    assert_eq!(file.graph_bookmarks.len(), 1);
    assert_eq!(file.palette_favourites.len(), 2);
    // The file is RON a person can read.
    let text = std::fs::read_to_string(UserFile::path(&project)).unwrap();
    assert!(
        text.contains("the tick") && text.contains("math.Add.i32"),
        "{text}"
    );
}
