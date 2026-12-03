//! The UI Designer panel (Phase 82b): a `*.ui.ron` layout drawn as the game draws it, at a
//! resolution, aspect ratio and UI scale, in the pseudo-locale and with gamepad navigation.
//!
//! The layout's tree and the palette are on the left, the preview in the middle and the
//! selected node's fields on the right. In the preview a click selects, a drag moves the node
//! (its slot's position), the handle at its corner sizes it, and the four anchor markers on its
//! parent drag its anchors without moving it. The work is `ackee_editor_core::ui_designer`'s;
//! this is the panel.

use ackee_editor_core::Editor;
use ackee_editor_core::ui_designer::{ANCHOR_PRESETS, RESOLUTIONS, UiDesigner, layouts_in};
use ackee_engine::scene::ui_layout::{Align, Kind, UiLayout, UiValue, format_text};
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::app::UiState;
use crate::theme;

/// What the panel keeps between frames.
#[derive(Debug, Default)]
pub struct UiDesignerPanel {
    pub designer: Option<UiDesigner>,
    /// The path typed for Open and New.
    pub path: String,
    pub template: usize,
    pub message: Option<(bool, String)>,
    drag: Option<Drag>,
}

/// What a drag in the preview is doing.
#[derive(Debug, Clone, Copy)]
enum Drag {
    /// Moving the node (its slot's position).
    Move,
    /// Sizing it from its corner.
    Size,
    /// One of its anchors: 0 min x min y, 1 max x min y, 2 min x max y, 3 max x max y.
    Anchor(usize),
}

fn colour(c: [f32; 4], opacity: f32) -> Color32 {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(byte(c[0]), byte(c[1]), byte(c[2]), byte(c[3] * opacity))
}

pub fn panel(ui: &mut Ui, editor: &mut Editor, state: &mut UiState) {
    let root = editor.asset_root().to_path_buf();
    let panel = &mut state.ui_designer;
    files_row(ui, &root, panel);
    let Some(designer) = panel.designer.as_mut() else {
        ui.label("Open a layout, or make one from a template. Layouts are drawn by both SDKs' `layout` (Rust `ackee::layout`, C++ `ackee/layout.hpp`).");
        return;
    };
    preview_row(ui, designer);
    ui.separator();
    let height = ui.available_height();
    ui.horizontal_top(|ui| {
        ui.allocate_ui(Vec2::new(220.0, height), |ui| {
            egui::ScrollArea::vertical()
                .id_salt("ui_designer_tree")
                .show(ui, |ui| {
                    palette(ui, designer);
                    ui.separator();
                    tree(ui, designer);
                });
        });
        ui.separator();
        let preview_width = (ui.available_width() - 280.0).max(200.0);
        ui.allocate_ui(Vec2::new(preview_width, height), |ui| {
            canvas(ui, designer, &mut panel.drag);
        });
        ui.separator();
        ui.allocate_ui(Vec2::new(ui.available_width(), height), |ui| {
            egui::ScrollArea::vertical()
                .id_salt("ui_designer_fields")
                .show(ui, |ui| {
                    fields(ui, designer);
                    ui.separator();
                    problems(ui, designer);
                });
        });
    });
}

