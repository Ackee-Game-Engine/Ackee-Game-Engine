//! The scene view: the rendered scene, camera navigation, picking, the transform gizmo,
//! overlays (grid, selection bounds, camera and light markers, light ranges and cones, light
//! probe volumes) and asset drops.

use std::path::PathBuf;

use ackee_editor_core::gizmos::GizmoShape;
use ackee_editor_core::picking::Ray;
use ackee_editor_core::{Editor, EditorCamera, EntityKind, PlayState};
use ackee_engine::core::math::{Mat4, Vec2, Vec3};
use ackee_engine::scene::Transform;
use egui::{Color32, PointerButton, Pos2, Rect, Stroke};
use transform_gizmo_egui::math::{DMat4, DQuat, DVec3};
use transform_gizmo_egui::{GizmoConfig, GizmoExt, GizmoMode, GizmoOrientation, GizmoVisuals};

use crate::app::{GizmoKind, UiState, ViewCamera};
use crate::theme;

/// Dragged from the content browser.
#[derive(Debug, Clone)]
pub struct AssetPayload(pub PathBuf);

/// A camera navigation drag in progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Navigation {
    Look,
    Pan,
    Orbit,
}

/// The strip above the view: which camera it shows, how it is shaded, and what is drawn
/// over it. These belong to the view, so they live on it rather than in the toolbar.
fn header(ui: &mut egui::Ui, state: &mut UiState, strip: Rect) {
    use crate::icons::Icon;
    use crate::widgets;
    ui.painter().rect_filled(strip, 0.0, theme::PANEL);
    ui.painter().hline(
        strip.x_range(),
        strip.bottom() - 0.5,
        Stroke::new(1.0, theme::LINE_DARK),
    );
    let mut ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(strip.shrink2(egui::vec2(8.0, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let ui = &mut ui;
    widgets::icon_toggle(
        ui,
        &mut state.collider_handles,
        Icon::Capsule,
        "The scale tool resizes the selection's collider shape instead of the entity",
    );
    widgets::icon_toggle(
        ui,
        &mut state.physics_debug,
        Icon::Physics,
        "Draw collider shapes, joints and contacts",
    );
    egui::ComboBox::from_id_salt("debug_view")
        .selected_text(state.debug_view.label())
        .show_ui(ui, |ui| {
            for view in ackee_engine::render::DebugView::ALL {
                ui.selectable_value(&mut state.debug_view, view, view.label());
            }
        })
        .response
        .on_hover_text(
            "Albedo, normals, how many lights shade each cluster, shadow cascades, overdraw, \
             the voxel clipmap, the dynamic probes, the traced reflections and how far their \
             rays went, the meshlets the GPU draws, or what the depth pyramid culled",
        );
    // Right to left: Game is laid out first so Scene reads first.
    widgets::segmented(
        ui,
        &mut state.view,
        &[(ViewCamera::Game, "Game"), (ViewCamera::Scene, "Scene")],
    );
}

pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState) {
    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, egui::Sense::hover());
    let strip = Rect::from_min_size(full.min, egui::vec2(full.width(), theme::STRIP));
    header(ui, state, strip);
    let rect = Rect::from_min_max(egui::pos2(full.left(), strip.bottom()), full.max);
    let pixels_per_point = ui.ctx().pixels_per_point();
    state.viewport_pixels = Some([
        (rect.width() * pixels_per_point).round().max(1.0) as u32,
        (rect.height() * pixels_per_point).round().max(1.0) as u32,
    ]);
    state.viewport_rect = Some([
        rect.left() * pixels_per_point,
        rect.top() * pixels_per_point,
        rect.width() * pixels_per_point,
        rect.height() * pixels_per_point,
    ]);
    let painter = ui.painter_at(rect);
    match state.viewport_texture {
        Some(texture) => {
            painter.image(
                texture,
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            painter.rect_filled(rect, 0.0, theme::INSET);
        }
    }

    // The running game wears the play color around its view.
    if !editor.is_editing() {
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(2.0, theme::STOP),
            egui::StrokeKind::Inside,
        );
    }

    let game_view = state.view == ViewCamera::Game;
    let hovered = ui.rect_contains_pointer(rect);
    let aspect = rect.width() / rect.height().max(1.0);

    if game_view {
        let text = match (editor.has_game_camera(), editor.state()) {
            (true, PlayState::Editing) => "Game view (press Play to run)",
            (true, _) => "",
            (false, _) => "The scene has no active camera",
        };
        overlay_text(&painter, rect, text);
        if let Some(server) = editor.net_stats().first() {
            crate::network::draw_overlay(&painter, rect, server);
        }
        if editor.state() == PlayState::Playing
            && hovered
            && ui.input(|i| i.pointer.primary_pressed())
        {
            state.game_has_focus = true;
            editor.focus_play_client(None);
        }
        handle_drop(ui, editor, state, rect, hovered, aspect);
        return;
    }

    navigate(ui, editor, state, rect, hovered);
    draw_grid(&painter, &editor.camera, rect);
    draw_day_arc(&painter, editor, state, rect);
    draw_markers(&painter, editor, rect);
    for entity in editor.selected() {
        draw_selection(&painter, editor, entity, rect);
        draw_light_gizmos(&painter, editor, entity, rect);
        draw_character_gizmos(&painter, editor, state, entity, rect);
    }
    if let Some(preview) = &state.ragdoll_preview {
        let stroke = Stroke::new(1.5, theme::gizmo::PREVIEW);
        for line in &preview.lines {
            if let Some((p, q)) = project_segment(&editor.camera, rect, line.from, line.to) {
                painter.line_segment([p, q], stroke);
            }
        }
    }

    // Terrain brushes take the primary button over the terrain they edit.
    let brushing = crate::terrain::viewport(ui, editor, state, &painter, rect, hovered);
    let over_gizmo = state.gizmo.is_focused() && editor.selection().is_some();
    let gizmo_used = !brushing && gizmo(ui, editor, state, rect);

    if hovered
        && !brushing
        && !gizmo_used
        && state.navigation.is_none()
        && ui.input(|i| i.pointer.primary_clicked() && !i.modifiers.alt)
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
    {
        let ray = viewport_ray(&editor.camera, rect, pos);
        let picked = editor.pick(&ray);
        match picked {
            Some(entity) if ui.input(|i| i.modifiers.command) => editor.toggle_selected(entity),
            // Shift+click adds without taking away.
            Some(entity) if ui.input(|i| i.modifiers.shift) => {
                let mut selection = editor.selected();
                selection.push(entity);
                editor.set_selection(selection);
            }
            _ => editor.select(picked),
        }
        if editor.state() == PlayState::Playing {
            state.game_has_focus = false;
        }
    }
    marquee(
        ui,
        editor,
        state,
        rect,
        hovered && !brushing && !gizmo_used && !over_gizmo,
    );
    context_menu(ui, editor, state, rect);

    handle_drop(ui, editor, state, rect, hovered, aspect);
    overlay_text(
        &painter,
        rect,
        "RMB fly    MMB pan    Alt+LMB orbit    Wheel zoom    F frame    Drag to select",
    );
}

/// Selecting by dragging a rectangle over empty space: what is inside replaces the
/// selection, or joins it with Shift or Ctrl held.
fn marquee(ui: &egui::Ui, editor: &mut Editor, state: &mut UiState, rect: Rect, can_start: bool) {
    if can_start
        && state.marquee.is_none()
        && state.navigation.is_none()
        && ui.input(|i| i.pointer.primary_pressed() && !i.modifiers.alt)
    {
        state.marquee = ui.input(|i| i.pointer.press_origin());
    }
    let Some(start) = state.marquee else {
        return;
    };
    let current = ui
        .input(|i| i.pointer.interact_pos())
        .unwrap_or(start)
        .clamp(rect.min, rect.max);
    let dragged = (current - start).length() > 4.0;
    if ui.input(|i| i.pointer.primary_down()) {
        if dragged {
            let area = Rect::from_two_pos(start, current);
            let painter = ui.painter_at(rect);
            painter.rect_filled(area, 0.0, theme::ACCENT.gamma_multiply(0.12));
            painter.rect_stroke(
                area,
                0.0,
                Stroke::new(1.0, theme::ACCENT),
                egui::StrokeKind::Inside,
            );
        }
        return;
    }
    state.marquee = None;
    if !dragged {
        return;
    }
    let to_uv = |p: Pos2| {
        Vec2::new(
            (p.x - rect.left()) / rect.width().max(1.0),
            (p.y - rect.top()) / rect.height().max(1.0),
        )
    };
    let aspect = rect.width() / rect.height().max(1.0);
    let found = editor.entities_in_rect(aspect, to_uv(start), to_uv(current));
    let modifiers = ui.input(|i| i.modifiers);
    if modifiers.shift || modifiers.command {
        let mut selection = editor.selected();
        selection.extend(found);
        editor.set_selection(selection);
    } else {
        editor.set_selection(found);
    }
}

/// Right-clicking the scene (without turning the view) opens a menu for the selection and
/// for the point under the cursor: create or paste there, the clipboard, hiding and locking,
/// snapping to the floor.
fn context_menu(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, rect: Rect) {
    let response = ui.interact(rect, ui.id().with("scene_context"), egui::Sense::click());
    if response.secondary_clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let ray = viewport_ray(&editor.camera, rect, pos);
        state.context_point = Some(editor.point_under(&ray));
        // The entity under the cursor is what the menu is about, as it is in the hierarchy.
        if let Some(entity) = editor.pick(&ray)
            && !editor.is_selected(entity)
        {
            editor.select(Some(entity));
        }
    }
    response.context_menu(|ui| {
        let editing = editor.is_editing();
        let here = state.context_point;
        ui.add_enabled_ui(editing, |ui| {
            ui.menu_button("Create Here", |ui| {
                for preset in ackee_editor_core::Preset::ALL {
                    if ui.button(preset.label()).clicked() {
                        let mut desc = preset.entity();
                        if let Some(here) = here {
                            let offset = Vec3::from(desc.transform.translation);
                            desc.transform.translation = (here + offset).to_array();
                        }
                        let result = editor.create(desc, &format!("Create {}", preset.label()));
                        state.report(result);
                        ui.close();
                    }
                }
            });
        });
        ui.separator();
        crate::level::clipboard_items(ui, editor, state, here);
        let selected = editor.selection().is_some();
        if ui
            .add_enabled(
                editing && selected,
                egui::Button::new("Duplicate").shortcut_text("Ctrl+D"),
            )
            .clicked()
        {
            let result = editor.duplicate_selection();
            state.report(result);
            ui.close();
        }
        if ui
            .add_enabled(
                editing && selected,
                egui::Button::new("Delete").shortcut_text("Del"),
            )
            .clicked()
        {
            let result = editor.delete_selection();
            state.report(result);
            ui.close();
        }
        ui.separator();
        ui.menu_button("Select", |ui| crate::level::select_menu(ui, editor));
        crate::level::entity_menu(ui, editor, state);
    });
}

