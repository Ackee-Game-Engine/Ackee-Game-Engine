//! The editor's one curve widget (Phase 41f): a curve or a gradient over 0 to 1, its keys
//! dragged, added with a double-click and removed with a right-click. The edits themselves are
//! `ackee_editor_core::curves`', so they are the same wherever a curve is drawn -- particles
//! now, the sequencer's tracks later.

use ackee_editor_core::curves;
use ackee_engine::scene::format::{CurveDesc, GradientDesc};
use egui::{Color32, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, vec2};

use crate::theme;

const HANDLE: f32 = 4.5;

/// Which key a widget is dragging, kept between frames.
fn dragging_id(id: egui::Id) -> egui::Id {
    id.with("dragging")
}

/// Linear to display sRGB, for painting a colour key.
pub fn display_color(color: [f32; 4]) -> Color32 {
    let encode = |c: f32| {
        let c = c.clamp(0.0, 1.0);
        let s = if c <= 0.003_130_8 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0).round() as u8
    };
    Color32::from_rgba_unmultiplied(
        encode(color[0]),
        encode(color[1]),
        encode(color[2]),
        (color[3].clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

/// A curve over a particle's life. Returns whether it changed.
pub fn curve(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    curve: &mut CurveDesc,
) -> bool {
    let id = egui::Id::new(id);
    let width = ui.available_width().max(120.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 72.0), Sense::click_and_drag());
    let painter = ui.painter_at(rect.expand(HANDLE));
    painter.rect_filled(rect, 3.0, theme::INSET);
    painter.rect_stroke(rect, 3.0, Stroke::new(1.0, theme::LINE), StrokeKind::Inside);
    let (low, high) = curves::value_range(curve);
    let to_screen = |t: f32, v: f32| {
        Pos2::new(
            rect.left() + t * rect.width(),
            rect.bottom() - (v - low) / (high - low) * rect.height(),
        )
    };
    let from_screen = |p: Pos2| {
        (
            ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0),
            low + (rect.bottom() - p.y) / rect.height() * (high - low),
        )
    };
    // Zero, when it is in view.
    if low < 0.0 && high > 0.0 {
        let y = to_screen(0.0, 0.0).y;
        painter.hline(rect.x_range(), y, Stroke::new(1.0, theme::LINE_SOFT));
    }
    if !curve.keys.is_empty() {
        let line: Vec<Pos2> = (0..=64)
            .map(|i| {
                let t = i as f32 / 64.0;
                to_screen(t, curve.sample(t))
            })
            .collect();
        painter.add(egui::Shape::line(line, Stroke::new(1.5, theme::ACCENT)));
    }
    let mut changed = false;
    let hovered_key = response.hover_pos().and_then(|p| {
        curve
            .keys
            .iter()
            .position(|k| to_screen(k.t, k.value).distance(p) <= HANDLE * 2.0)
    });
    let drag = dragging_id(id);
    if response.drag_started() {
        ui.data_mut(|d| d.insert_temp(drag, hovered_key));
    }
    let held: Option<usize> = ui.data(|d| d.get_temp(drag)).flatten();
    if response.dragged()
        && let (Some(index), Some(p)) = (held, response.interact_pointer_pos())
    {
        let (t, v) = from_screen(p);
        let moved = curves::move_key(curve, index, t, v);
        ui.data_mut(|d| d.insert_temp(drag, Some(moved)));
        changed = true;
    }
    if response.drag_stopped() {
        ui.data_mut(|d| d.insert_temp::<Option<usize>>(drag, None));
    }
    if response.double_clicked()
        && hovered_key.is_none()
        && let Some(p) = response.interact_pointer_pos()
    {
        curves::split_at(curve, from_screen(p).0);
        changed = true;
    }
    if response.secondary_clicked()
        && let Some(index) = hovered_key
    {
        changed |= curves::remove_key(curve, index);
    }
    for (i, key) in curve.keys.iter().enumerate() {
        let at = to_screen(key.t, key.value);
        let active = Some(i) == hovered_key || Some(i) == held;
        painter.circle(
            at,
            if active { HANDLE + 1.0 } else { HANDLE },
            if active { theme::ACCENT } else { theme::RAISED },
            Stroke::new(1.0, theme::ACCENT),
        );
    }
    painter.text(
        rect.left_top() + vec2(4.0, 2.0),
        egui::Align2::LEFT_TOP,
        format!("{high:.2}"),
        egui::FontId::proportional(10.0),
        theme::TEXT_TERTIARY,
    );
    painter.text(
        rect.left_bottom() + vec2(4.0, -2.0),
        egui::Align2::LEFT_BOTTOM,
        format!("{low:.2}"),
        egui::FontId::proportional(10.0),
        theme::TEXT_TERTIARY,
    );
    response.on_hover_text("Drag a key; double-click to add one, right-click to remove it");
    changed
}

