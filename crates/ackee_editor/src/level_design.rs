//! The Level Design panel (Phase 78) and its tools in the scene view: blockout shapes and
//! their cuts, the export to Blender, splines with handles, vertex paint, the scatter brush,
//! pivots, and prefabs made from (and swapped into) the level.
//!
//! The work is `ackee_editor_core`'s (`level_design`, `placement` and `prefab_edit`); this
//! is the panel's controls and what the scene view draws and takes the mouse for.

use std::path::Path;

use ackee_editor_core::level_design::PaintStroke;
use ackee_editor_core::placement::ScatterSettings;
use ackee_editor_core::{Editor, PlayState};
use ackee_engine::core::math::{Mat4, Vec3};
use ackee_engine::ecs::Entity;
use ackee_engine::scene::level_design::{
    BlockoutDesc, BlockoutOrigin, BlockoutShape, SplineAxis, SplineDesc, SplineInstancesDesc,
    SplineMeshDesc, VertexPaintDesc,
};
use egui::{Color32, Pos2, Rect, Stroke, Ui};

use crate::app::UiState;
use crate::theme;
use crate::viewport::{project_segment, to_screen, viewport_ray};

/// What the primary button does in the scene view while the panel's tool is on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LevelTool {
    /// Picking and the gizmo; a selected spline's points and handles can be dragged.
    #[default]
    Select,
    /// Paints vertex colour on the selected model.
    Paint,
    /// Scatters the chosen asset; Ctrl erases.
    Scatter,
}

/// A spline point or handle being dragged.
#[derive(Debug, Clone, Copy)]
struct SplineDrag {
    /// By scene id: each frame's edit spawns the entity again.
    id: u64,
    index: usize,
    handle: bool,
    /// The height of the horizontal plane the point slides on.
    height: f32,
}

/// The panel's state.
#[derive(Debug)]
pub struct LevelDesignPanel {
    pub tool: LevelTool,
    pub paint_color: [u8; 4],
    pub paint_radius: f32,
    pub paint_strength: f32,
    stroke: Option<PaintStroke>,
    pub scatter: ScatterSettings,
    scatter_stroke: Option<ScatterStroke>,
    drag: Option<SplineDrag>,
    strokes: u64,
    pub blender_name: String,
    pub blender_folder: String,
    pub blender_replace: bool,
    pub prefab_path: String,
    pub variant_path: String,
    pub preset_name: String,
}

#[derive(Debug, Clone)]
struct ScatterStroke {
    /// By scene id: each dab's edit spawns the group again.
    group: u64,
    dab: u64,
    last: Vec3,
    key: String,
}

impl Default for LevelDesignPanel {
    fn default() -> Self {
        Self {
            tool: LevelTool::Select,
            paint_color: [200, 60, 40, 255],
            paint_radius: 0.5,
            paint_strength: 0.5,
            stroke: None,
            scatter: ScatterSettings {
                asset: "models/cube.gltf".into(),
                ..Default::default()
            },
            scatter_stroke: None,
            drag: None,
            strokes: 0,
            blender_name: "Blockout".into(),
            blender_folder: "models/blockout".into(),
            blender_replace: false,
            prefab_path: "prefabs/blockout.ron".into(),
            variant_path: "prefabs/variant.ron".into(),
            preset_name: String::new(),
        }
    }
}

/// The shapes the panel places, with their starting sizes.
pub fn shapes() -> [BlockoutShape; 5] {
    [
        BlockoutShape::Box {
            size: [4.0, 3.0, 0.25],
        },
        BlockoutShape::Stairs {
            size: [1.5, 3.0, 4.5],
            steps: 15,
        },
        BlockoutShape::Ramp {
            size: [2.0, 1.0, 4.0],
        },
        BlockoutShape::Arch {
            size: [4.0, 3.5, 0.5],
            radius: 1.0,
            spring: 1.5,
            segments: 12,
        },
        BlockoutShape::Cylinder {
            radius: 0.5,
            height: 3.0,
            segments: 16,
        },
    ]
}

fn grid(state: &UiState) -> Option<f32> {
    state.snapping.then_some(state.snap.translate)
}

// ----- The panel ---------------------------------------------------------------------------

pub fn panel(ui: &mut Ui, editor: &mut Editor, state: &mut UiState) {
    let editing = editor.is_editing();
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.add_enabled_ui(editing, |ui| {
            blockout_controls(ui, editor, state);
            ui.separator();
            spline_controls(ui, editor, state);
            ui.separator();
            paint_controls(ui, editor, state);
            ui.separator();
            scatter_controls(ui, editor, state);
            ui.separator();
            pivot_controls(ui, editor, state);
            ui.separator();
            prefab_controls(ui, editor, state);
        });
    });
}