fn files_row(ui: &mut Ui, root: &std::path::Path, panel: &mut UiDesignerPanel) {
    ui.horizontal(|ui| {
        let known = layouts_in(root);
        egui::ComboBox::from_id_salt("ui_designer_files")
            .selected_text(
                panel
                    .designer
                    .as_ref()
                    .map_or("Open a layout…", |d| d.path.as_str()),
            )
            .show_ui(ui, |ui| {
                for path in &known {
                    if ui.selectable_label(false, path).clicked() {
                        match UiDesigner::open(root, path) {
                            Ok(designer) => {
                                panel.designer = Some(designer);
                                panel.message = None;
                            }
                            Err(error) => panel.message = Some((false, error)),
                        }
                    }
                }
            });
        ui.add(
            egui::TextEdit::singleline(&mut panel.path)
                .hint_text("ui/menu.ui.ron")
                .desired_width(160.0),
        );
        egui::ComboBox::from_id_salt("ui_designer_template")
            .selected_text(UiLayout::TEMPLATES[panel.template])
            .show_ui(ui, |ui| {
                for (i, name) in UiLayout::TEMPLATES.iter().enumerate() {
                    ui.selectable_value(&mut panel.template, i, *name);
                }
            });
        if ui.button("New").clicked() {
            match UiDesigner::create(root, &panel.path, UiLayout::TEMPLATES[panel.template]) {
                Ok(designer) => panel.designer = Some(designer),
                Err(error) => panel.message = Some((false, error)),
            }
        }
        if let Some(designer) = panel.designer.as_mut() {
            let save = ui.add_enabled(designer.dirty, egui::Button::new("Save"));
            if save.clicked() {
                panel.message = Some(match designer.save(root) {
                    Ok(()) => (true, format!("Saved {}", designer.path)),
                    Err(error) => (false, error),
                });
            }
            if ui
                .add_enabled(designer.can_undo(), egui::Button::new("Undo"))
                .clicked()
            {
                designer.undo();
            }
            if ui
                .add_enabled(designer.can_redo(), egui::Button::new("Redo"))
                .clicked()
            {
                designer.redo();
            }
        }
        if let Some((ok, message)) = &panel.message {
            ui.colored_label(if *ok { theme::OK } else { theme::ERROR }, message);
        }
    });
}

fn preview_row(ui: &mut Ui, designer: &mut UiDesigner) {
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("ui_designer_resolution")
            .selected_text(RESOLUTIONS[designer.preview.resolution].0)
            .show_ui(ui, |ui| {
                for (i, (name, _, _)) in RESOLUTIONS.iter().enumerate() {
                    ui.selectable_value(&mut designer.preview.resolution, i, *name);
                }
            });
        ui.add(egui::Slider::new(&mut designer.preview.ui_scale, 0.5..=2.0).text("UI scale"));
        ui.add(egui::Slider::new(&mut designer.preview.safe_area, 0.0..=0.1).text("safe area"));
        ui.checkbox(&mut designer.preview.pseudo_locale, "Pseudo-locale");
        let themes: Vec<String> = designer.layout.themes.keys().cloned().collect();
        if !themes.is_empty() {
            egui::ComboBox::from_id_salt("ui_designer_theme")
                .selected_text(if designer.preview.theme.is_empty() {
                    "Base styles"
                } else {
                    &designer.preview.theme
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut designer.preview.theme, String::new(), "Base styles");
                    for theme in themes {
                        ui.selectable_value(&mut designer.preview.theme, theme.clone(), theme);
                    }
                });
        }
        let states: Vec<String> = designer.layout.states.keys().cloned().collect();
        if !states.is_empty() {
            egui::ComboBox::from_id_salt("ui_designer_state")
                .selected_text(if designer.preview.state.is_empty() {
                    "No state"
                } else {
                    &designer.preview.state
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut designer.preview.state, String::new(), "No state");
                    for state in states {
                        ui.selectable_value(&mut designer.preview.state, state.clone(), state);
                    }
                });
        }
        let animations: Vec<(String, f32)> = designer
            .layout
            .animations
            .iter()
            .map(|(name, a)| (name.clone(), a.length()))
            .collect();
        if !animations.is_empty() {
            egui::ComboBox::from_id_salt("ui_designer_animation")
                .selected_text(if designer.preview.animation.is_empty() {
                    "No animation"
                } else {
                    &designer.preview.animation
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut designer.preview.animation,
                        String::new(),
                        "No animation",
                    );
                    for (name, _) in &animations {
                        ui.selectable_value(&mut designer.preview.animation, name.clone(), name);
                    }
                });
            if let Some((_, length)) = animations
                .iter()
                .find(|(n, _)| *n == designer.preview.animation)
            {
                ui.add(
                    egui::Slider::new(&mut designer.preview.seconds, 0.0..=length.max(0.01))
                        .text("s"),
                );
            }
        }
        ui.separator();
        ui.label("Gamepad:");
        if ui
            .button("◀")
            .on_hover_text("The focus back, as Up on the d-pad")
            .clicked()
        {
            designer.step_focus(false);
        }
        if ui
            .button("▶")
            .on_hover_text("The focus on, as Down on the d-pad")
            .clicked()
        {
            designer.step_focus(true);
        }
        let order = designer.focus_order().len();
        match designer.preview.focus {
            Some(at) => ui.label(format!("{} of {order}", at + 1)),
            None => ui.label(format!("{order} widgets")),
        };
        if designer.preview.focus.is_some() && ui.small_button("✕").clicked() {
            designer.preview.focus = None;
        }
    });
}