fn overlay_text(painter: &egui::Painter, rect: Rect, text: &str) {
    if text.is_empty() {
        return;
    }
    let galley = painter.layout_no_wrap(
        text.to_owned(),
        egui::FontId::proportional(11.5),
        theme::TEXT_SECONDARY,
    );
    let pill = Rect::from_min_size(
        egui::pos2(
            rect.left() + 10.0,
            rect.bottom() - 10.0 - galley.size().y - 10.0,
        ),
        galley.size() + egui::vec2(18.0, 10.0),
    );
    painter.rect_filled(pill, 5.0, theme::WINDOW.gamma_multiply(0.78));
    painter.galley(
        pill.min + egui::vec2(9.0, 5.0),
        galley,
        theme::TEXT_SECONDARY,
    );
}

pub(crate) fn viewport_ray(camera: &EditorCamera, rect: Rect, pos: Pos2) -> Ray {
    let uv = Vec2::new(
        (pos.x - rect.left()) / rect.width().max(1.0),
        (pos.y - rect.top()) / rect.height().max(1.0),
    );
    camera.ray(uv, rect.width() / rect.height().max(1.0))
}

fn navigate(ui: &egui::Ui, editor: &mut Editor, state: &mut UiState, rect: Rect, hovered: bool) {
    let input = ui.input(|i| i.clone());
    let pointer = &input.pointer;
    if hovered && state.navigation.is_none() {
        state.navigation = if pointer.button_pressed(PointerButton::Secondary) {
            Some(Navigation::Look)
        } else if pointer.button_pressed(PointerButton::Middle) {
            Some(Navigation::Pan)
        } else if pointer.button_pressed(PointerButton::Primary)
            && input.modifiers.alt
            // Alt-dragging a gizmo handle copies the selection instead.
            && !(state.gizmo.is_focused() && editor.selection().is_some())
        {
            Some(Navigation::Orbit)
        } else {
            None
        };
    }
    let delta = pointer.delta();
    let delta = Vec2::new(delta.x, delta.y);
    match state.navigation {
        Some(Navigation::Look) if pointer.secondary_down() => {
            editor.camera.look(delta);
            let speed = editor.camera.distance.clamp(2.0, 60.0)
                * if input.modifiers.shift { 3.0 } else { 1.0 }
                * input.stable_dt.min(0.1);
            let axis = |positive: egui::Key, negative: egui::Key| {
                f32::from(u8::from(input.key_down(positive)))
                    - f32::from(u8::from(input.key_down(negative)))
            };
            let fly = Vec3::new(
                axis(egui::Key::D, egui::Key::A),
                axis(egui::Key::E, egui::Key::Q),
                axis(egui::Key::W, egui::Key::S),
            );
            if fly != Vec3::ZERO {
                editor.camera.fly(fly * speed);
                ui.ctx().request_repaint();
            }
        }
        Some(Navigation::Pan) if pointer.middle_down() => editor.camera.pan(delta, rect.height()),
        Some(Navigation::Orbit) if pointer.primary_down() => editor.camera.orbit(delta),
        Some(_) => state.navigation = None,
        None => {}
    }
    if hovered {
        let scroll = input.smooth_scroll_delta.y;
        if scroll != 0.0 {
            editor.camera.zoom(scroll / 60.0);
        }
    }
}