fn blockout_controls(ui: &mut Ui, editor: &mut Editor, state: &mut UiState) {
    ui.strong("Blockout");
    ui.horizontal_wrapped(|ui| {
        for shape in shapes() {
            if ui
                .button(shape.label())
                .on_hover_text("Place one in front of the camera (on the grid while snapping)")
                .clicked()
            {
                let at = editor.placement_point();
                let result = editor.create_blockout(shape, at, grid(state));
                state.report(result);
            }
        }
    });
    let selected_blockout = editor.selection().filter(|&e| editor.blockout(e).is_some());
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                selected_blockout.is_some(),
                egui::Button::new("Cut Doorway"),
            )
            .on_hover_text("A door-sized opening through the middle of the selected blockout")
            .clicked()
            && let Some(entity) = selected_blockout
        {
            let result = editor.cut_doorway(entity);
            state.report(result);
        }
        if ui
            .add_enabled(
                selected_blockout.is_some() && editor.selected().len() > 1,
                egui::Button::new("Subtract"),
            )
            .on_hover_text(
                "Take the other selected blockouts away from the last one selected, and \
                 delete them",
            )
            .clicked()
        {
            let result = editor.subtract_selection();
            state.report(result);
        }
    });
    let blockouts: Vec<Entity> = editor
        .selected()
        .into_iter()
        .filter(|&e| editor.blockout(e).is_some())
        .collect();
    let panel = &mut state.level_design;
    ui.horizontal(|ui| {
        ui.label("Blender");
        ui.add(egui::TextEdit::singleline(&mut panel.blender_name).desired_width(90.0))
            .on_hover_text("The model's name: send it back from Blender under the same name");
        ui.add(egui::TextEdit::singleline(&mut panel.blender_folder).desired_width(110.0))
            .on_hover_text("Where under the asset directory it is imported");
    });
    let send = ui
        .horizontal(|ui| {
            ui.checkbox(&mut panel.blender_replace, "Replace with the model");
            ui.add_enabled(!blockouts.is_empty(), egui::Button::new("Send to Blender"))
                .on_hover_text(
                    "Merge the selected blockouts into one model, kept as \
                     .ackee/livelink/<name>/<name>.glb to open in Blender, and import it \
                     through the live link. Blender's Export to Ackee under the same name \
                     replaces it with the final art.",
                )
                .clicked()
        })
        .inner;
    if send {
        let (name, folder, replace) = (
            panel.blender_name.clone(),
            panel.blender_folder.clone(),
            panel.blender_replace,
        );
        let result = editor.export_blockouts_to_blender(&blockouts, &name, &folder, replace);
        if let Some(import) = state.report(result) {
            state.notify(format!("Sent to `{}`", import.model_reference));
        }
    }
}

fn spline_controls(ui: &mut Ui, editor: &mut Editor, state: &mut UiState) {
    ui.strong("Splines");
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Spline")
            .on_hover_text("Place a spline of two points in front of the camera")
            .clicked()
        {
            let at = editor.placement_point();
            let result = editor.create_spline(at);
            state.report(result);
        }
        let spline = editor.selection().filter(|&e| editor.spline(e).is_some());
        if ui
            .add_enabled(spline.is_some(), egui::Button::new("Rebuild"))
            .on_hover_text("Bend the mesh and place the instances again")
            .clicked()
            && let Some(entity) = spline
        {
            let result = editor.rebuild_spline(entity, None);
            state.report(result);
        }
    });
    ui.label(
        "Drag a selected spline's points (squares) and handles (circles). Ctrl+click adds a \
         point at the end, Delete over a point removes it.",
    );
}

