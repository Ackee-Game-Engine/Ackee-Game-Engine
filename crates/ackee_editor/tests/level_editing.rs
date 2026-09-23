//! Level editing driven through the editor UI with synthetic input, without a GPU: the
//! clipboard, select-all, hide and show, snap to floor and the tool keys from the keyboard;
//! a rectangle dragged over the scene view; and the scene view's context menu.

use std::path::{Path, PathBuf};

use ackee_editor::{EditorApp, GizmoKind};
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::core::log::LogBuffer;
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::{Entity, World};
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
            if entry.file_name() != "saves" {
                copy_dir(&entry.path(), &target);
            }
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

struct Harness {
    context: egui::Context,
    app: EditorApp,
    frame: u32,
    /// What the last frame put on the system clipboard.
    copied: String,
}

impl Harness {
    fn new(name: &str) -> Self {
        let dir = root()
            .join("target/ackee-test-scratch/editor-ui/level")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        copy_dir(
            &root().join("samples/demo_assets"),
            &dir.join("demo_assets"),
        );
        let editor = Editor::new(
            World::new(),
            EditorOptions {
                scene: Some(dir.join("demo_assets/level.ron")),
                ..Default::default()
            },
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let context = egui::Context::default();
        ackee_editor::style(&context);
        let mut harness = Self {
            context,
            app: EditorApp::new(editor, LogBuffer::new(100)),
            frame: 0,
            copied: String::new(),
        };
        harness.run(Vec::new());
        harness
    }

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
        output.textures_delta.clear();
        for command in output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                self.copied = text;
            }
        }
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.run(vec![event(true)]);
        self.run(vec![event(false)]);
    }

    fn pointer(&mut self, pos: Pos2, button: Option<(PointerButton, bool)>) {
        let mut events = vec![Event::PointerMoved(pos)];
        if let Some((button, pressed)) = button {
            events.push(Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        self.run(events);
    }

    fn find(&self, name: &str) -> Entity {
        self.app
            .editor
            .hierarchy()
            .into_iter()
            .find(|row| row.label == name)
            .unwrap_or_else(|| panic!("no entity named {name}"))
            .entity
    }

    fn has(&self, name: &str) -> bool {
        self.app.editor.hierarchy().iter().any(|r| r.label == name)
    }

    /// Where a point in the scene is in the scene view, in points.
    fn on_screen(&self, point: Vec3) -> Pos2 {
        let [left, top, width, height] = self.app.ui.viewport_rect.expect("the view was drawn");
        let uv = self
            .app
            .editor
            .camera
            .project(point, width / height)
            .expect("in front of the camera");
        Pos2::new(left + uv.x * width, top + uv.y * height)
    }
}

#[test]
fn the_keyboard_edits_the_level() {
    let mut h = Harness::new("keys");
    let crate1 = h.find("Crate1");
    h.app.editor.select(Some(crate1));

    // Ctrl+C arrives as a copy event: the entities go to the system clipboard.
    h.run(vec![Event::Copy]);
    h.run(Vec::new());
    assert!(Editor::is_entity_clipboard(&h.copied), "{}", h.copied);
    // Ctrl+V arrives with the system clipboard's text.
    let text = h.copied.clone();
    h.run(vec![Event::Paste(text)]);
    assert!(h.has("Crate1 (2)"));
    assert_eq!(h.app.editor.selected(), [h.find("Crate1 (2)")]);
    // Text that isn't entities pastes the editor's own clipboard instead of failing.
    h.run(vec![Event::Paste("hello".into())]);
    assert!(h.has("Crate1 (3)"));
    h.run(vec![Event::Cut]);
    assert!(!h.has("Crate1 (3)"));

    h.app.editor.select(Some(crate1));
    h.key(Key::H, Modifiers::NONE);
    assert!(h.app.editor.is_hidden(crate1));
    assert!(h.app.editor.selection().is_none());
    h.key(Key::H, Modifiers::COMMAND);
    assert!(!h.app.editor.is_hidden(crate1));

    h.key(Key::A, Modifiers::COMMAND);
    assert!(
        h.app.editor.selected().len() > 20,
        "Ctrl+A selects the level"
    );
    h.key(Key::Escape, Modifiers::NONE);
    assert!(h.app.editor.selected().is_empty(), "Esc deselects");

    // End drops the selection onto what is under it.
    let crate4 = h.find("Crate4");
    let world = h.app.editor.world_transform(crate4).unwrap();
    h.app
        .editor
        .set_world_transform(
            crate4,
            ackee_engine::scene::Transform {
                translation: world.translation + Vec3::Y * 4.0,
                ..world
            },
            None,
        )
        .unwrap();
    let crate4 = h.find("Crate4");
    h.app.editor.select(Some(crate4));
    h.key(Key::End, Modifiers::NONE);
    let y = h.app.editor.world_transform(crate4).unwrap().translation.y;
    assert!((y - 0.5).abs() < 0.02, "on the floor: {y}");

    assert_eq!(h.app.ui.gizmo_kind, GizmoKind::Translate);
    h.key(Key::Space, Modifiers::NONE);
    assert_eq!(h.app.ui.gizmo_kind, GizmoKind::Rotate);

    h.key(Key::L, Modifiers::COMMAND);
    assert!(h.app.editor.is_locked(crate4), "Ctrl+L locks");
}

#[test]
fn dragging_over_the_scene_selects_what_is_inside() {
    let mut h = Harness::new("marquee");
    let crate1 = h.app.editor.world_transform(h.find("Crate1")).unwrap();
    let crate2 = h.app.editor.world_transform(h.find("Crate2")).unwrap();
    let (a, b) = (
        h.on_screen(crate1.translation),
        h.on_screen(crate2.translation),
    );
    let start = Pos2::new(a.x.min(b.x) - 6.0, a.y.min(b.y) - 6.0);
    let end = Pos2::new(a.x.max(b.x) + 6.0, a.y.max(b.y) + 6.0);
    h.pointer(start, None);
    h.pointer(start, Some((PointerButton::Primary, true)));
    h.pointer(start + (end - start) * 0.5, None);
    h.pointer(end, None);
    assert!(h.app.ui.marquee.is_some(), "a rectangle is being dragged");
    h.pointer(end, Some((PointerButton::Primary, false)));
    let mut selected: Vec<String> = h
        .app
        .editor
        .selected()
        .into_iter()
        .map(|e| {
            h.app
                .editor
                .description(e)
                .and_then(|d| d.name)
                .unwrap_or_default()
        })
        .collect();
    selected.sort();
    assert!(
        selected.contains(&"Crate1".to_owned()) && selected.contains(&"Crate2".to_owned()),
        "{selected:?}"
    );
    assert!(!selected.contains(&"Sun".to_owned()), "{selected:?}");
}

#[test]
fn right_clicking_the_scene_remembers_the_point_under_the_cursor() {
    let mut h = Harness::new("context");
    let crate1 = h.find("Crate1");
    let at = h.on_screen(h.app.editor.world_transform(crate1).unwrap().translation);
    h.pointer(at, None);
    h.pointer(at, Some((PointerButton::Secondary, true)));
    h.pointer(at, Some((PointerButton::Secondary, false)));
    h.run(Vec::new());
    let point = h
        .app
        .ui
        .context_point
        .expect("the menu knows where it was opened");
    let centre = h.app.editor.world_transform(crate1).unwrap().translation;
    assert!(
        point.distance(centre) < 1.0,
        "on the crate's surface: {point} vs {centre}"
    );
    assert_eq!(
        h.app.editor.selection(),
        Some(crate1),
        "right-clicking an entity selects it"
    );
}

#[test]
fn preferences_are_kept_with_the_project() {
    let dir = root().join("target/ackee-test-scratch/editor-ui/level/prefs");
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
    assert_eq!(
        app.ui.prefs.recent_scenes.len(),
        1,
        "the startup scene is the first recent one"
    );
    app.ui.snap.translate = 2.0;
    app.ui.show.stats = true;
    app.editor.camera.speed = 4.0;
    app.save_preferences();
    drop(app);

    let app = open();
    assert_eq!(app.ui.snap.translate, 2.0);
    assert!(app.ui.show.stats);
    assert_eq!(app.editor.camera.speed, 4.0);
}

#[test]
fn the_preferences_window_changes_nothing_by_itself() {
    let mut h = Harness::new("prefs_window");
    let camera = h.app.editor.camera;
    let prefs = h.app.ui.prefs.clone();
    h.app.ui.dialog = Some(ackee_editor::Dialog::Preferences);
    for _ in 0..30 {
        h.run(Vec::new());
    }
    assert_eq!(h.app.ui.prefs, prefs);
    assert_eq!(h.app.editor.camera, camera);
}

#[test]
fn the_measuring_tool_measures_between_two_points() {
    let mut h = Harness::new("measure");
    h.key(Key::M, Modifiers::NONE);
    assert!(h.app.ui.measure.on);
    let crate1 = h
        .app
        .editor
        .world_transform(h.find("Crate1"))
        .unwrap()
        .translation;
    let crate2 = h
        .app
        .editor
        .world_transform(h.find("Crate2"))
        .unwrap()
        .translation;
    let (a, b) = (
        h.on_screen(crate1 + Vec3::Y * 0.5),
        h.on_screen(crate2 + Vec3::Y * 0.5),
    );
    h.pointer(a, None);
    h.pointer(a, Some((PointerButton::Primary, true)));
    h.pointer(b, None);
    h.pointer(b, Some((PointerButton::Primary, false)));
    let measure = h.app.ui.measure;
    let (start, end) = (measure.start.unwrap(), measure.end.unwrap());
    // The tops of two crates 1.2 m apart.
    assert!(
        (start.distance(end) - 1.2).abs() < 0.1,
        "{start} to {end}: {}",
        start.distance(end)
    );
    assert!(
        h.app.editor.selected().is_empty(),
        "measuring doesn't select"
    );
    h.key(Key::Escape, Modifiers::NONE);
    assert!(!h.app.ui.measure.on);
}

#[test]
fn surface_snapping_puts_a_dragged_entity_on_what_is_under_the_cursor() {
    let mut h = Harness::new("surface");
    let crate4 = h.find("Crate4");
    h.app.editor.select(Some(crate4));
    h.app.ui.surface_snap = true;
    h.run(Vec::new());
    let from = h.on_screen(h.app.editor.world_transform(crate4).unwrap().translation);
    // The platform's top, 2 m up, with nothing above it.
    let target = h
        .app
        .editor
        .world_transform(h.find("Platform"))
        .unwrap()
        .translation;
    let to = h.on_screen(target + Vec3::Y);
    // Grab the gizmo's middle (it moves in the view's plane) and drag.
    h.pointer(from, None);
    h.pointer(from, None);
    h.pointer(from, Some((PointerButton::Primary, true)));
    for step in 1..=8 {
        h.pointer(from + (to - from) * (step as f32 / 8.0), None);
    }
    h.pointer(to, Some((PointerButton::Primary, false)));
    let crate4 = h.find("Crate4");
    let at = h.app.editor.world_transform(crate4).unwrap().translation;
    assert!(
        (at.y - 2.5).abs() < 0.05
            && Vec3::new(at.x - target.x, 0.0, at.z - target.z).length() < 0.6,
        "resting on the platform ({target}): {at}"
    );
    assert_eq!(h.app.editor.history().undo_label(), Some("Transform"));
}

#[test]
fn a_wireframe_view_selects_with_its_own_camera() {
    let mut h = Harness::new("panes");
    h.app.ui.layout = ackee_editor::ViewLayout::Four;
    h.run(Vec::new());
    h.run(Vec::new());
    let pane = &h.app.ui.panes[0];
    assert_eq!(pane.camera.view_angle(), ackee_editor_core::ViewAngle::Top);
    let rect = pane.view_rect.expect("drawn");
    let crate4 = h.find("Crate4");
    let at = h.app.editor.world_transform(crate4).unwrap().translation;
    let uv = pane
        .camera
        .project(at, rect.width() / rect.height())
        .unwrap();
    let pos = Pos2::new(
        rect.left() + uv.x * rect.width(),
        rect.top() + uv.y * rect.height(),
    );
    h.pointer(pos, None);
    h.pointer(pos, Some((PointerButton::Primary, true)));
    h.pointer(pos, Some((PointerButton::Primary, false)));
    assert_eq!(h.app.editor.selection(), Some(crate4));
    assert_eq!(
        h.app.editor.camera.view_angle(),
        ackee_editor_core::ViewAngle::Perspective,
        "the scene view keeps its own camera"
    );
}

#[test]
fn a_rebound_shortcut_runs_its_new_command() {
    let mut h = Harness::new("keymap");
    // Measure takes Ctrl+G from Group, as the preferences' key editor would give it.
    h.app
        .ui
        .prefs
        .keys
        .insert("Measure Tool".into(), "Ctrl+G".into());
    h.app
        .ui
        .prefs
        .keys
        .insert("Group Selection".into(), String::new());
    let crate1 = h.find("Crate1");
    h.app.editor.select(Some(crate1));
    h.key(Key::G, Modifiers::COMMAND);
    assert!(h.app.ui.measure.on, "Ctrl+G measures now");
    assert!(
        h.app.editor.hierarchy().iter().all(|r| r.label != "Group"),
        "and no longer groups"
    );
    h.key(Key::M, Modifiers::NONE);
    assert!(h.app.ui.measure.on, "M does nothing on its own now");
}