fn palette(ui: &mut Ui, designer: &mut UiDesigner) {
    ui.label(egui::RichText::new("Add").strong());
    ui.horizontal_wrapped(|ui| {
        for name in Kind::NAMES {
            if ui.small_button(name).clicked() {
                let _ = designer.add(name);
            }
        }
    });
}

fn tree(ui: &mut Ui, designer: &mut UiDesigner) {
    ui.label(egui::RichText::new("Layout").strong());
    let nodes: Vec<(Vec<usize>, String)> = designer
        .layout
        .nodes()
        .into_iter()
        .map(|(path, node)| {
            let name = if node.id.is_empty() {
                node.kind.name().to_owned()
            } else {
                format!("{} · {}", node.id, node.kind.name())
            };
            (path, name)
        })
        .collect();
    for (path, name) in nodes {
        let selected = designer.selected.as_ref() == Some(&path);
        ui.horizontal(|ui| {
            ui.add_space(path.len() as f32 * 12.0);
            if ui.selectable_label(selected, name).clicked() {
                designer.selected = Some(path.clone());
            }
        });
    }
    ui.horizontal(|ui| {
        if ui
            .small_button("▲")
            .on_hover_text("Earlier among its siblings")
            .clicked()
        {
            designer.reorder_selected(false);
        }
        if ui
            .small_button("▼")
            .on_hover_text("Later among its siblings")
            .clicked()
        {
            designer.reorder_selected(true);
        }
        if ui.small_button("Delete").clicked() {
            designer.remove_selected();
        }
    });
}