fn paint_controls(ui: &mut Ui, editor: &mut Editor, state: &mut UiState) {
    let panel = &mut state.level_design;
    ui.horizontal(|ui| {
        ui.strong("Vertex paint");
        let on = panel.tool == LevelTool::Paint;
        if ui.selectable_label(on, "Paint").clicked() {
            panel.tool = if on {
                LevelTool::Select
            } else {
                LevelTool::Paint
            };
        }
    });
    ui.horizontal(|ui| {
        ui.color_edit_button_srgba_unmultiplied(&mut panel.paint_color);
        ui.add(
            egui::DragValue::new(&mut panel.paint_radius)
                .speed(0.02)
                .range(0.01..=50.0)
                .prefix("radius "),
        );
        ui.add(egui::Slider::new(&mut panel.paint_strength, 0.0..=1.0).text("strength"));
    });
    let entity = editor.selection();
    let painted = entity.is_some_and(|e| {
        editor
            .description(e)
            .is_some_and(|d| d.vertex_paint.is_some())
    });
    let (fill, clear) = ui
        .horizontal(|ui| {
            let fill = ui
                .add_enabled(entity.is_some(), egui::Button::new("Fill"))
                .on_hover_text("Paint every vertex of the selected model")
                .clicked();
            let clear = ui
                .add_enabled(painted, egui::Button::new("Clear"))
                .clicked();
            (fill, clear)
        })
        .inner;
    let color = panel.paint_color;
    if let Some(entity) = entity {
        if fill {
            let result = editor.begin_vertex_paint(entity).and_then(|mut stroke| {
                stroke.fill(color);
                editor.commit_vertex_paint(&stroke)
            });
            state.report(result);
        } else if clear {
            let result = editor.clear_vertex_paint(entity);
            state.report(result);
        }
    }
    ui.label("Texture blends wait for Phase 74's material layers.")
        .on_hover_text("The paint section keeps room for them (ADR 0111)");
}

fn scatter_controls(ui: &mut Ui, editor: &mut Editor, state: &mut UiState) {
    let root = editor.asset_root().to_path_buf();
    let panel = &mut state.level_design;
    ui.horizontal(|ui| {
        ui.strong("Scatter");
        let on = panel.tool == LevelTool::Scatter;
        if ui
            .selectable_label(on, "Brush")
            .on_hover_text(crate::keymap::platform_text(
                "Drag in the scene view to scatter; hold Ctrl to erase",
            ))
            .clicked()
        {
            panel.tool = if on {
                LevelTool::Select
            } else {
                LevelTool::Scatter
            };
        }
    });
    let s = &mut panel.scatter;
    ui.horizontal(|ui| {
        ui.label("Asset");
        crate::inspector::asset_field(ui, &mut s.asset, &root);
    });
    egui::Grid::new("scatter settings")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            ui.label("Radius (m)");
            ui.add(
                egui::DragValue::new(&mut s.radius)
                    .speed(0.1)
                    .range(0.1..=100.0),
            );
            ui.end_row();
            ui.label("Per dab");
            ui.add(egui::DragValue::new(&mut s.count).range(1..=100));
            ui.end_row();
            ui.label("Spacing (m)");
            ui.add(
                egui::DragValue::new(&mut s.spacing)
                    .speed(0.05)
                    .range(0.0..=50.0),
            );
            ui.end_row();
            ui.label("Scale");
            ui.horizontal(|ui| {
                ui.add(
                    egui::DragValue::new(&mut s.scale[0])
                        .speed(0.01)
                        .range(0.01..=100.0),
                );
                ui.add(
                    egui::DragValue::new(&mut s.scale[1])
                        .speed(0.01)
                        .range(0.01..=100.0),
                );
            });
            ui.end_row();
            ui.label("Turn (±°)");
            ui.add(
                egui::DragValue::new(&mut s.yaw)
                    .speed(1.0)
                    .range(0.0..=180.0),
            );
            ui.end_row();
            ui.label("Align to surface");
            ui.checkbox(&mut s.align_to_normal, "");
            ui.end_row();
            ui.label("Sink (m)");
            ui.add(
                egui::DragValue::new(&mut s.sink)
                    .speed(0.01)
                    .range(0.0..=10.0),
            );
            ui.end_row();
            ui.label("Seed");
            ui.add(egui::DragValue::new(&mut s.seed));
            ui.end_row();
        });
}

fn pivot_controls(ui: &mut Ui, editor: &mut Editor, state: &mut UiState) {
    ui.strong("Pivot");
    let entity = editor.selection();
    ui.horizontal_wrapped(|ui| {
        let mut target = None;
        if ui
            .add_enabled(entity.is_some(), egui::Button::new("To bottom"))
            .on_hover_text(
                "Move the selected group's origin to the middle of the bottom of what it holds",
            )
            .clicked()
        {
            target = editor
                .selection_bounds()
                .map(|b| Vec3::new(b.center().x, b.min.y, b.center().z));
        }
        if ui
            .add_enabled(entity.is_some(), egui::Button::new("To center"))
            .clicked()
        {
            target = editor.selection_bounds().map(|b| b.center());
        }
        if ui
            .add_enabled(
                entity.is_some() && state.pivot_here.is_some(),
                egui::Button::new("To gizmo pivot"),
            )
            .on_hover_text("Where Set Pivot Here put the gizmo")
            .clicked()
        {
            target = state.pivot_here.as_ref().map(|(_, p)| *p);
        }
        if let (Some(entity), Some(point)) = (entity, target) {
            let result = editor.move_pivot(entity, point);
            state.report(result);
        }
    });
}