/// A gradient over a particle's life, with the selected key's colour below it. Returns whether
/// it changed.
pub fn gradient(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    gradient: &mut GradientDesc,
) -> bool {
    let id = egui::Id::new(id);
    let width = ui.available_width().max(120.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 34.0), Sense::click_and_drag());
    let bar = Rect::from_min_max(rect.min, Pos2::new(rect.max.x, rect.max.y - 10.0));
    let painter = ui.painter_at(rect.expand(HANDLE));
    painter.rect_filled(bar, 3.0, theme::INSET);
    if !gradient.keys.is_empty() {
        let columns = bar.width().max(1.0) as usize;
        for c in 0..columns {
            let t = c as f32 / columns as f32;
            let x = bar.left() + c as f32;
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(x, bar.top()), Pos2::new(x + 1.0, bar.bottom())),
                0.0,
                display_color(gradient.sample(t)),
            );
        }
    }
    let x_of = |t: f32| bar.left() + t * bar.width();
    let t_of = |x: f32| ((x - bar.left()) / bar.width()).clamp(0.0, 1.0);
    let selected_id = id.with("selected");
    let mut selected: Option<usize> = ui.data(|d| d.get_temp(selected_id)).flatten();
    let hovered_key = response.hover_pos().and_then(|p| {
        gradient
            .keys
            .iter()
            .position(|k| (x_of(k.t) - p.x).abs() <= HANDLE * 1.5 && p.y >= bar.bottom() - 4.0)
    });
    let mut changed = false;
    if response.clicked() && hovered_key.is_some() {
        selected = hovered_key;
    }
    let drag = dragging_id(id);
    if response.drag_started() {
        ui.data_mut(|d| d.insert_temp(drag, hovered_key));
    }
    let held: Option<usize> = ui.data(|d| d.get_temp(drag)).flatten();
    if response.dragged()
        && let (Some(index), Some(p)) = (held, response.interact_pointer_pos())
    {
        let moved = curves::move_color(gradient, index, t_of(p.x));
        ui.data_mut(|d| d.insert_temp(drag, Some(moved)));
        selected = Some(moved);
        changed = true;
    }
    if response.drag_stopped() {
        ui.data_mut(|d| d.insert_temp::<Option<usize>>(drag, None));
    }
    if response.double_clicked()
        && hovered_key.is_none()
        && let Some(p) = response.interact_pointer_pos()
    {
        selected = Some(curves::split_color_at(gradient, t_of(p.x)));
        changed = true;
    }
    if response.secondary_clicked()
        && let Some(index) = hovered_key
        && curves::remove_color(gradient, index)
    {
        selected = None;
        changed = true;
    }
    for (i, key) in gradient.keys.iter().enumerate() {
        let x = x_of(key.t);
        let tip = Pos2::new(x, bar.bottom());
        let marker = vec![
            tip,
            Pos2::new(x - HANDLE, rect.bottom()),
            Pos2::new(x + HANDLE, rect.bottom()),
        ];
        let stroke = match Some(i) == selected {
            true => Stroke::new(1.5, theme::ACCENT),
            false => Stroke::new(1.0, theme::TEXT_SECONDARY),
        };
        painter.add(egui::Shape::convex_polygon(
            marker,
            display_color([key.color[0], key.color[1], key.color[2], 1.0]),
            stroke,
        ));
    }
    response.on_hover_text("Drag a stop; double-click to add one, right-click to remove it");
    if let Some(index) = selected.filter(|&i| i < gradient.keys.len()) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("t {:.2}", gradient.keys[index].t))
                    .color(theme::TEXT_TERTIARY),
            );
            let color = &mut gradient.keys[index].color;
            changed |= ui.color_edit_button_rgba_unmultiplied(color).changed();
        });
    }
    ui.data_mut(|d| d.insert_temp(selected_id, selected));
    changed
}