fn to_dmat4(matrix: Mat4) -> DMat4 {
    DMat4::from_cols_array(&matrix.to_cols_array().map(f64::from))
}

/// Shows the transform gizmo on the selection. Returns whether the pointer is using it.
///
/// The gizmo sits on the primary entity and moves every selected entity that isn't locked,
/// as a group around it. Alt-dragging copies the selection first and moves the copies.
fn gizmo(ui: &egui::Ui, editor: &mut Editor, state: &mut UiState, rect: Rect) -> bool {
    if !ui.input(|i| i.pointer.primary_down()) {
        state.gizmo_dragging = false;
    }
    let (Some(entity), true) = (editor.selection(), state.navigation.is_none()) else {
        return false;
    };
    if editor.is_locked(entity) {
        return false;
    }
    let Some(transform) = editor.world_transform(entity) else {
        return false;
    };
    let camera = editor.camera;
    let aspect = rect.width() / rect.height().max(1.0);
    // The gizmo expects an OpenGL-style depth range; screen positions are the same.
    let projection = ackee_engine::core::math::camera::rh::proj::opengl::perspective(
        camera.fov_y_degrees.to_radians(),
        aspect,
        camera.near,
        camera.far,
    );
    let snapping = state.snapping || ui.input(|i| i.modifiers.command);
    state.gizmo.update_config(GizmoConfig {
        view_matrix: to_dmat4(camera.view()).into(),
        projection_matrix: to_dmat4(projection).into(),
        viewport: rect,
        modes: match state.gizmo_kind {
            GizmoKind::Translate => GizmoMode::all_translate(),
            GizmoKind::Rotate => GizmoMode::all_rotate(),
            GizmoKind::Scale => GizmoMode::all_scale(),
        },
        orientation: if state.gizmo_local {
            GizmoOrientation::Local
        } else {
            GizmoOrientation::Global
        },
        snapping,
        snap_distance: state.snap.translate,
        snap_angle: state.snap.rotate.to_radians(),
        snap_scale: state.snap.scale,
        visuals: GizmoVisuals {
            gizmo_size: 90.0,
            stroke_width: 3.0,
            ..Default::default()
        },
        pixels_per_point: ui.ctx().pixels_per_point(),
        ..*state.gizmo.config()
    });
    let target = transform_gizmo_egui::math::Transform::from_scale_rotation_translation(
        DVec3::from_array(transform.scale.to_array().map(f64::from)),
        DQuat::from_array(transform.rotation.to_array().map(f64::from)),
        DVec3::from_array(transform.translation.to_array().map(f64::from)),
    );
    // With collider handles on, the scale tool resizes the collider's shape instead.
    let collider_handles = state.collider_handles
        && state.gizmo_kind == GizmoKind::Scale
        && editor.is_editing()
        && editor
            .description(entity)
            .is_some_and(|d| d.collider.is_some());
    if let Some((_, updated)) = state.gizmo.interact(ui, &[target])
        && let Some(updated) = updated.first()
    {
        let starting = !state.gizmo_dragging;
        state.gizmo_dragging = true;
        if starting && !collider_handles && editor.is_editing() && ui.input(|i| i.modifiers.alt) {
            // The copies take the selection and are what the rest of the drag moves.
            if let Err(error) = editor.duplicate_selection() {
                state.error(error);
                return true;
            }
        }
        let scale = DVec3::from(updated.scale);
        if collider_handles {
            let ratio = Vec3::new(
                (scale.x / f64::from(transform.scale.x.max(1e-6))) as f32,
                (scale.y / f64::from(transform.scale.y.max(1e-6))) as f32,
                (scale.z / f64::from(transform.scale.z.max(1e-6))) as f32,
            );
            let result = editor.modify(entity, "Collider handles", Some("collider".into()), |d| {
                if let Some(collider) = &mut d.collider {
                    ackee_editor_core::gizmos::scale_shape(&mut collider.shape, ratio);
                }
            });
            state.report(result);
            return true;
        }
        let rotation = DQuat::from(updated.rotation);
        let translation = DVec3::from(updated.translation);
        let moved = Transform {
            translation: Vec3::new(
                translation.x as f32,
                translation.y as f32,
                translation.z as f32,
            ),
            rotation: ackee_engine::core::math::Quat::from_xyzw(
                rotation.x as f32,
                rotation.y as f32,
                rotation.z as f32,
                rotation.w as f32,
            ),
            scale: Vec3::new(scale.x as f32, scale.y as f32, scale.z as f32),
        };
        let result = if editor.movable_selection().len() > 1 {
            editor.transform_selection(&transform, &moved, Some("gizmo".into()))
        } else {
            let primary = editor.selection().unwrap_or(entity);
            editor.set_world_transform(primary, moved, Some("gizmo".into()))
        };
        state.report(result);
        return true;
    }
    state.gizmo.is_focused()
}