fn prefab_controls(ui: &mut Ui, editor: &mut Editor, state: &mut UiState) {
    ui.strong("Prefabs from the level");
    let root = editor.asset_root().to_path_buf();
    let selected = editor.selection().is_some();
    let panel = &mut state.level_design;
    ui.horizontal(|ui| {
        ui.label("Prefab");
        ui.add(egui::TextEdit::singleline(&mut panel.prefab_path).desired_width(170.0));
    });
    let prefab = root.join(&panel.prefab_path);
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(selected, egui::Button::new("Make from selection"))
            .on_hover_text("Write the selection to this prefab and put an instance in its place")
            .clicked()
        {
            let result = editor.replace_selection_with_new_prefab(&prefab);
            state.report(result);
        }
        if ui
            .add_enabled(
                selected && prefab.is_file(),
                egui::Button::new("Replace selection"),
            )
            .on_hover_text("Swap each selected entity for an instance of this prefab, in place")
            .clicked()
        {
            let result = editor.replace_selection_with_prefab(&prefab);
            state.report(result);
        }
    });
    let instance = editor
        .selection()
        .filter(|&e| editor.instance(e).is_some_and(|d| d.prefab.is_some()));
    let Some(entity) = instance else {
        ui.label("Select a prefab instance to edit its variants");
        return;
    };
    let panel = &mut state.level_design;
    ui.horizontal(|ui| {
        ui.label("Variant");
        ui.add(egui::TextEdit::singleline(&mut panel.variant_path).desired_width(170.0));
    });
    let variant = root.join(&panel.variant_path);
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Save as variant")
            .on_hover_text("Keep this instance's changes as a variant of its prefab")
            .clicked()
        {
            let result = editor.save_as_variant(entity, &variant);
            state.report(result);
        }
        if ui
            .button("Apply all")
            .on_hover_text(
                "Write every change this instance makes into the prefab or variant it uses",
            )
            .clicked()
        {
            let result = editor.apply_all_overrides(entity);
            state.report(result);
        }
    });
    let family = editor.prefab_variants(entity);
    let current = editor
        .instance(entity)
        .and_then(|d| d.prefab.clone())
        .unwrap_or_default();
    if family.len() > 1 {
        let mut chosen = current.clone();
        egui::ComboBox::from_id_salt("switch variant")
            .selected_text(&chosen)
            .show_ui(ui, |ui| {
                for v in &family {
                    ui.selectable_value(&mut chosen, v.clone(), v);
                }
            });
        if chosen != current {
            let result = editor.switch_variant(entity, &chosen);
            state.report(result);
        }
    }
}

// ----- The scene view ----------------------------------------------------------------------

/// Draws the selected splines and takes the primary button for the panel's tools and for
/// dragging spline handles. Returns whether it took the mouse this frame.
pub fn viewport(
    ui: &egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    painter: &egui::Painter,
    rect: Rect,
    hovered: bool,
) -> bool {
    if editor.state() != PlayState::Editing || state.navigation.is_some() {
        cancel(editor, state);
        return false;
    }
    let splines: Vec<Entity> = editor
        .selected()
        .into_iter()
        .filter(|&e| editor.spline(e).is_some())
        .collect();
    for &entity in &splines {
        draw_spline(painter, editor, entity, rect);
    }
    let pointer = ui.input(|i| i.pointer.hover_pos());
    match state.level_design.tool {
        LevelTool::Paint => paint(ui, editor, state, painter, rect, hovered, pointer),
        LevelTool::Scatter => scatter(ui, editor, state, painter, rect, hovered, pointer),
        LevelTool::Select => handles(ui, editor, state, rect, hovered, pointer, &splines),
    }
}

fn cancel(editor: &mut Editor, state: &mut UiState) {
    let panel = &mut state.level_design;
    panel.stroke = None;
    panel.scatter_stroke = None;
    if panel.drag.take().is_some() {
        editor.set_defer_splines(false);
    }
}