/// The preview, scaled to fit, with selection, handles and the focus.
fn canvas(ui: &mut Ui, designer: &mut UiDesigner, drag: &mut Option<Drag>) {
    let frame = designer.frame();
    let [sw, sh] = frame.screen;
    let room = ui.available_size();
    let zoom = (room.x / sw).min(room.y / sh).max(0.05);
    let (response, painter) =
        ui.allocate_painter(Vec2::new(sw * zoom, sh * zoom), Sense::click_and_drag());
    let origin = response.rect.min;
    let to_screen = |x: f32, y: f32| Pos2::new(origin.x + x * zoom, origin.y + y * zoom);
    let to_ui = |p: Pos2| [(p.x - origin.x) / zoom, (p.y - origin.y) / zoom];
    let rect_of = |r: [f32; 4]| {
        Rect::from_min_max(to_screen(r[0], r[1]), to_screen(r[0] + r[2], r[1] + r[3]))
    };
    painter.rect_filled(response.rect, 0.0, theme::INSET);
    // The safe area.
    if frame.safe != [0.0; 4] {
        let safe = [
            frame.safe[0],
            frame.safe[1],
            sw - frame.safe[0] - frame.safe[2],
            sh - frame.safe[1] - frame.safe[3],
        ];
        painter.rect_stroke(
            rect_of(safe),
            0.0,
            Stroke::new(1.0, theme::WARNING.gamma_multiply(0.5)),
            StrokeKind::Inside,
        );
    }
    let layout = designer.shown_layout();
    let values = designer.values();
    let nodes = layout.nodes();
    let kit = layout.kit_theme(&designer.preview.theme);
    let placed = designer.placed();
    let focused = designer.focused();
    let paths = designer.paths();
    for p in &placed {
        let node = nodes[p.node].1;
        let r = rect_of(p.rect);
        let clip = p
            .clip
            .map_or(response.rect, |c| rect_of(c).intersect(response.rect));
        let painter = painter.with_clip_rect(clip);
        let style = layout.style(&node.style, &designer.preview.theme);
        let text_at = |text: &str, size: f32, color: Color32, align: Align| {
            let (pos, anchor) = match align {
                Align::Left => (Pos2::new(r.min.x, r.min.y), Align2::LEFT_TOP),
                Align::Center => (Pos2::new(r.center().x, r.min.y), Align2::CENTER_TOP),
                Align::Right => (Pos2::new(r.max.x, r.min.y), Align2::RIGHT_TOP),
            };
            painter.text(
                pos,
                anchor,
                text,
                FontId::monospace((size * zoom * 0.85).max(4.0)),
                color,
            );
        };
        match &node.kind {
            Kind::Rect => {
                painter.rect_filled(r, style.radius * zoom, colour(style.fill, p.opacity));
            }
            Kind::Panel => {
                painter.rect_filled(r, 0.0, colour(kit.panel, p.opacity));
                painter.rect_filled(
                    Rect::from_min_size(r.min, Vec2::new(r.width(), 2.0 * zoom)),
                    0.0,
                    colour(kit.accent, p.opacity),
                );
            }
            Kind::Text { text, key } => {
                let shown = if key.is_empty() {
                    format_text(text, &values)
                } else {
                    format!("@{key}")
                };
                text_at(
                    &shown,
                    style.size,
                    colour(style.color, p.opacity),
                    style.align,
                );
            }
            Kind::Image { path } => {
                painter.rect_stroke(
                    r,
                    0.0,
                    Stroke::new(1.0, colour(style.color, p.opacity)),
                    StrokeKind::Inside,
                );
                painter.line_segment([r.min, r.max], Stroke::new(1.0, theme::TEXT_TERTIARY));
                painter.text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    path.rsplit('/').next().unwrap_or(path),
                    FontId::proportional(9.0),
                    theme::TEXT_TERTIARY,
                );
            }
            Kind::Button { label }
            | Kind::Toggle { label, .. }
            | Kind::Slider { label, .. }
            | Kind::Cycle { label, .. }
            | Kind::TextField { label, .. } => {
                let lit = focused.as_ref() == Some(&paths[p.node]);
                painter.rect_filled(r, 0.0, colour(if lit { kit.lit } else { kit.idle }, 1.0));
                if lit {
                    painter.rect_filled(
                        Rect::from_min_size(r.min, Vec2::new(3.0 * zoom, r.height())),
                        0.0,
                        colour(kit.accent, 1.0),
                    );
                }
                let shown = format_text(label, &values);
                let mut value = String::new();
                match &node.kind {
                    Kind::Toggle { value: v, .. } => {
                        value = if values.get(v).is_some_and(UiValue::truthy) {
                            "on".into()
                        } else {
                            "off".into()
                        }
                    }
                    Kind::Slider { value: v, .. } => {
                        value =
                            format!("{:.0}%", values.get(v).map_or(0.0, UiValue::number) * 100.0)
                    }
                    Kind::Cycle {
                        value: v, options, ..
                    } => {
                        let at = values.get(v).map_or(0.0, UiValue::number).max(0.0) as usize;
                        value = options.get(at).cloned().unwrap_or_default();
                    }
                    Kind::TextField { value: v, .. } => {
                        if let Some(UiValue::Text(t)) = values.get(v) {
                            value = t.clone();
                        }
                    }
                    _ => {}
                }
                let size = kit.text_size * zoom * 0.85;
                if matches!(node.kind, Kind::Button { .. }) {
                    painter.text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        shown,
                        FontId::monospace(size.max(4.0)),
                        colour(kit.text, 1.0),
                    );
                } else {
                    painter.text(
                        Pos2::new(r.min.x + 14.0 * zoom, r.center().y),
                        Align2::LEFT_CENTER,
                        shown,
                        FontId::monospace(size.max(4.0)),
                        colour(kit.text, 1.0),
                    );
                    painter.text(
                        Pos2::new(r.max.x - 12.0 * zoom, r.center().y),
                        Align2::RIGHT_CENTER,
                        value,
                        FontId::monospace(size.max(4.0)),
                        colour(kit.accent, 1.0),
                    );
                }
            }
            Kind::List { items, .. } | Kind::Tabs { labels: items, .. } => {
                painter.rect_filled(r, 0.0, colour(kit.well, 1.0));
                let across = matches!(node.kind, Kind::Tabs { .. });
                let count = items.len().max(1) as f32;
                for (i, item) in items.iter().enumerate() {
                    let pos = if across {
                        Pos2::new(r.min.x + (i as f32 + 0.5) * r.width() / count, r.center().y)
                    } else {
                        Pos2::new(
                            r.min.x + 12.0 * zoom,
                            r.min.y + (i as f32 + 0.5) * kit.row * zoom,
                        )
                    };
                    let anchor = if across {
                        Align2::CENTER_CENTER
                    } else {
                        Align2::LEFT_CENTER
                    };
                    painter.text(
                        pos,
                        anchor,
                        item,
                        FontId::monospace((kit.text_size * zoom * 0.85).max(4.0)),
                        colour(kit.text, 1.0),
                    );
                }
            }
            _ => {
                // Containers: a faint outline, so the structure shows.
                painter.rect_stroke(
                    r,
                    0.0,
                    Stroke::new(1.0, theme::LINE_SOFT),
                    StrokeKind::Inside,
                );
            }
        }
    }
    // Texts that no longer fit.
    for over in designer.overflows() {
        if let Some(r) = designer.rect_of(&over.path) {
            painter.rect_stroke(
                rect_of(r),
                0.0,
                Stroke::new(1.5, theme::ERROR),
                StrokeKind::Outside,
            );
        }
    }
    // The selection, its corner handle and its anchors.
    let selected = designer.selected.clone();
    let mut handles = None;
    if let Some(path) = &selected
        && let (Some(rect), Some(area)) = (designer.rect_of(path), designer.parent_area(path))
    {
        let r = rect_of(rect);
        painter.rect_stroke(r, 0.0, Stroke::new(1.5, theme::ACCENT), StrokeKind::Outside);
        let corner = Rect::from_center_size(r.max, Vec2::splat(8.0));
        painter.rect_filled(corner, 1.0, theme::ACCENT);
        let mut anchors = Vec::new();
        if designer.anchored(path)
            && let Some(node) = designer.layout.node(path)
        {
            let a = node.slot.anchor;
            for (i, (fx, fy)) in [(a[0], a[1]), (a[2], a[1]), (a[0], a[3]), (a[2], a[3])]
                .into_iter()
                .enumerate()
            {
                let at = to_screen(area[0] + area[2] * fx, area[1] + area[3] * fy);
                painter.circle_filled(at, 4.0, theme::BLUE);
                anchors.push((i, Rect::from_center_size(at, Vec2::splat(10.0))));
            }
            painter.rect_stroke(
                rect_of(area),
                0.0,
                Stroke::new(1.0, theme::BLUE.gamma_multiply(0.4)),
                StrokeKind::Inside,
            );
        }
        handles = Some((corner, anchors, area));
    }
    // The mouse: select, move, size and anchor.
    let pointer = response.interact_pointer_pos();
    if response.drag_started()
        && let Some(at) = pointer
    {
        *drag = None;
        if let Some((corner, anchors, _)) = &handles {
            if corner.contains(at) {
                *drag = Some(Drag::Size);
            } else if let Some((i, _)) = anchors.iter().find(|(_, r)| r.contains(at)) {
                *drag = Some(Drag::Anchor(*i));
            }
        }
        if drag.is_none() {
            let picked = designer.pick(to_ui(at));
            if picked.is_some() {
                designer.selected = picked;
                *drag = Some(Drag::Move);
            }
        }
    } else if response.clicked()
        && let Some(at) = pointer
    {
        designer.selected = designer.pick(to_ui(at));
    }
    if response.dragged()
        && let (Some(path), Some(kind)) = (designer.selected.clone(), *drag)
    {
        let delta = response.drag_delta() / zoom;
        let delta = [delta.x, delta.y];
        match kind {
            Drag::Move => designer.move_by(&path, delta),
            Drag::Size => designer.resize_by(&path, delta),
            Drag::Anchor(i) => {
                if let (Some(at), Some((_, _, area))) = (pointer, &handles)
                    && let Some(node) = designer.layout.node(&path)
                {
                    let p = to_ui(at);
                    let fx = ((p[0] - area[0]) / area[2].max(1.0)).clamp(0.0, 1.0);
                    let fy = ((p[1] - area[1]) / area[3].max(1.0)).clamp(0.0, 1.0);
                    // Snapped to tenths, so anchors land where they are meant to.
                    let (fx, fy) = ((fx * 10.0).round() / 10.0, (fy * 10.0).round() / 10.0);
                    let mut anchor = node.slot.anchor;
                    match i {
                        0 => (anchor[0], anchor[1]) = (fx, fy),
                        1 => (anchor[2], anchor[1]) = (fx, fy),
                        2 => (anchor[0], anchor[3]) = (fx, fy),
                        _ => (anchor[2], anchor[3]) = (fx, fy),
                    }
                    if anchor[2] < anchor[0] {
                        anchor.swap(0, 2);
                    }
                    if anchor[3] < anchor[1] {
                        anchor.swap(1, 3);
                    }
                    let pivot = node.slot.pivot;
                    designer.set_anchors(&path, anchor, pivot);
                }
            }
        }
    }
    if response.drag_stopped() {
        *drag = None;
    }
    // Keys while the preview has the mouse: arrows nudge, Delete removes.
    if response.hovered()
        && let Some(path) = designer.selected.clone()
    {
        let (left, right, up, down, delete) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::Delete),
            )
        });
        let delete = delete || crate::keymap::mac_delete_pressed(ui.ctx());
        let step = if ui.input(|i| i.modifiers.shift) {
            10.0
        } else {
            1.0
        };
        let dx = f32::from(u8::from(right)) - f32::from(u8::from(left));
        let dy = f32::from(u8::from(down)) - f32::from(u8::from(up));
        if dx != 0.0 || dy != 0.0 {
            designer.move_by(&path, [dx * step, dy * step]);
        }
        if delete {
            designer.remove_selected();
        }
    }
    ui.label(
        egui::RichText::new(format!("{:.0} × {:.0} UI units", sw, sh))
            .small()
            .color(theme::TEXT_TERTIARY),
    );
}

