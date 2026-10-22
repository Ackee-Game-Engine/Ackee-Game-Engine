//! Terrain brushes in the viewport: the brush outline on the ground under the pointer (and, on
//! the tier that draws decals, a ring projected onto the ground), and dabs while the left
//! button is held.

use ackee_editor_core::terrain::BrushTool;
use ackee_editor_core::{Editor, PlayState};
use egui::Rect;

use crate::app::UiState;
use crate::viewport::{gizmo_stroke, project_segment, viewport_ray};

/// Shows the brush and paints with it while the Terrain panel's brush is on and a terrain is
/// selected. Returns whether the brush has the pointer (so picking and the gizmo don't).
pub fn viewport(
    ui: &egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    painter: &egui::Painter,
    rect: Rect,
    hovered: bool,
) -> bool {
    let mut shown = None;
    let has = brush(ui, editor, state, painter, rect, hovered, &mut shown);
    editor.show_terrain_brush(shown);
    has
}

#[allow(clippy::too_many_arguments)]
fn brush(
    ui: &egui::Ui,
    editor: &mut Editor,
    state: &mut UiState,
    painter: &egui::Painter,
    rect: Rect,
    hovered: bool,
    shown: &mut Option<(ackee_engine::core::math::Vec3, f32)>,
) -> bool {
    if !state.terrain.active || editor.state() != PlayState::Editing || state.navigation.is_some() {
        return false;
    }
    let Some(entity) = editor
        .selection()
        .filter(|&entity| editor.terrain_desc(entity).is_some())
    else {
        return false;
    };
    if !hovered {
        return false;
    }
    let Some(pointer) = ui.input(|i| i.pointer.hover_pos()) else {
        return false;
    };
    let ray = viewport_ray(&editor.camera, rect, pointer);
    let Some((hit_entity, point)) = editor.terrain_hit(&ray) else {
        return true;
    };
    if hit_entity != entity {
        return true;
    }
    let brush = state.terrain.brush;
    *shown = Some((point, brush.radius));
    for line in editor.terrain_brush_lines(entity, &brush, point) {
        if let Some((p, q)) = project_segment(&editor.camera, rect, line.from, line.to) {
            painter.line_segment([p, q], gizmo_stroke(line.shape));
        }
    }
    let (down, alt, dt) = ui.input(|i| (i.pointer.primary_down(), i.modifiers.alt, i.stable_dt));
    if down && !alt {
        let amount = match brush.tool {
            BrushTool::Ramp => 1.0,
            _ => (dt.min(0.1) * state.terrain.rate).min(1.0),
        };
        let result = editor.terrain_dab(entity, &brush, point, amount);
        state.report(result);
        ui.ctx().request_repaint();
    }
    true
}