/// The points and handles of a spline in the world: (point, handle tip) per point.
fn spline_points(editor: &Editor, entity: Entity) -> Option<(Vec<(Vec3, Vec3)>, Mat4)> {
    let (curve, matrix) = editor.spline_world(entity)?;
    let points = (0..curve.points().len())
        .map(|i| {
            let p = curve.points()[i].position;
            let tip = p + curve.handle(i);
            (
                matrix.transform_point3(p.as_vec3()),
                matrix.transform_point3(tip.as_vec3()),
            )
        })
        .collect();
    Some((points, matrix))
}

fn draw_spline(painter: &egui::Painter, editor: &Editor, entity: Entity, rect: Rect) {
    let Some((curve, matrix)) = editor.spline_world(entity) else {
        return;
    };
    let line = curve.polyline(16);
    let stroke = Stroke::new(2.0, theme::ACCENT);
    for pair in line.windows(2) {
        let (a, b) = (
            matrix.transform_point3(pair[0].as_vec3()),
            matrix.transform_point3(pair[1].as_vec3()),
        );
        if let Some((p, q)) = project_segment(&editor.camera, rect, a, b) {
            painter.line_segment([p, q], stroke);
        }
    }
    let Some((points, _)) = spline_points(editor, entity) else {
        return;
    };
    let explicit = editor
        .spline(entity)
        .map(|d| {
            d.points
                .iter()
                .map(|p| p.handle.is_some())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for (i, (point, tip)) in points.iter().enumerate() {
        let handle_color = if explicit.get(i).copied().unwrap_or(false) {
            Color32::from_rgb(255, 200, 80)
        } else {
            Color32::from_gray(150)
        };
        if let Some((p, q)) = project_segment(&editor.camera, rect, *point, *tip) {
            painter.line_segment([p, q], Stroke::new(1.0, handle_color));
            painter.circle_filled(q, 4.0, handle_color);
        }
        if let Some(p) = to_screen(&editor.camera, rect, *point) {
            painter.rect_filled(
                Rect::from_center_size(p, egui::vec2(9.0, 9.0)),
                1.0,
                Color32::WHITE,
            );
        }
    }
}

/// The point or handle under the cursor, within 8 pixels.
fn under(
    editor: &Editor,
    splines: &[Entity],
    rect: Rect,
    pointer: Pos2,
) -> Option<(Entity, usize, bool, Vec3)> {
    let mut best: Option<(f32, (Entity, usize, bool, Vec3))> = None;
    for &entity in splines {
        let Some((points, _)) = spline_points(editor, entity) else {
            continue;
        };
        for (i, (point, tip)) in points.iter().enumerate() {
            for (handle, at) in [(false, *point), (true, *tip)] {
                if let Some(p) = to_screen(&editor.camera, rect, at) {
                    let d = p.distance(pointer);
                    if d < 8.0 && best.is_none_or(|b| d < b.0) {
                        best = Some((d, (entity, i, handle, at)));
                    }
                }
            }
        }
    }
    best.map(|b| b.1)
}

fn handles(
    ui: &egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    rect: Rect,
    hovered: bool,
    pointer: Option<Pos2>,
    splines: &[Entity],
) -> bool {
    let (pressed, down, ctrl, delete) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.modifiers.command,
            i.key_pressed(egui::Key::Delete),
        )
    });
    let delete = delete || crate::keymap::mac_delete_pressed(ui.ctx());
    if let Some(drag) = state.level_design.drag {
        let key = Some(format!("spline drag {}", state.level_design.strokes));
        let Some(entity) = editor.entity_with_scene_id(drag.id) else {
            cancel(editor, state);
            return false;
        };
        if !down {
            state.level_design.drag = None;
            let result = editor.rebuild_spline(entity, key);
            state.report(result);
            return true;
        }
        if let Some(pointer) = pointer {
            let ray = viewport_ray(&editor.camera, rect, pointer);
            if let Some(at) = ray.intersect_plane_y(drag.height) {
                let result = match drag.handle {
                    true => editor.set_spline_handle(entity, drag.index, Some(at), key),
                    false => editor.move_spline_point(entity, drag.index, at, key),
                };
                state.report(result);
            }
        }
        return true;
    }
    let (Some(pointer), true) = (pointer, hovered) else {
        return false;
    };
    let hit = under(editor, splines, rect, pointer);
    if let Some((entity, index, handle, at)) = hit {
        if delete && !handle {
            let result = editor.remove_spline_point(entity, index);
            state.report(result);
            return true;
        }
        if pressed && let Some(id) = editor.scene_id(entity) {
            state.level_design.strokes += 1;
            state.level_design.drag = Some(SplineDrag {
                id,
                index,
                handle,
                height: at.y,
            });
            editor.set_defer_splines(true);
        }
        return true;
    }
    if pressed
        && ctrl
        && let [entity] = splines
    {
        let ray = viewport_ray(&editor.camera, rect, pointer);
        let at = editor.point_under(&ray);
        let at = ackee_editor_core::placement::snapped(at, grid(state));
        let result = editor.add_spline_point(*entity, at, None);
        state.report(result);
        return true;
    }
    false
}