/// Projects a world-space segment into the viewport, clipped against the near plane.
pub(crate) fn project_segment(
    camera: &EditorCamera,
    rect: Rect,
    a: Vec3,
    b: Vec3,
) -> Option<(Pos2, Pos2)> {
    let view = camera.view();
    let (mut a, mut b) = (view.transform_point3(a), view.transform_point3(b));
    let near = -camera.near * 1.01;
    if a.z > near && b.z > near {
        return None;
    }
    if a.z > near {
        a = b + (a - b) * ((near - b.z) / (a.z - b.z));
    } else if b.z > near {
        b = a + (b - a) * ((near - a.z) / (b.z - a.z));
    }
    let projection = camera.projection(rect.width() / rect.height().max(1.0));
    let to_screen = |p: Vec3| {
        let ndc = projection.project_point3(p);
        Pos2::new(
            rect.left() + (ndc.x + 1.0) * 0.5 * rect.width(),
            rect.top() + (1.0 - ndc.y) * 0.5 * rect.height(),
        )
    };
    Some((to_screen(a), to_screen(b)))
}

fn draw_grid(painter: &egui::Painter, camera: &EditorCamera, rect: Rect) {
    let extent = 50;
    for i in -extent..=extent {
        let major = i % 10 == 0;
        let alpha = if i == 0 {
            0
        } else if major {
            60
        } else {
            22
        };
        if alpha == 0 {
            continue;
        }
        let stroke = Stroke::new(1.0, Color32::from_white_alpha(alpha));
        let (f, e) = (i as f32, extent as f32);
        for (a, b) in [
            (Vec3::new(f, 0.0, -e), Vec3::new(f, 0.0, e)),
            (Vec3::new(-e, 0.0, f), Vec3::new(e, 0.0, f)),
        ] {
            if let Some((p, q)) = project_segment(camera, rect, a, b) {
                painter.line_segment([p, q], stroke);
            }
        }
    }
    let e = extent as f32;
    for (axis, color) in [(Vec3::X, theme::AXIS_X), (Vec3::Z, theme::AXIS_Z)] {
        if let Some((p, q)) = project_segment(camera, rect, -axis * e, axis * e) {
            painter.line_segment([p, q], Stroke::new(1.5, color.gamma_multiply(0.8)));
        }
    }
}