/// A keyed curve with tangents (Phase 80d's curve, edited as a curve since Phase 81a): the
/// Hermite curve drawn over `span` seconds, its keys dragged in time and value, added with a
/// double-click and removed with a right-click; a click picks the key `tangent_keys` edits.
/// What the sequencer's curve tracks and the Pose view's channels are edited with. Returns
/// whether it changed.
pub fn tangent_curve(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    curve: &mut ackee_engine::anim::Curve,
    span: (f32, f32),
    selected: &mut Option<usize>,
) -> bool {
    let id = egui::Id::new(id);
    let width = ui.available_width().max(160.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 96.0), Sense::click_and_drag());
    let painter = ui.painter_at(rect.expand(HANDLE));
    painter.rect_filled(rect, 3.0, theme::INSET);
    painter.rect_stroke(rect, 3.0, Stroke::new(1.0, theme::LINE), StrokeKind::Inside);
    let (start, end) = (span.0, span.1.max(span.0 + 1e-3));
    let (mut low, mut high) = curve.keys.iter().fold((f32::MAX, f32::MIN), |(l, h), k| {
        (l.min(k.value), h.max(k.value))
    });
    if curve.keys.is_empty() {
        (low, high) = (0.0, 1.0);
    }
    let pad = ((high - low) * 0.15).max(0.1);
    let (low, high) = (low - pad, high + pad);
    let to_screen = |t: f32, v: f32| {
        Pos2::new(
            rect.left() + (t - start) / (end - start) * rect.width(),
            rect.bottom() - (v - low) / (high - low) * rect.height(),
        )
    };
    let from_screen = |p: Pos2| {
        (
            (start + (p.x - rect.left()) / rect.width() * (end - start)).clamp(start, end),
            low + (rect.bottom() - p.y) / rect.height() * (high - low),
        )
    };
    if low < 0.0 && high > 0.0 {
        painter.hline(
            rect.x_range(),
            to_screen(0.0, 0.0).y,
            Stroke::new(1.0, theme::LINE_SOFT),
        );
    }
    if !curve.keys.is_empty() {
        let line: Vec<Pos2> = (0..=128)
            .map(|i| {
                let t = start + (end - start) * i as f32 / 128.0;
                to_screen(t, curve.evaluate(t))
            })
            .collect();
        painter.add(egui::Shape::line(line, Stroke::new(1.5, theme::GRAPH)));
    }
    let hovered_key = response.hover_pos().and_then(|p| {
        curve
            .keys
            .iter()
            .position(|k| to_screen(k.time, k.value).distance(p) <= HANDLE * 2.0)
    });
    let mut changed = false;
    let drag = dragging_id(id);
    if response.drag_started() {
        ui.data_mut(|d| d.insert_temp(drag, hovered_key));
        if hovered_key.is_some() {
            *selected = hovered_key;
        }
    }
    let held: Option<usize> = ui.data(|d| d.get_temp(drag)).flatten();
    if response.dragged()
        && let (Some(index), Some(p)) = (held, response.interact_pointer_pos())
        && index < curve.keys.len()
    {
        let (t, v) = from_screen(p);
        curve.keys[index].value = v;
        let moved = curve.move_key(index, t).unwrap_or(index);
        ui.data_mut(|d| d.insert_temp(drag, Some(moved)));
        *selected = Some(moved);
        changed = true;
    }
    if response.drag_stopped() {
        ui.data_mut(|d| d.insert_temp::<Option<usize>>(drag, None));
    }
    if response.clicked() {
        *selected = hovered_key;
    }
    if response.double_clicked()
        && hovered_key.is_none()
        && let Some(p) = response.interact_pointer_pos()
    {
        let (t, _) = from_screen(p);
        *selected = Some(curve.set_key(t, curve.evaluate(t)));
        changed = true;
    }
    if response.secondary_clicked()
        && let Some(index) = hovered_key
        && curve.remove_key(index).is_some()
    {
        *selected = None;
        changed = true;
    }
    for (i, key) in curve.keys.iter().enumerate() {
        let at = to_screen(key.time, key.value);
        let active = Some(i) == hovered_key || Some(i) == held || Some(i) == *selected;
        painter.circle(
            at,
            if active { HANDLE + 1.0 } else { HANDLE },
            if active { theme::GRAPH } else { theme::RAISED },
            Stroke::new(1.0, theme::GRAPH),
        );
    }
    for (value, align, corner) in [
        (
            high,
            egui::Align2::LEFT_TOP,
            rect.left_top() + vec2(4.0, 2.0),
        ),
        (
            low,
            egui::Align2::LEFT_BOTTOM,
            rect.left_bottom() + vec2(4.0, -2.0),
        ),
    ] {
        painter.text(
            corner,
            align,
            format!("{value:.2}"),
            egui::FontId::proportional(10.0),
            theme::TEXT_TERTIARY,
        );
    }
    response.on_hover_text(
        "Drag a key in time and value; double-click to add one, right-click to remove it",
    );
    changed
}

/// The keys of a curve with their tangents, as Phase 80d set them: each key's time and value,
/// its mode, and a Free key's slopes. `only` limits it to one key. Returns whether it changed.
pub fn tangent_keys(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug + Copy,
    curve: &mut ackee_engine::anim::Curve,
    only: Option<usize>,
) -> bool {
    use ackee_engine::anim::TangentMode;
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        for (i, key) in curve.keys.iter_mut().enumerate() {
            if only.is_some_and(|o| o != i) {
                continue;
            }
            ui.label(format!("{:.2}s", key.time));
            changed |= ui
                .add(egui::DragValue::new(&mut key.value).speed(0.01))
                .changed();
            egui::ComboBox::from_id_salt((id, "tangent", i))
                .selected_text(format!("{:?}", key.mode))
                .show_ui(ui, |ui| {
                    for mode in [
                        TangentMode::Auto,
                        TangentMode::Flat,
                        TangentMode::Linear,
                        TangentMode::Step,
                        TangentMode::Free,
                    ] {
                        changed |= ui
                            .selectable_value(&mut key.mode, mode, format!("{mode:?}"))
                            .changed();
                    }
                });
            if key.mode == TangentMode::Free {
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut key.in_tangent)
                            .speed(0.05)
                            .prefix("in "),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut key.out_tangent)
                            .speed(0.05)
                            .prefix("out "),
                    )
                    .changed();
            }
        }
    });
    changed
}