/// A ring of `radius` around `center` on the plane facing `normal`.
pub(crate) fn brush(
    painter: &egui::Painter,
    editor: &Editor,
    rect: Rect,
    center: Vec3,
    normal: Vec3,
    radius: f32,
) {
    let (u, v) = normal.normalize_or(Vec3::Y).any_orthonormal_pair();
    let ring: Vec<Vec3> = (0..=40)
        .map(|k| {
            let a = k as f32 / 40.0 * std::f32::consts::TAU;
            center + (u * a.cos() + v * a.sin()) * radius
        })
        .collect();
    for pair in ring.windows(2) {
        if let Some((p, q)) = project_segment(&editor.camera, rect, pair[0], pair[1]) {
            painter.line_segment([p, q], Stroke::new(1.5, Color32::WHITE));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint(
    ui: &egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    painter: &egui::Painter,
    rect: Rect,
    hovered: bool,
    pointer: Option<Pos2>,
) -> bool {
    let Some(entity) = editor.selection() else {
        state.level_design.stroke = None;
        return false;
    };
    let (pressed, down) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down()));
    let panel = &mut state.level_design;
    if let Some(stroke) = &panel.stroke {
        // The stroke's colours over the model while it is laid.
        for (p, c) in stroke.vertices().iter().zip(stroke.colors()) {
            if *c != [255; 4]
                && let Some(s) = to_screen(&editor.camera, rect, *p)
            {
                painter.circle_filled(
                    s,
                    2.5,
                    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], 255),
                );
            }
        }
    }
    if !down && let Some(stroke) = panel.stroke.take() {
        let result = editor.commit_vertex_paint(&stroke);
        state.report(result);
        return true;
    }
    let Some(pointer) = pointer.filter(|_| hovered || panel.stroke.is_some()) else {
        return panel.stroke.is_some();
    };
    let ray = viewport_ray(&editor.camera, rect, pointer);
    let hit = editor
        .raycast_surface(&ray, &[])
        .filter(|h| h.entity == Some(entity));
    let panel = &mut state.level_design;
    if let Some(hit) = hit {
        brush(
            painter,
            editor,
            rect,
            hit.point,
            hit.normal,
            panel.paint_radius,
        );
    }
    if pressed && panel.stroke.is_none() && hit.is_some() {
        match editor.begin_vertex_paint(entity) {
            Ok(stroke) => panel.stroke = Some(stroke),
            Err(error) => {
                state.error(error);
                return true;
            }
        }
    }
    let panel = &mut state.level_design;
    if let (Some(stroke), Some(hit)) = (&mut panel.stroke, hit) {
        stroke.dab(
            hit.point,
            panel.paint_radius,
            panel.paint_color,
            panel.paint_strength,
        );
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn scatter(
    ui: &egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    painter: &egui::Painter,
    rect: Rect,
    hovered: bool,
    pointer: Option<Pos2>,
) -> bool {
    let (pressed, down, erase) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.modifiers.command,
        )
    });
    if !down {
        state.level_design.scatter_stroke = None;
    }
    let Some(pointer) = pointer.filter(|_| hovered) else {
        return state.level_design.scatter_stroke.is_some();
    };
    let ray = viewport_ray(&editor.camera, rect, pointer);
    let Some(hit) = editor.raycast_surface(&ray, &[]) else {
        return true;
    };
    let settings = state.level_design.scatter.clone();
    brush(painter, editor, rect, hit.point, Vec3::Y, settings.radius);
    if pressed {
        match editor.scatter_group(&settings.asset).and_then(|g| {
            editor
                .scene_id(g)
                .ok_or_else(|| "the group has no id".into())
        }) {
            Ok(group) => {
                state.level_design.strokes += 1;
                state.level_design.scatter_stroke = Some(ScatterStroke {
                    group,
                    dab: state.level_design.strokes << 16,
                    last: hit.point + Vec3::splat(f32::INFINITY),
                    key: format!("scatter {}", state.level_design.strokes),
                });
            }
            Err(error) => {
                state.error(error);
                return true;
            }
        }
    }
    let Some(stroke) = state.level_design.scatter_stroke.as_mut() else {
        return true;
    };
    // A dab every half a radius of travel, so a slow stroke is not denser than a fast one.
    if stroke.last.distance(hit.point) < settings.radius * 0.5 {
        return true;
    }
    stroke.last = hit.point;
    stroke.dab += 1;
    let (group, dab, key) = (stroke.group, stroke.dab, stroke.key.clone());
    let Some(group) = editor.entity_with_scene_id(group) else {
        state.level_design.scatter_stroke = None;
        return true;
    };
    let result = match erase {
        true => editor.erase_scatter(group, hit.point, settings.radius, Some(key)),
        false => editor.scatter_dab(group, hit.point, &settings, dab, Some(key)),
    };
    state.report(result);
    true
}

