//! The graph editor driven through the editor UI with synthetic input, without a GPU: open a
//! graph tab, search for a node and add it, undo, drag a node, and save.

use std::path::{Path, PathBuf};

use ackee_editor::{EditorApp, Tab};
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::core::log::LogBuffer;
use ackee_engine::ecs::World;
use ackee_engine::graph::GraphBody;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, vec2};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

struct Harness {
    context: egui::Context,
    app: EditorApp,
    frame: u32,
}

impl Harness {
    fn run(&mut self, events: Vec<Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 900.0))),
            time: Some(f64::from(self.frame) / 60.0),
            predicted_dt: 1.0 / 60.0,
            focused: true,
            events,
            ..Default::default()
        };
        self.frame += 1;
        let app = &mut self.app;
        let mut output = self.context.run_ui(input, |ui| app.ui(ui, None));
        // Nothing paints: the textures egui would upload are dropped on purpose.
        output.textures_delta.clear();
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        // The modifiers held, as egui-winit reports them before the key: what
        // `modifiers.command` reads.
        self.run(vec![Event::ModifiersChanged(modifiers), event(true)]);
        self.run(vec![event(false), Event::ModifiersChanged(Modifiers::NONE)]);
    }

    fn button(&mut self, pos: Pos2, pressed: bool) {
        self.run(vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }]);
    }
}

fn keys(app: &EditorApp, id: u32) -> Vec<String> {
    let tab = app.ui.graphs.tab(id).unwrap();
    tab.doc
        .asset()
        .bodies()
        .into_iter()
        .find(|(s, _)| s == &tab.section)
        .unwrap()
        .1
        .nodes()
        .iter()
        .map(|n| n.key.clone())
        .collect()
}