fn draw_markers(painter: &egui::Painter, editor: &Editor, rect: Rect) {
    let aspect = rect.width() / rect.height().max(1.0);
    for (entity, transform, kind) in editor.markers() {
        if editor.is_hidden(entity) {
            continue;
        }
        let Some(uv) = editor.camera.project(transform.translation, aspect) else {
            continue;
        };
        let pos = Pos2::new(
            rect.left() + uv.x * rect.width(),
            rect.top() + uv.y * rect.height(),
        );
        if !rect.contains(pos) {
            continue;
        }
        let selected = editor.is_selected(entity);
        let color = match kind {
            EntityKind::Light => theme::gizmo::LIGHT,
            EntityKind::Particles => theme::gizmo::JOINT,
            _ => theme::gizmo::CAMERA,
        };
        let color = if selected { Color32::WHITE } else { color };
        painter.circle_stroke(pos, 9.0, Stroke::new(2.0, color));
        let label = match kind {
            EntityKind::Light => "L",
            EntityKind::Particles => "*",
            _ => "C",
        };
        painter.text(
            pos,
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::monospace(11.0),
            color,
        );
        // Where it points.
        if let Some((p, q)) = project_segment(
            &editor.camera,
            rect,
            transform.translation,
            transform.translation + transform.forward() * 1.5,
        ) {
            painter.line_segment([p, q], Stroke::new(1.5, color.gamma_multiply(0.8)));
        }
    }
}