// ----- The inspector's cards ---------------------------------------------------------------

/// A `blockout` section: its shape and size, origin, cuts, UV scale and collision.
pub fn blockout_ui(ui: &mut Ui, section: &mut BlockoutDesc) {
    egui::Grid::new("blockout")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            ui.label("Shape");
            let mut kind = section.shape.label();
            egui::ComboBox::from_id_salt("blockout shape")
                .selected_text(kind)
                .show_ui(ui, |ui| {
                    for shape in shapes() {
                        ui.selectable_value(&mut kind, shape.label(), shape.label());
                    }
                });
            if kind != section.shape.label()
                && let Some(shape) = shapes().into_iter().find(|s| s.label() == kind)
            {
                section.shape = shape;
            }
            ui.end_row();
            shape_rows(ui, &mut section.shape);
            ui.label("Origin");
            egui::ComboBox::from_id_salt("blockout origin")
                .selected_text(format!("{:?}", section.origin))
                .show_ui(ui, |ui| {
                    for origin in [
                        BlockoutOrigin::Bottom,
                        BlockoutOrigin::Center,
                        BlockoutOrigin::Corner,
                    ] {
                        ui.selectable_value(&mut section.origin, origin, format!("{origin:?}"));
                    }
                });
            ui.end_row();
            ui.label("UV repeats a metre");
            ui.add(
                egui::DragValue::new(&mut section.uv_scale)
                    .speed(0.01)
                    .range(0.01..=100.0),
            );
            ui.end_row();
            ui.label("Collision");
            ui.checkbox(&mut section.collision, "");
            ui.end_row();
        });
    let mut remove = None;
    for (i, cut) in section.cuts.iter_mut().enumerate() {
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(format!("Cut {}: {}", i + 1, cut.shape.label()));
            if ui.small_button("Remove").clicked() {
                remove = Some(i);
            }
        });
        egui::Grid::new(("blockout cut", i))
            .num_columns(2)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                shape_rows(ui, &mut cut.shape);
                vec3(ui, "Offset", &mut cut.offset);
                ui.label("Turn (°)");
                ui.add(egui::DragValue::new(&mut cut.yaw).speed(1.0));
                ui.end_row();
            });
    }
    if let Some(i) = remove {
        section.cuts.remove(i);
    }
    if ui.button("Add cut").clicked() {
        let [w, _, d] = section.shape.size();
        section
            .cuts
            .push(ackee_engine::scene::level_design::BlockoutCut::doorway(
                [0.0; 3],
                w.min(d),
            ));
    }
}

fn vec3(ui: &mut Ui, label: &str, value: &mut [f32; 3]) {
    ui.label(label);
    ui.horizontal(|ui| {
        for (component, axis) in value.iter_mut().zip(["X", "Y", "Z"]) {
            ui.add(
                egui::DragValue::new(component)
                    .speed(0.05)
                    .prefix(format!("{axis} "))
                    .max_decimals(3),
            );
        }
    });
    ui.end_row();
}

fn shape_rows(ui: &mut Ui, shape: &mut BlockoutShape) {
    let segments = |ui: &mut Ui, label: &str, n: &mut u32, least: u32| {
        ui.label(label);
        ui.add(egui::DragValue::new(n).range(least..=256));
        ui.end_row();
    };
    match shape {
        BlockoutShape::Box { size } | BlockoutShape::Ramp { size } => vec3(ui, "Size (m)", size),
        BlockoutShape::Stairs { size, steps } => {
            vec3(ui, "Size (m)", size);
            segments(ui, "Steps", steps, 1);
        }
        BlockoutShape::Arch {
            size,
            radius,
            spring,
            segments: n,
        } => {
            vec3(ui, "Size (m)", size);
            ui.label("Opening radius (m)");
            ui.add(egui::DragValue::new(radius).speed(0.02));
            ui.end_row();
            ui.label("Straight sides (m)");
            ui.add(egui::DragValue::new(spring).speed(0.02));
            ui.end_row();
            segments(ui, "Segments", n, 2);
        }
        BlockoutShape::Cylinder {
            radius,
            height,
            segments: n,
        } => {
            ui.label("Radius (m)");
            ui.add(egui::DragValue::new(radius).speed(0.02));
            ui.end_row();
            ui.label("Height (m)");
            ui.add(egui::DragValue::new(height).speed(0.05));
            ui.end_row();
            segments(ui, "Segments", n, 3);
        }
    }
}