/// A graph stopping at a breakpoint brings the debugger panel forward, and a row of its call
/// stack opens the graph at the node.
#[test]
fn the_debugger_panel_follows_a_pause() {
    use ackee_editor::PendingAction;
    use ackee_editor_core::PlayState;
    use ackee_editor_core::graph_debug::{GraphBreakpoint, GraphSection};
    use ackee_engine::graph::vm::StepMode;
    use ackee_engine::graph::{NodeId, Section};

    let dir = root().join("target/ackee-test-scratch/editor-ui/debugger");
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(
        &root().join("samples/demo_assets"),
        &dir.join("demo_assets"),
    );
    copy_dir(&root().join("samples/demo_graph"), &dir.join("demo_graph"));
    let editor = Editor::new(
        World::new(),
        EditorOptions {
            project: Some(dir.join("demo_graph")),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let context = egui::Context::default();
    ackee_editor::style(&context);
    let mut h = Harness {
        context,
        app: EditorApp::new(editor, LogBuffer::new(100)),
        frame: 0,
    };
    // Closed, so the pause has to open it as well as bring it forward.
    let debugger = h
        .app
        .dock
        .find_tab(&Tab::Debugger)
        .expect("in the default layout");
    h.app.dock.remove_tab(debugger);
    h.run(Vec::new());

    h.app.editor.set_graph_breakpoint(
        GraphBreakpoint {
            graph: "demo_graph.ScoreManager".into(),
            section: GraphSection::EventGraph("EventGraph".into()),
            node: 6,
        },
        true,
    );
    h.app.editor.play();
    h.app.editor.update(std::time::Duration::from_millis(16));
    assert_eq!(h.app.editor.state(), PlayState::Paused);
    let pause = h
        .app
        .editor
        .graph_pause()
        .expect("paused in a graph")
        .clone();
    for _ in 0..3 {
        h.run(Vec::new());
    }
    assert!(
        h.app.dock.find_tab(&Tab::Debugger).is_some(),
        "the pause opened the debugger"
    );

    // What clicking the call stack's top row asks for.
    h.app.ui.pending = Some(PendingAction::ShowGraphNode {
        graph: pause.type_name.clone(),
        section: pause.stack[0].section.clone(),
        node: pause.stack[0].node,
    });
    for _ in 0..3 {
        h.run(Vec::new());
    }
    let tab = h
        .app
        .ui
        .graphs
        .tab_of_type("demo_graph.ScoreManager")
        .expect("the graph opened");
    assert_eq!(tab.section, Section::EventGraph("EventGraph".into()));
    assert!(tab.selection.contains(&NodeId(6)), "{:?}", tab.selection);

    h.app.editor.graph_step(StepMode::Continue);
    h.app.editor.set_graph_breakpoint(
        GraphBreakpoint {
            graph: "demo_graph.ScoreManager".into(),
            section: GraphSection::EventGraph("EventGraph".into()),
            node: 6,
        },
        false,
    );
    h.app.editor.stop();
}

/// The dock layout is the user's: it is saved beside the project's breakpoints and comes
/// back the next time the project opens, without the tabs that belong to a session.
#[test]
fn the_layout_is_saved_with_the_project() {
    let dir = root().join("target/ackee-test-scratch/editor-ui/layout");
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(
        &root().join("samples/demo_assets"),
        &dir.join("demo_assets"),
    );
    copy_dir(&root().join("samples/demo_graph"), &dir.join("demo_graph"));
    let open = || {
        let editor = Editor::new(
            World::new(),
            EditorOptions {
                project: Some(dir.join("demo_graph")),
                ..Default::default()
            },
        )
        .unwrap_or_else(|e| panic!("{e}"));
        EditorApp::new(editor, LogBuffer::new(100))
    };

    let mut app = open();
    assert!(
        app.dock.find_tab(&Tab::History).is_some(),
        "the default layout"
    );
    let history = app.dock.find_tab(&Tab::History).unwrap();
    app.dock.remove_tab(history);
    let graph = app.editor.graph_files()[0].1.clone();
    let id = app.open_graph(&graph).unwrap();
    app.save_layout();
    assert!(dir.join("demo_graph/.ackee/layout.ron").is_file());

    let app = open();
    assert!(
        app.dock.find_tab(&Tab::History).is_none(),
        "History stayed closed"
    );
    assert!(app.dock.find_tab(&Tab::Viewport).is_some());
    assert!(
        app.dock.find_tab(&Tab::Graph(id)).is_none(),
        "a graph tab belongs to the session that opened it"
    );
}

/// Saving a graph compiles it, and a problem's row goes to its node.
#[test]
fn saving_compiles_and_a_problem_goes_to_its_node() {
    use ackee_editor::PendingAction;

    let dir = root().join("target/ackee-test-scratch/editor-ui/problems");
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(
        &root().join("samples/demo_assets"),
        &dir.join("demo_assets"),
    );
    copy_dir(&root().join("samples/demo_graph"), &dir.join("demo_graph"));
    let editor = Editor::new(
        World::new(),
        EditorOptions {
            project: Some(dir.join("demo_graph")),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let context = egui::Context::default();
    ackee_editor::style(&context);
    let mut h = Harness {
        context,
        app: EditorApp::new(editor, LogBuffer::new(100)),
        frame: 0,
    };
    let path = h
        .app
        .editor
        .graph_files()
        .into_iter()
        .map(|(_, path)| path)
        .find(|path| path.ends_with("ScoreManager.graph.ron"))
        .unwrap();
    let id = h.app.open_graph(&path).unwrap();
    h.app.ui.graphs.save(&h.app.editor, id).unwrap();
    assert!(
        h.app
            .ui
            .graphs
            .tab(id)
            .unwrap()
            .diagnostics
            .iter()
            .all(|d| !d.is_error()),
        "the demo's graph compiles"
    );

    // Bring the problems panel forward and draw it, then go where a row would.
    h.app.ui.pending = Some(PendingAction::ShowTab(Tab::Problems));
    h.run(Vec::new());
    h.run(Vec::new());
    let section = h.app.ui.graphs.tab(id).unwrap().section.clone();
    h.app.ui.pending = Some(PendingAction::FocusGraphNode {
        tab: id,
        section,
        node: Some(ackee_engine::graph::NodeId(4)),
    });
    h.run(Vec::new());
    let tab = h.app.ui.graphs.tab(id).unwrap();
    assert!(tab.selection.contains(&ackee_engine::graph::NodeId(4)));
}

#[test]
fn graphs_edit_through_the_editor_ui() {
    let dir = root().join("target/ackee-test-scratch/editor-ui/graph");
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(
        &root().join("samples/demo_assets"),
        &dir.join("demo_assets"),
    );
    copy_dir(&root().join("samples/demo_graph"), &dir.join("demo_graph"));
    let editor = Editor::new(
        World::new(),
        EditorOptions {
            project: Some(dir.join("demo_graph")),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let context = egui::Context::default();
    ackee_editor::style(&context);
    let mut h = Harness {
        context,
        app: EditorApp::new(editor, LogBuffer::new(100)),
        frame: 0,
    };

    // The project's graphs are listed, and one opens in a tab.
    let files = h.app.editor.graph_files();
    assert_eq!(files.len(), 4, "{files:?}");
    let path = files
        .iter()
        .find(|(_, p)| p.ends_with("ScoreManager.graph.ron"))
        .unwrap()
        .1
        .clone();
    let id = h.app.open_graph(&path).unwrap();
    assert_eq!(h.app.open_graph(&path), Some(id), "a graph opens once");
    assert!(h.app.dock.find_tab(&Tab::Graph(id)).is_some());
    for _ in 0..3 {
        h.run(Vec::new());
    }
    let tab = h.app.ui.graphs.tab(id).unwrap();
    assert_eq!(tab.type_name.as_deref(), Some("demo_graph.ScoreManager"));
    let rect = tab.canvas_rect();
    assert!(rect.width() > 300.0 && rect.height() > 200.0, "{rect:?}");
    let before = keys(&h.app, id);

    // Space over the canvas opens the node search; typing and Enter add the best match.
    let empty = rect.right_bottom() - vec2(40.0, 40.0);
    h.run(vec![Event::PointerMoved(empty)]);
    h.key(Key::Space, Modifiers::NONE);
    assert!(h.app.ui.graphs.tab(id).unwrap().is_searching());
    h.run(vec![Event::Text("native.log".into())]);
    h.key(Key::Enter, Modifiers::NONE);
    let after = keys(&h.app, id);
    assert_eq!(after.len(), before.len() + 1);
    assert_eq!(after.last().map(String::as_str), Some("native.log"));
    assert!(h.app.ui.graphs.tab(id).unwrap().doc.is_dirty());

    // Ctrl+Z in the graph tab undoes the graph, not the scene.
    h.key(Key::Z, Modifiers::COMMAND);
    assert_eq!(keys(&h.app, id), before);

    // Dragging a node's header moves it.
    let (tick, tick_pos) = {
        let tab = h.app.ui.graphs.tab(id).unwrap();
        let node = tab
            .doc
            .asset()
            .event_graph("EventGraph")
            .unwrap()
            .nodes()
            .iter()
            .find(|n| n.key == "event.Tick")
            .unwrap()
            .clone();
        (
            node.id,
            tab.to_screen([node.pos[0] + 60.0, node.pos[1] + 10.0]),
        )
    };
    let zoom = h.app.ui.graphs.tab(id).unwrap().view.zoom;
    h.run(vec![Event::PointerMoved(tick_pos)]);
    h.button(tick_pos, true);
    for step in 1..=5 {
        h.run(vec![Event::PointerMoved(
            tick_pos + vec2(20.0 * step as f32, 0.0),
        )]);
    }
    h.button(tick_pos + vec2(100.0, 0.0), false);
    let tab = h.app.ui.graphs.tab(id).unwrap();
    let moved = tab
        .doc
        .asset()
        .event_graph("EventGraph")
        .unwrap()
        .node(tick)
        .unwrap()
        .pos;
    let original = ackee_engine::graph::GraphAsset::load(&path).unwrap();
    let start = original
        .event_graph("EventGraph")
        .unwrap()
        .node(tick)
        .unwrap()
        .pos;
    assert!(
        (moved[0] - start[0] - 100.0 / zoom).abs() < 2.0 / zoom,
        "moved from {start:?} to {moved:?} at zoom {zoom}"
    );
    assert!(tab.selection.contains(&tick));

    // Ctrl+D duplicates the selection beside it (Phase 38c) and selects the copy; Ctrl+Z takes
    // it away again in one step.
    let count = keys(&h.app, id).len();
    h.run(vec![Event::PointerMoved(empty)]);
    h.key(Key::D, Modifiers::COMMAND);
    let duplicated = keys(&h.app, id);
    assert_eq!(duplicated.len(), count + 1, "{duplicated:?}");
    assert_eq!(duplicated.last().map(String::as_str), Some("event.Tick"));
    let tab = h.app.ui.graphs.tab(id).unwrap();
    assert!(
        !tab.selection.contains(&tick) && tab.selection.len() == 1,
        "the copy is selected, not the original"
    );
    h.key(Key::Z, Modifiers::COMMAND);
    assert_eq!(keys(&h.app, id).len(), count);

    // Ctrl+S saves the graph file.
    h.key(Key::S, Modifiers::COMMAND);
    let tab = h.app.ui.graphs.tab(id).unwrap();
    assert!(!tab.doc.is_dirty());
    assert_eq!(
        &ackee_engine::graph::GraphAsset::load(&path).unwrap(),
        tab.doc.asset()
    );
}