/// The stroke for a gizmo line.
pub(crate) fn gizmo_stroke(shape: GizmoShape) -> Stroke {
    match shape {
        GizmoShape::LightRange => Stroke::new(1.2, theme::gizmo::LIGHT),
        GizmoShape::InnerCone => Stroke::new(1.0, theme::gizmo::LIGHT.gamma_multiply(0.47)),
        GizmoShape::ProbeVolume => Stroke::new(1.5, theme::gizmo::PROBE),
        GizmoShape::RenderVolume => Stroke::new(1.5, theme::gizmo::VOLUME),
        GizmoShape::RenderVolumeInner => Stroke::new(1.0, theme::gizmo::VOLUME.gamma_multiply(0.5)),
        GizmoShape::Collider => Stroke::new(1.2, theme::gizmo::COLLIDER),
        GizmoShape::JointAnchor => Stroke::new(1.8, theme::gizmo::JOINT),
        GizmoShape::JointLimit => Stroke::new(1.0, theme::gizmo::JOINT.gamma_multiply(0.67)),
        GizmoShape::RagdollBone => Stroke::new(1.2, theme::gizmo::RAGDOLL),
        GizmoShape::RagdollLimit => Stroke::new(1.0, theme::gizmo::RAGDOLL.gamma_multiply(0.59)),
        GizmoShape::TerrainBrush => Stroke::new(1.8, Color32::from_rgb(255, 255, 255)),
        GizmoShape::TerrainBrushInner => {
            Stroke::new(1.2, Color32::from_rgba_unmultiplied(255, 255, 255, 140))
        }
        GizmoShape::Bone => Stroke::new(1.2, Color32::from_rgb(150, 200, 255)),
        GizmoShape::Joint => Stroke::new(1.0, Color32::from_rgba_unmultiplied(150, 200, 255, 170)),
        GizmoShape::JointSelected => Stroke::new(2.0, Color32::from_rgb(255, 235, 120)),
        GizmoShape::SocketAxis => Stroke::new(1.5, Color32::from_rgb(120, 255, 210)),
        GizmoShape::IkChain => Stroke::new(1.6, Color32::from_rgb(255, 170, 90)),
        GizmoShape::IkPole => Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 170, 90, 150)),
        GizmoShape::IkTarget => Stroke::new(1.8, Color32::from_rgb(255, 110, 110)),
        GizmoShape::LookAtTarget => Stroke::new(1.6, Color32::from_rgb(200, 140, 255)),
        GizmoShape::FootRay => {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(160, 220, 160, 170))
        }
        GizmoShape::HairStrand => {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(220, 180, 140, 120))
        }
        GizmoShape::SunPath => Stroke::new(1.2, theme::gizmo::LIGHT.gamma_multiply(0.55)),
        GizmoShape::SunNow => Stroke::new(2.2, theme::gizmo::LIGHT),
        GizmoShape::MoonPath => {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(150, 180, 230, 90))
        }
        GizmoShape::MoonNow => Stroke::new(1.8, Color32::from_rgb(180, 200, 240)),
        GizmoShape::Horizon => Stroke::new(1.0, Color32::from_white_alpha(60)),
    }
}