fn number_row(ui: &mut Ui, label: &str, values: &mut [f32]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        for v in values {
            changed |= ui
                .add(egui::DragValue::new(v).speed(0.5).max_decimals(2))
                .changed();
        }
    });
    changed
}

fn text_row(ui: &mut Ui, label: &str, value: &mut String) -> bool {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.text_edit_singleline(value).changed()
    })
    .inner
}

/// The selected node's fields.
fn fields(ui: &mut Ui, designer: &mut UiDesigner) {
    let Some(path) = designer.selected.clone() else {
        ui.label("Select a node in the preview or the tree.");
        return;
    };
    let Some(mut node) = designer.layout.node(&path).cloned() else {
        return;
    };
    let styles: Vec<String> = designer.layout.styles.keys().cloned().collect();
    let mut changed = false;
    ui.label(egui::RichText::new(node.kind.name()).strong());
    changed |= text_row(ui, "id", &mut node.id);
    match &mut node.kind {
        Kind::Text { text, key } => {
            changed |= text_row(ui, "text", text);
            changed |= text_row(ui, "string key", key);
        }
        Kind::Image { path } => changed |= text_row(ui, "image", path),
        Kind::Button { label } => changed |= text_row(ui, "label", label),
        Kind::Toggle { label, value }
        | Kind::Slider { label, value, .. }
        | Kind::Cycle { label, value, .. }
        | Kind::TextField { label, value, .. } => {
            changed |= text_row(ui, "label", label);
            changed |= text_row(ui, "value", value);
        }
        Kind::List { value, .. } | Kind::Tabs { value, .. } | Kind::Scroll { value, .. } => {
            changed |= text_row(ui, "value", value);
        }
        Kind::HStack { spacing, reverse } | Kind::VStack { spacing, reverse } => {
            changed |= number_row(ui, "spacing", std::slice::from_mut(spacing));
            changed |= ui.checkbox(reverse, "reverse").changed();
        }
        Kind::Grid {
            columns,
            cell,
            spacing,
            reverse,
        } => {
            changed |= ui
                .add(
                    egui::DragValue::new(columns)
                        .range(1..=64)
                        .prefix("columns "),
                )
                .changed();
            changed |= number_row(ui, "cell", cell);
            changed |= number_row(ui, "spacing", spacing);
            changed |= ui.checkbox(reverse, "right to left").changed();
        }
        Kind::SizeBox { min, max, aspect } => {
            changed |= number_row(ui, "min", min);
            changed |= number_row(ui, "max", max);
            changed |= number_row(ui, "aspect", std::slice::from_mut(aspect));
        }
        _ => {}
    }
    ui.horizontal(|ui| {
        ui.label("style");
        egui::ComboBox::from_id_salt("ui_designer_style")
            .selected_text(if node.style.is_empty() {
                "(defaults)"
            } else {
                node.style.as_str()
            })
            .show_ui(ui, |ui| {
                changed |= ui
                    .selectable_value(&mut node.style, String::new(), "(defaults)")
                    .changed();
                for style in &styles {
                    changed |= ui
                        .selectable_value(&mut node.style, style.clone(), style)
                        .changed();
                }
            });
    });
    ui.label(egui::RichText::new("Bindings").strong());
    changed |= text_row(ui, "visible", &mut node.visible);
    changed |= text_row(ui, "opacity", &mut node.opacity);
    changed |= text_row(ui, "enabled", &mut node.enabled);
    changed |= text_row(ui, "repeat", &mut node.repeat);
    ui.label(egui::RichText::new("Slot").strong());
    changed |= number_row(ui, "pos", &mut node.slot.pos);
    changed |= number_row(ui, "size", &mut node.slot.size);
    changed |= number_row(ui, "pivot", &mut node.slot.pivot);
    changed |= number_row(ui, "fill", std::slice::from_mut(&mut node.slot.fill));
    changed |= number_row(ui, "padding", &mut node.padding);
    if changed {
        designer.edit(|layout| {
            if let Some(into) = layout.node_mut(&path) {
                *into = node.clone();
            }
        });
    }
    let mut anchor = designer
        .layout
        .node(&path)
        .map(|n| n.slot.anchor)
        .unwrap_or_default();
    if number_row(ui, "anchors", &mut anchor) {
        let pivot = designer
            .layout
            .node(&path)
            .map(|n| n.slot.pivot)
            .unwrap_or_default();
        designer.set_anchors(&path, anchor, pivot);
    }
    ui.label(egui::RichText::new("Anchor presets (the node stays put)").small());
    egui::Grid::new("ui_designer_presets").show(ui, |ui| {
        for (i, (name, anchor, pivot)) in ANCHOR_PRESETS.iter().enumerate() {
            if ui.small_button(*name).clicked() {
                designer.set_anchors(&path, *anchor, *pivot);
            }
            if i % 3 == 2 {
                ui.end_row();
            }
        }
    });
    // What the node's animations move, for reference.
    let moved: Vec<String> = designer
        .layout
        .animations
        .iter()
        .flat_map(|(name, a)| {
            a.tracks
                .iter()
                .filter(|t| t.node == node.id && !node.id.is_empty())
                .map(move |t| format!("{name}: {:?} {} → {}", t.property, t.from, t.to))
        })
        .collect();
    if !moved.is_empty() {
        ui.label(egui::RichText::new("Animated").strong());
        for line in moved {
            ui.label(line);
        }
    }
}

fn problems(ui: &mut Ui, designer: &UiDesigner) {
    let problems = designer.layout.problems();
    let overflows = designer.overflows();
    if problems.is_empty() && overflows.is_empty() {
        ui.colored_label(theme::OK, "No problems.");
        return;
    }
    for problem in problems {
        ui.colored_label(theme::ERROR, problem);
    }
    for over in overflows {
        let name = designer
            .layout
            .node(&over.path)
            .map_or_else(String::new, |n| {
                if n.id.is_empty() {
                    n.kind.name().to_owned()
                } else {
                    n.id.clone()
                }
            });
        ui.colored_label(
            theme::WARNING,
            format!(
                "{name}: “{}” is {:.0} wide in {:.0}",
                over.text, over.width, over.room
            ),
        );
    }
}