/// A `spline` section: whether it closes, its points, and the mesh and instances on it.
pub fn spline_ui(ui: &mut Ui, section: &mut SplineDesc, root: &Path) {
    ui.checkbox(&mut section.closed, "Closed loop");
    ui.label(format!(
        "{} points (drag them in the scene view)",
        section.points.len()
    ));
    let mut bend = section.mesh.is_some();
    ui.checkbox(&mut bend, "Bend a mesh along it");
    match (bend, section.mesh.is_some()) {
        (true, false) => section.mesh = Some(SplineMeshDesc::default()),
        (false, true) => section.mesh = None,
        _ => {}
    }
    if let Some(mesh) = &mut section.mesh {
        egui::Grid::new("spline mesh")
            .num_columns(2)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                ui.label("Mesh");
                crate::inspector::asset_field(ui, &mut mesh.mesh, root);
                ui.end_row();
                ui.label("Along its");
                egui::ComboBox::from_id_salt("spline axis")
                    .selected_text(format!("{:?}", mesh.forward))
                    .show_ui(ui, |ui| {
                        for axis in [
                            SplineAxis::NegZ,
                            SplineAxis::Z,
                            SplineAxis::X,
                            SplineAxis::NegX,
                            SplineAxis::Y,
                            SplineAxis::NegY,
                        ] {
                            ui.selectable_value(&mut mesh.forward, axis, format!("{axis:?}"));
                        }
                    });
                ui.end_row();
                ui.label("Repeat");
                ui.checkbox(&mut mesh.repeat, "");
                ui.end_row();
                ui.label("Collision");
                ui.checkbox(&mut mesh.collision, "");
                ui.end_row();
            });
    }
    let mut place = section.instances.is_some();
    ui.checkbox(&mut place, "Place instances on it");
    match (place, section.instances.is_some()) {
        (true, false) => section.instances = Some(SplineInstancesDesc::default()),
        (false, true) => section.instances = None,
        _ => {}
    }
    if let Some(i) = &mut section.instances {
        egui::Grid::new("spline instances")
            .num_columns(2)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                ui.label("Model or prefab");
                crate::inspector::asset_field(ui, &mut i.asset, root);
                ui.end_row();
                ui.label("Spacing (m)");
                ui.add(
                    egui::DragValue::new(&mut i.spacing)
                        .speed(0.05)
                        .range(0.01..=1000.0),
                );
                ui.end_row();
                ui.label("Start, end (m)");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut i.start).speed(0.05));
                    ui.add(egui::DragValue::new(&mut i.end).speed(0.05));
                });
                ui.end_row();
                vec3(ui, "Offset (right, up, ahead)", &mut i.offset);
                ui.label("Follow the curve");
                ui.checkbox(&mut i.align, "");
                ui.end_row();
                ui.label("Turn (±°)");
                ui.add(
                    egui::DragValue::new(&mut i.yaw_jitter)
                        .speed(1.0)
                        .range(0.0..=180.0),
                );
                ui.end_row();
                ui.label("Scale");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut i.scale[0]).speed(0.01));
                    ui.add(egui::DragValue::new(&mut i.scale[1]).speed(0.01));
                });
                ui.end_row();
                ui.label("Seed");
                ui.add(egui::DragValue::new(&mut i.seed));
                ui.end_row();
            });
    }
}

/// A `vertex_paint` section: what it was painted on, and how much of it.
pub fn vertex_paint_ui(ui: &mut Ui, section: &mut VertexPaintDesc) {
    ui.label(format!("Painted on `{}`", section.source));
    let painted = section
        .colors()
        .map(|c| c.iter().filter(|c| **c != [255; 4]).count())
        .unwrap_or(0);
    ui.label(format!(
        "{painted} of {} vertices coloured (paint with the Level Design panel)",
        section.vertices
    ));
}