/// The day's arc over the scene: drawn while the Weather card is on screen, and whenever a
/// light the weather turns is selected, which are the two moments someone is asking where the
/// sun goes.
fn draw_day_arc(painter: &egui::Painter, editor: &Editor, state: &UiState, rect: Rect) {
    /// How long after the weather card was last drawn the arc stays up. Longer than a frame
    /// at any frame rate the editor runs at, short enough to go away when the tab does.
    const LINGER: std::time::Duration = std::time::Duration::from_millis(400);

    let light = editor
        .selected()
        .into_iter()
        .find(|&entity| editor.is_celestial_light(entity));
    let asked = state
        .weather_shown
        .is_some_and(|shown| shown.elapsed() < LINGER);
    if !asked && light.is_none() {
        return;
    }
    for line in editor.day_arc_lines(light) {
        if let Some((p, q)) = project_segment(&editor.camera, rect, line.from, line.to) {
            painter.line_segment([p, q], gizmo_stroke(line.shape));
        }
    }
}

/// A selected character's skeleton, sockets, inverse kinematics chains and hair, as the
/// Model section's checkboxes have them.
fn draw_character_gizmos(
    painter: &egui::Painter,
    editor: &mut Editor,
    state: &UiState,
    entity: ackee_engine::ecs::Entity,
    rect: Rect,
) {
    if !state.model.gizmos.any() {
        return;
    }
    let joint = state.model.selected_joint;
    for line in editor.character_lines(entity, joint, state.model.gizmos) {
        if let Some((p, q)) = project_segment(&editor.camera, rect, line.from, line.to) {
            painter.line_segment([p, q], gizmo_stroke(line.shape));
        }
    }
}

/// A selected light's range (and a spot light's cones), a probe volume's box and probes, a
/// collider's shape, a joint's anchor and limits, and a ragdoll's bones and limits.
fn draw_light_gizmos(
    painter: &egui::Painter,
    editor: &mut Editor,
    entity: ackee_engine::ecs::Entity,
    rect: Rect,
) {
    let mut lines = editor.gizmo_lines(entity);
    lines.extend(editor.ragdoll_lines(entity));
    for line in lines {
        if let Some((p, q)) = project_segment(&editor.camera, rect, line.from, line.to) {
            painter.line_segment([p, q], gizmo_stroke(line.shape));
        }
    }
    let aspect = rect.width() / rect.height().max(1.0);
    for point in editor.probe_points(entity) {
        let Some(uv) = editor.camera.project(point, aspect) else {
            continue;
        };
        let pos = Pos2::new(
            rect.left() + uv.x * rect.width(),
            rect.top() + uv.y * rect.height(),
        );
        if rect.contains(pos) {
            painter.circle_filled(pos, 2.0, theme::gizmo::PROBE.gamma_multiply(0.67));
        }
    }
}

fn draw_selection(
    painter: &egui::Painter,
    editor: &mut Editor,
    entity: ackee_engine::ecs::Entity,
    rect: Rect,
) {
    const EDGES: [(usize, usize); 12] = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    let stroke = Stroke::new(1.5, theme::ACCENT);
    for (bounds, matrix) in editor.shapes(entity) {
        let corners = bounds.corners().map(|c| matrix.transform_point3(c));
        for (a, b) in EDGES {
            if let Some((p, q)) = project_segment(&editor.camera, rect, corners[a], corners[b]) {
                painter.line_segment([p, q], stroke);
            }
        }
    }
}

/// Places prefabs and models dropped from the content browser where the cursor points.
fn handle_drop(
    ui: &egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    rect: Rect,
    hovered: bool,
    _aspect: f32,
) {
    let ctx = ui.ctx();
    if !hovered || !egui::DragAndDrop::has_payload_of_type::<AssetPayload>(ctx) {
        return;
    }
    let Some(pos) = ui.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    // On whatever is under the cursor: an entity, a terrain, or the ground plane.
    let ray = viewport_ray(&editor.camera, rect, pos);
    let point = editor.point_under(&ray);
    if let Some(uv) = editor
        .camera
        .project(point, rect.width() / rect.height().max(1.0))
    {
        let at = Pos2::new(
            rect.left() + uv.x * rect.width(),
            rect.top() + uv.y * rect.height(),
        );
        ui.painter_at(rect)
            .circle_stroke(at, 12.0, Stroke::new(2.0, theme::gizmo::DROP));
    }
    if ui.input(|i| i.pointer.any_released())
        && let Some(payload) = egui::DragAndDrop::take_payload::<AssetPayload>(ctx)
    {
        let result = editor.instantiate(&payload.0, point);
        state.report(result);
    }
}
