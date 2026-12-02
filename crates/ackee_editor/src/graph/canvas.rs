//! The graph canvas: drawing nodes, wires and comment boxes, and editing them with the
//! mouse and keyboard.
//!
//! - Scroll zooms around the pointer; the middle or right button drags the view.
//! - Click selects (Shift adds); dragging nodes moves them; dragging on empty canvas selects
//!   what the rectangle touches; dragging a comment box's corner resizes it.
//! - Dragging from a pin draws a wire: released on a pin it connects, on empty canvas it
//!   opens the node search for nodes that connect. Space, Tab or a double-click on empty
//!   canvas opens the search too.
//! - Double-clicking a wire adds a reroute; double-clicking a call to one of the graph's
//!   functions opens it.
//! - Delete removes the selection; Ctrl+C / Ctrl+X / Ctrl+V copy, cut and paste as RON;
//!   C comments the selection; F9 toggles breakpoints; Home frames everything; when the
//!   debugger paused this graph, F5 continues and F10 / F11 / Shift+F11 step over, into
//!   and out.

use std::collections::{BTreeMap, BTreeSet};

use ackee_editor_core::Editor;
use ackee_editor_core::graph_debug::{GraphBreakpoint, GraphSection};
use ackee_editor_core::graph_editor::section_name;
use ackee_engine::graph::vm::StepMode;
use ackee_engine::graph::{
    Node, NodeDef, NodeId, NodeKind, NodeRegistry, PinDef, PinDir, PinKind, PinRef,
};
use ackee_engine::reflect::TypeDesc;
use egui::{Align2, Color32, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};

use super::{Drag, GraphTab, Naming, Search};
use crate::theme;

pub use ackee_editor_core::graph_arrange::NODE_WIDTH;
use ackee_editor_core::graph_arrange::{HEADER, REROUTE, ROW, shown_pins};
const PIN_RADIUS: f32 = 5.0;
const MIN_ZOOM: f32 = 0.2;
const MAX_ZOOM: f32 = 2.5;

/// Where a node's parts are, in canvas units.
struct NodeLayout {
    id: NodeId,
    rect: Rect,
    title: String,
    kind: Option<NodeKind>,
    pins: Vec<(PinDef, Pos2)>,
    reroute: bool,
}

fn layout(node: &Node, def: Option<&NodeDef>) -> NodeLayout {
    let origin = pos2(node.pos[0], node.pos[1]);
    if node.key == "flow.Reroute" {
        let rect = Rect::from_min_size(origin, vec2(REROUTE, REROUTE));
        let pins = def
            .map(|d| {
                d.pins
                    .iter()
                    .map(|p| {
                        let at = match p.dir {
                            PinDir::In => rect.left_center(),
                            PinDir::Out => rect.right_center(),
                        };
                        (p.clone(), at)
                    })
                    .collect()
            })
            .unwrap_or_default();
        return NodeLayout {
            id: node.id,
            rect,
            title: String::new(),
            kind: def.map(|d| d.kind),
            pins,
            reroute: true,
        };
    }
    // Split struct outputs show a pin per field.
    let (inputs, outputs) = def.map(|d| shown_pins(node, d)).unwrap_or_default();
    let rows = inputs.len().max(outputs.len()).max(1);
    let rect = Rect::from_min_size(origin, vec2(NODE_WIDTH, HEADER + rows as f32 * ROW + 6.0));
    let row_y = |i: usize| origin.y + HEADER + (i as f32 + 0.5) * ROW;
    let mut pins = Vec::new();
    for (i, pin) in inputs.into_iter().enumerate() {
        pins.push((pin, pos2(rect.left(), row_y(i))));
    }
    for (i, pin) in outputs.into_iter().enumerate() {
        pins.push((pin, pos2(rect.right(), row_y(i))));
    }
    NodeLayout {
        id: node.id,
        rect,
        title: def.map_or_else(|| node.key.clone(), |d| d.title.clone()),
        kind: def.map(|d| d.kind),
        pins,
        reroute: false,
    }
}

pub(super) fn type_color(kind: &PinKind) -> Color32 {
    match kind {
        PinKind::Exec => Color32::from_gray(235),
        PinKind::Wildcard(_) => Color32::from_gray(150),
        // Poses get a colour of their own: they are the one thing on an animation canvas
        // that is a handle rather than a value, and they connect to nothing else.
        PinKind::Pose => Color32::from_rgb(235, 165, 60),
        PinKind::Value(ty) => match ty {
            TypeDesc::Bool => Color32::from_rgb(200, 70, 70),
            TypeDesc::I32 | TypeDesc::I64 | TypeDesc::U32 | TypeDesc::U64 => {
                Color32::from_rgb(80, 210, 200)
            }
            TypeDesc::F32 | TypeDesc::F64 => Color32::from_rgb(140, 220, 90),
            TypeDesc::String | TypeDesc::Asset => Color32::from_rgb(230, 110, 210),
            TypeDesc::Vec2 | TypeDesc::Vec3 | TypeDesc::Vec4 => Color32::from_rgb(240, 200, 70),
            TypeDesc::Quat | TypeDesc::Mat4 => Color32::from_rgb(150, 130, 240),
            TypeDesc::Color => Color32::from_rgb(250, 150, 80),
            TypeDesc::Entity => Color32::from_rgb(90, 150, 250),
            TypeDesc::Enum(_) => Color32::from_rgb(40, 170, 120),
            _ => Color32::from_rgb(120, 140, 170),
        },
    }
}

fn header_color(kind: Option<NodeKind>) -> Color32 {
    match kind {
        Some(NodeKind::Entry) => theme::graph::ENTRY,
        Some(NodeKind::Impure) => theme::graph::IMPURE,
        Some(NodeKind::Pure) => theme::graph::PURE,
        Some(NodeKind::Latent) => theme::graph::LATENT,
        None => theme::graph::UNKNOWN,
    }
}

/// Canvas and screen conversions for a view drawn in `rect`.
#[derive(Clone, Copy)]
struct Frame {
    rect: Rect,
    offset: Vec2,
    zoom: f32,
}

impl Frame {
    fn screen(self, p: Pos2) -> Pos2 {
        self.rect.min + (p.to_vec2() - self.offset) * self.zoom
    }

    fn canvas(self, p: Pos2) -> Pos2 {
        ((p - self.rect.min) / self.zoom + self.offset).to_pos2()
    }

    fn screen_rect(self, r: Rect) -> Rect {
        Rect::from_min_max(self.screen(r.min), self.screen(r.max))
    }
}

fn bezier(from: Pos2, to: Pos2, zoom: f32) -> [Pos2; 4] {
    let bend = ((to.x - from.x).abs() * 0.5).max(40.0 * zoom);
    [from, from + vec2(bend, 0.0), to - vec2(bend, 0.0), to]
}

fn bezier_distance(points: [Pos2; 4], p: Pos2) -> f32 {
    (0..=24)
        .map(|i| {
            let t = i as f32 / 24.0;
            let u = 1.0 - t;
            let at = points[0].to_vec2() * (u * u * u)
                + points[1].to_vec2() * (3.0 * u * u * t)
                + points[2].to_vec2() * (3.0 * u * t * t)
                + points[3].to_vec2() * (t * t * t);
            (at - p.to_vec2()).length()
        })
        .fold(f32::MAX, f32::min)
}

fn literal_text(literal: &ackee_engine::graph::PropertyLiteral) -> String {
    let text = ron::to_string(literal).unwrap_or_default();
    if text.chars().count() > 18 {
        format!("{}...", text.chars().take(15).collect::<String>())
    } else {
        text
    }
}

pub fn show(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    tab: &mut GraphTab,
    registry: &NodeRegistry,
    clipboard: &mut Option<String>,
) {
    let rect = ui.available_rect_before_wrap();
    let response = ui.interact(
        rect,
        egui::Id::new(("graph canvas", tab.id)),
        Sense::click_and_drag(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::graph::CANVAS);
    tab.rect = rect;

    let section = tab.section.clone();
    let asset = tab.doc.asset().clone();
    let Some((_, body)) = asset.bodies().into_iter().find(|(s, _)| s == &section) else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "This graph has no event graphs, functions or macros yet: add one in the panel.",
            FontId::proportional(14.0),
            Color32::from_gray(160),
        );
        return;
    };

    // ----- View ------------------------------------------------------------------------
    let pointer = ui.input(|i| i.pointer.hover_pos());
    if response.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0
            && let Some(at) = pointer
        {
            let before = Frame {
                rect,
                offset: tab.view.offset,
                zoom: tab.view.zoom,
            }
            .canvas(at);
            tab.view.zoom = (tab.view.zoom * (1.0 + scroll * 0.0015)).clamp(MIN_ZOOM, MAX_ZOOM);
            tab.view.offset = before.to_vec2() - (at - rect.min) / tab.view.zoom;
        }
    }
    if response.dragged_by(egui::PointerButton::Middle)
        || response.dragged_by(egui::PointerButton::Secondary)
    {
        tab.view.offset -= response.drag_delta() / tab.view.zoom;
    }

    let layouts: Vec<NodeLayout> = body
        .nodes()
        .iter()
        .map(|n| {
            let def = registry
                .resolve(n, &ackee_engine::graph::GraphContext::new(&asset, &section))
                .ok();
            layout(n, def.as_ref())
        })
        .collect();
    if !tab.framed && rect.width() > 1.0 {
        frame_start(tab, &layouts, rect);
        tab.framed = true;
    }
    if let Some(node) = tab.focus_node.take()
        && let Some(found) = layouts.iter().find(|l| l.id == node)
    {
        tab.view.offset = found.rect.center().to_vec2() - rect.size() / (2.0 * tab.view.zoom);
        tab.selection = BTreeSet::from([node]);
    }
    let frame = Frame {
        rect,
        offset: tab.view.offset,
        zoom: tab.view.zoom,
    };
    if ui.input(|i| i.key_pressed(Key::Home)) && response.hovered() {
        frame_all(tab, &layouts, rect);
    }

    let pin_at = |p: Pos2| -> Option<(PinRef, PinDef, Pos2)> {
        layouts.iter().rev().find_map(|l| {
            l.pins.iter().find_map(|(pin, at)| {
                let screen = frame.screen(*at);
                ((screen - p).length() <= (PIN_RADIUS + 4.0) * frame.zoom.max(0.6))
                    .then(|| (PinRef::new(l.id, &pin.name), pin.clone(), screen))
            })
        })
    };
    let node_at = |p: Pos2| {
        layouts
            .iter()
            .rev()
            .find(|l| frame.screen_rect(l.rect).contains(p))
            .map(|l| l.id)
    };
    let comment_at = |p: Pos2| {
        body.comments().iter().rev().find_map(|c| {
            let r = frame.screen_rect(Rect::from_min_size(
                pos2(c.pos[0], c.pos[1]),
                vec2(c.size[0], c.size[1]),
            ));
            let corner = Rect::from_center_size(r.max, vec2(14.0, 14.0));
            if corner.contains(p) {
                Some((c.id, true))
            } else {
                Rect::from_min_size(r.min, vec2(r.width(), 22.0 * frame.zoom.max(0.6)))
                    .contains(p)
                    .then_some((c.id, false))
            }
        })
    };
    // A wire from a field of a struct output that isn't split starts at the struct pin.
    let pin_position = |pin: &PinRef, dir: PinDir| {
        layouts.iter().find(|l| l.id == pin.node()).and_then(|l| {
            let find = |name: &str| {
                l.pins
                    .iter()
                    .find(|(p, _)| p.name == name && p.dir == dir)
                    .map(|(p, at)| (frame.screen(*at), p.kind.clone()))
            };
            find(pin.pin()).or_else(|| find(pin.pin().split_once('.')?.0))
        })
    };
    let wire_at = |p: Pos2| {
        body.links().iter().find(|link| {
            match (
                pin_position(&link.from, PinDir::Out),
                pin_position(&link.to, PinDir::In),
            ) {
                (Some((a, _)), Some((b, _))) => bezier_distance(bezier(a, b, frame.zoom), p) < 6.0,
                _ => false,
            }
        })
    };

    // ----- Mouse -----------------------------------------------------------------------
    let shift = ui.input(|i| i.modifiers.shift);
    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        tab.drag = if let Some((pin, def, _)) = pin_at(origin) {
            Some(Drag::Wire {
                from: pin,
                dir: def.dir,
                kind: def.kind,
            })
        } else if let Some(node) = node_at(origin) {
            if !tab.selection.contains(&node) {
                if !shift {
                    tab.selection.clear();
                }
                tab.selection.insert(node);
            }
            Some(Drag::Items)
        } else if let Some((comment, corner)) = comment_at(origin) {
            if corner {
                Some(Drag::ResizeComment(comment))
            } else {
                if !tab.selection.contains(&comment) {
                    if !shift {
                        tab.selection.clear();
                    }
                    tab.selection.insert(comment);
                    // A comment box carries the nodes inside it.
                    if let Some(c) = body.comments().iter().find(|c| c.id == comment) {
                        let area = Rect::from_min_size(
                            pos2(c.pos[0], c.pos[1]),
                            vec2(c.size[0], c.size[1]),
                        );
                        tab.selection.extend(
                            layouts
                                .iter()
                                .filter(|l| area.contains_rect(l.rect))
                                .map(|l| l.id),
                        );
                    }
                }
                Some(Drag::Items)
            }
        } else {
            if !shift {
                tab.selection.clear();
            }
            Some(Drag::Select {
                start: frame.canvas(origin),
            })
        };
    }
    if response.dragged_by(egui::PointerButton::Primary) {
        let delta = response.drag_delta() / frame.zoom;
        match &tab.drag {
            Some(Drag::Items) if delta != Vec2::ZERO => {
                let ids: Vec<NodeId> = tab.selection.iter().copied().collect();
                let result = tab.doc.move_items(&section, &ids, [delta.x, delta.y]);
                tab.report(result, "Moved");
            }
            Some(Drag::ResizeComment(id)) if delta != Vec2::ZERO => {
                let id = *id;
                let result = tab.doc.update_comment_box(&section, id, |c| {
                    c.size = [
                        (c.size[0] + delta.x).max(80.0),
                        (c.size[1] + delta.y).max(50.0),
                    ];
                });
                tab.report(result, "Resized");
            }
            _ => {}
        }
    }
    if response.drag_stopped() {
        let released = ui.input(|i| i.pointer.interact_pos());
        match tab.drag.take() {
            Some(Drag::Wire { from, dir, kind }) => {
                if let Some(at) = released {
                    if let Some((to, _, _)) = pin_at(at) {
                        let result = tab.doc.connect(registry, &section, from, to);
                        tab.report(result, "Connected");
                    } else {
                        tab.search = Some(Search {
                            query: String::new(),
                            canvas: frame.canvas(at),
                            screen: at,
                            from: Some((from, dir, kind)),
                            hits_for: None,
                            hits: Vec::new(),
                            focus: true,
                            favourites: None,
                        });
                    }
                }
            }
            Some(Drag::Select { start }) => {
                if let Some(at) = released {
                    let area = Rect::from_two_pos(start, frame.canvas(at));
                    tab.selection.extend(
                        layouts
                            .iter()
                            .filter(|l| area.intersects(l.rect))
                            .map(|l| l.id),
                    );
                }
            }
            Some(Drag::Items | Drag::ResizeComment(_)) | None => {}
        }
        tab.doc.end_interaction();
    }
    if response.clicked()
        && let Some(at) = pointer
    {
        match node_at(at).or_else(|| comment_at(at).map(|(id, _)| id)) {
            Some(id) if shift => {
                if !tab.selection.remove(&id) {
                    tab.selection.insert(id);
                }
            }
            Some(id) => tab.selection = BTreeSet::from([id]),
            None if !shift => tab.selection.clear(),
            None => {}
        }
    }
    if response.double_clicked()
        && let Some(at) = pointer
    {
        if let Some(node) = node_at(at) {
            let key = body.node(node).map(|n| n.key.clone()).unwrap_or_default();
            if let Some(function) = key.strip_prefix("self.call.")
                && asset.function(function).is_some()
            {
                tab.open_section(ackee_engine::graph::Section::Function(function.to_owned()));
                return;
            }
        } else if let Some(link) = wire_at(at).cloned() {
            let spot = frame.canvas(at) - vec2(REROUTE / 2.0, REROUTE / 2.0);
            let result = tab
                .doc
                .insert_reroute(registry, &section, &link, [spot.x, spot.y]);
            tab.report(result, "Added a reroute");
        } else {
            open_search(tab, frame, at, None);
        }
    }
    if response.secondary_clicked()
        && let Some(at) = pointer
    {
        tab.menu_at = frame.canvas(at);
        if let Some(node) = node_at(at)
            && !tab.selection.contains(&node)
        {
            tab.selection = BTreeSet::from([node]);
        }
    }

    // ----- Drawing -----------------------------------------------------------------------
    draw_grid(&painter, frame);
    for comment in body.comments() {
        let r = frame.screen_rect(Rect::from_min_size(
            pos2(comment.pos[0], comment.pos[1]),
            vec2(comment.size[0], comment.size[1]),
        ));
        let [cr, cg, cb, ca] = comment.color.unwrap_or([0.35, 0.4, 0.5, 0.35]);
        let tint = Color32::from_rgba_unmultiplied(
            (cr * 255.0) as u8,
            (cg * 255.0) as u8,
            (cb * 255.0) as u8,
            (ca * 255.0) as u8,
        );
        painter.rect_filled(r, 4.0, tint);
        let stroke = if tab.selection.contains(&comment.id) {
            Stroke::new(2.0, theme::ACCENT)
        } else {
            Stroke::new(1.0, Color32::from_white_alpha(60))
        };
        painter.rect_stroke(r, 4.0, stroke, StrokeKind::Inside);
        painter.text(
            r.min + vec2(8.0, 4.0),
            Align2::LEFT_TOP,
            &comment.text,
            FontId::proportional((14.0 * frame.zoom).clamp(8.0, 28.0)),
            Color32::from_white_alpha(220),
        );
    }

    let debug = DebugState::read(editor, tab);
    for link in body.links() {
        if let (Some((a, kind)), Some((b, _))) = (
            pin_position(&link.from, PinDir::Out),
            pin_position(&link.to, PinDir::In),
        ) {
            // A pose wire carries the whole character's motion, so it is drawn as heavily as
            // an execution wire rather than as one more value.
            let width = if kind.is_exec() || kind.is_pose() {
                3.0
            } else {
                2.0
            } * frame.zoom.clamp(0.5, 1.5);
            let highlighted =
                debug.traced.contains(&link.from.node()) && debug.traced.contains(&link.to.node());
            let color = if highlighted {
                theme::graph::TRACED
            } else {
                type_color(&kind)
            };
            painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                bezier(a, b, frame.zoom),
                false,
                Color32::TRANSPARENT,
                Stroke::new(width, color),
            ));
        }
    }

    let font = FontId::proportional((13.0 * frame.zoom).clamp(6.0, 26.0));
    let small = FontId::proportional((12.0 * frame.zoom).clamp(6.0, 24.0));
    for l in &layouts {
        let r = frame.screen_rect(l.rect);
        if !r.intersects(rect) {
            continue;
        }
        let node = body.node(l.id).expect("laid out from the body");
        let selected = tab.selection.contains(&l.id);
        if l.reroute {
            painter.circle_filled(
                r.center(),
                REROUTE * 0.45 * frame.zoom,
                Color32::from_gray(200),
            );
        } else {
            painter.rect_filled(r, 6.0, theme::graph::NODE);
            let header = Rect::from_min_size(r.min, vec2(r.width(), HEADER * frame.zoom));
            painter.rect_filled(header, 6.0, header_color(l.kind));
            painter.text(
                header.left_center() + vec2(18.0 * frame.zoom, 0.0),
                Align2::LEFT_CENTER,
                &l.title,
                font.clone(),
                Color32::WHITE,
            );
            if l.kind.is_none() {
                painter.text(
                    r.left_bottom() + vec2(6.0, -4.0),
                    Align2::LEFT_BOTTOM,
                    "unknown node",
                    small.clone(),
                    theme::ERROR,
                );
            }
            if let Some(note) = &node.comment {
                painter.text(
                    r.left_top() - vec2(0.0, 4.0),
                    Align2::LEFT_BOTTOM,
                    note,
                    small.clone(),
                    Color32::from_gray(190),
                );
            }
        }
        for (pin, at) in &l.pins {
            let at = frame.screen(*at);
            let color = type_color(&pin.kind);
            let wired = match pin.dir {
                PinDir::In => body.links_to(l.id, &pin.name).next().is_some(),
                PinDir::Out => body.links_from(l.id, &pin.name).next().is_some(),
            };
            let radius = PIN_RADIUS * frame.zoom.clamp(0.6, 1.5);
            if pin.kind.is_exec() {
                let points = vec![
                    at + vec2(-radius, -radius),
                    at + vec2(radius, 0.0),
                    at + vec2(-radius, radius),
                ];
                if wired {
                    painter.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
                } else {
                    painter.add(egui::Shape::closed_line(points, Stroke::new(1.5, color)));
                }
            } else if pin.kind.is_pose() {
                // A diamond, so a pose pin is told from a value pin without reading its colour.
                let points = vec![
                    at + vec2(0.0, -radius * 1.3),
                    at + vec2(radius * 1.3, 0.0),
                    at + vec2(0.0, radius * 1.3),
                    at + vec2(-radius * 1.3, 0.0),
                ];
                if wired {
                    painter.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
                } else {
                    painter.add(egui::Shape::closed_line(points, Stroke::new(1.5, color)));
                }
            } else if wired {
                painter.circle_filled(at, radius, color);
            } else {
                painter.circle_stroke(at, radius, Stroke::new(1.5, color));
            }
            if l.reroute {
                continue;
            }
            let label = match (pin.dir, node.pins.get(&pin.name)) {
                (_, _) if pin.kind.is_exec() && (pin.name == "exec" || pin.name == "then") => {
                    String::new()
                }
                (PinDir::In, Some(literal)) if !wired => {
                    format!("{} = {}", pin.name, literal_text(literal))
                }
                _ => pin.name.clone(),
            };
            let (anchor, offset) = match pin.dir {
                PinDir::In => (Align2::LEFT_CENTER, vec2(10.0 * frame.zoom, 0.0)),
                PinDir::Out => (Align2::RIGHT_CENTER, vec2(-10.0 * frame.zoom, 0.0)),
            };
            painter.text(
                at + offset,
                anchor,
                label,
                small.clone(),
                Color32::from_gray(215),
            );
        }

        // Debugger overlays.
        if debug.breakpoints.contains(&l.id) {
            painter.circle_filled(
                r.left_top() + vec2(9.0, HEADER * 0.5) * frame.zoom,
                5.0 * frame.zoom.clamp(0.6, 1.4),
                theme::graph::BREAKPOINT,
            );
        }
        let outline = if debug.paused_at == Some(l.id) {
            Some(Stroke::new(3.0, theme::graph::PAUSED))
        } else if debug.callers.contains(&l.id) {
            Some(Stroke::new(2.0, theme::graph::CALLER))
        } else if selected {
            Some(Stroke::new(2.0, theme::ACCENT))
        } else if debug.traced.contains(&l.id) {
            Some(Stroke::new(2.0, theme::graph::TRACED))
        } else {
            None
        };
        if let Some(stroke) = outline {
            painter.rect_stroke(r.expand(2.0), 7.0, stroke, StrokeKind::Outside);
        }
    }

    // A value on a hovered pin while the debugger holds this graph.
    if debug.paused_here
        && let Some(at) = pointer
        && let Some((pin, def, screen)) = pin_at(at)
        && def.dir == PinDir::Out
        && let Some(value) = editor.graph_pin_value(&section, pin.node(), pin.pin())
    {
        let text = format!("{} = {value}", pin.pin());
        let galley = painter.layout_no_wrap(text, FontId::monospace(13.0), Color32::WHITE);
        let area = Rect::from_min_size(screen + vec2(12.0, -24.0), galley.size() + vec2(10.0, 6.0));
        painter.rect_filled(area, 3.0, Color32::from_black_alpha(220));
        painter.galley(area.min + vec2(5.0, 3.0), galley, Color32::WHITE);
    }

    if let (Some(Drag::Wire { from, dir, kind }), Some(at)) = (&tab.drag, pointer)
        && let Some((start, _)) = pin_position(from, *dir)
    {
        let points = match dir {
            PinDir::Out => bezier(start, at, frame.zoom),
            PinDir::In => bezier(at, start, frame.zoom),
        };
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
            points,
            false,
            Color32::TRANSPARENT,
            Stroke::new(2.0, type_color(kind)),
        ));
    }
    if let (Some(Drag::Select { start }), Some(at)) = (&tab.drag, pointer) {
        let area = Rect::from_two_pos(frame.screen(*start), at);
        painter.rect_filled(area, 0.0, theme::ACCENT.gamma_multiply(0.12));
        painter.rect_stroke(
            area,
            0.0,
            Stroke::new(1.0, theme::ACCENT),
            StrokeKind::Inside,
        );
    }
    painter.text(
        rect.left_top() + vec2(10.0, 8.0),
        Align2::LEFT_TOP,
        format!("{}  ·  {:.0}%", section_name(&section), frame.zoom * 100.0),
        FontId::proportional(13.0),
        Color32::from_gray(170),
    );
    if let Some(message) = &debug.status {
        painter.text(
            rect.left_bottom() + vec2(10.0, -8.0),
            Align2::LEFT_BOTTOM,
            message,
            FontId::proportional(13.0),
            theme::graph::PAUSED,
        );
    }

    // ----- Context menu and keys -------------------------------------------------------
    response.context_menu(|ui| context_menu(ui, editor, tab, registry, clipboard, frame));
    // Anywhere over the canvas's own layer, nodes and the minimap included: a popup or a
    // window above it takes the keys instead.
    let keys_here = (ui.rect_contains_pointer(frame.rect) || response.has_focus())
        && !ui.ctx().egui_wants_keyboard_input()
        && tab.search.is_none();
    if keys_here {
        keyboard(ui, editor, tab, clipboard, frame, pointer);
    }
    minimap(ui, tab, &layouts, frame);
    search_popup(ui, editor, tab, registry);
}

/// The minimap: every node of the section in the canvas's bottom-right corner, with the
/// view's outline; clicking or dragging on it moves the view there.
fn minimap(ui: &egui::Ui, tab: &mut GraphTab, layouts: &[NodeLayout], frame: Frame) {
    const SIZE: Vec2 = vec2(180.0, 120.0);
    if layouts.is_empty() || frame.rect.width() < 2.0 * SIZE.x || frame.rect.height() < 2.0 * SIZE.y
    {
        return;
    }
    let view = Rect::from_min_size(frame.canvas(frame.rect.min), frame.rect.size() / frame.zoom);
    let world = layouts
        .iter()
        .fold(view, |r, l| r.union(l.rect))
        .expand(40.0);
    let area = Rect::from_min_size(frame.rect.max - SIZE - vec2(12.0, 12.0), SIZE);
    let scale = (SIZE.x / world.width()).min(SIZE.y / world.height());
    let to_map = |p: Pos2| area.min + (p - world.min) * scale;
    let painter = ui.painter_at(area);
    painter.rect_filled(area, 4.0, theme::graph::CANVAS.gamma_multiply(0.85));
    painter.rect_stroke(
        area,
        4.0,
        Stroke::new(1.0, Color32::from_gray(90)),
        StrokeKind::Inside,
    );
    for l in layouts {
        let r = Rect::from_min_max(to_map(l.rect.min), to_map(l.rect.max));
        let fill = if tab.selection.contains(&l.id) {
            theme::ACCENT
        } else {
            header_color(l.kind)
        };
        painter.rect_filled(r, 1.0, fill);
    }
    let outline = Rect::from_min_max(to_map(view.min), to_map(view.max));
    painter.rect_stroke(
        outline,
        1.0,
        Stroke::new(1.0, Color32::WHITE),
        StrokeKind::Inside,
    );
    let response = ui.interact(
        area,
        egui::Id::new(("graph minimap", tab.id)),
        Sense::click_and_drag(),
    );
    if (response.clicked() || response.dragged())
        && let Some(at) = response.interact_pointer_pos()
    {
        let target = world.min + (at - area.min) / scale;
        tab.view.offset = target.to_vec2() - view.size() / 2.0;
    }
}

/// The debugger's view of this graph this frame.
#[derive(Default)]
struct DebugState {
    breakpoints: BTreeSet<NodeId>,
    paused_here: bool,
    paused_at: Option<NodeId>,
    callers: BTreeSet<NodeId>,
    traced: BTreeSet<NodeId>,
    status: Option<String>,
}

impl DebugState {
    fn read(editor: &mut Editor, tab: &GraphTab) -> Self {
        let mut state = Self::default();
        let Some(type_name) = &tab.type_name else {
            return state;
        };
        let section = GraphSection::from_section(&tab.section);
        state.breakpoints = editor
            .graph_breakpoints()
            .filter(|b| &b.graph == type_name && Some(&b.section) == section.as_ref())
            .map(|b| NodeId(b.node))
            .collect();
        let pause = editor
            .graph_pause()
            .filter(|p| &p.type_name == type_name)
            .cloned();
        if let Some(pause) = &pause {
            state.paused_here = true;
            for (i, frame) in pause.stack.iter().enumerate() {
                if frame.section == tab.section {
                    if i == 0 {
                        state.paused_at = Some(frame.node);
                    } else {
                        state.callers.insert(frame.node);
                    }
                }
            }
            state.status = Some(format!(
                "Paused in {} — F5 continue, F10 over, F11 into, Shift+F11 out",
                section_name(&pause.stack[0].section)
            ));
        }
        let entity = pause.map(|p| p.entity).or_else(|| editor.selection());
        if let Some(entity) = entity {
            let trace = editor.graph_trace(entity, type_name);
            if let Some(last) = trace.iter().map(|t| t.tick).max() {
                state.traced = trace
                    .iter()
                    .filter(|t| t.tick + 1 >= last && t.section == tab.section)
                    .map(|t| t.node)
                    .collect();
            }
        }
        state
    }
}

fn draw_grid(painter: &egui::Painter, frame: Frame) {
    let spacing = 40.0;
    let step = spacing * frame.zoom;
    if step < 8.0 {
        return;
    }
    let color = theme::graph::GRID;
    let start = frame.canvas(frame.rect.min);
    let first = pos2(
        (start.x / spacing).floor() * spacing,
        (start.y / spacing).floor() * spacing,
    );
    let mut x = frame.screen(first).x;
    while x < frame.rect.right() {
        painter.line_segment(
            [pos2(x, frame.rect.top()), pos2(x, frame.rect.bottom())],
            Stroke::new(1.0, color),
        );
        x += step;
    }
    let mut y = frame.screen(first).y;
    while y < frame.rect.bottom() {
        painter.line_segment(
            [pos2(frame.rect.left(), y), pos2(frame.rect.right(), y)],
            Stroke::new(1.0, color),
        );
        y += step;
    }
}

fn frame_all(tab: &mut GraphTab, layouts: &[NodeLayout], rect: Rect) {
    let Some(bounds) = layouts.iter().map(|l| l.rect).reduce(|a, b| a.union(b)) else {
        return;
    };
    let bounds = bounds.expand(60.0);
    let zoom = (rect.width() / bounds.width())
        .min(rect.height() / bounds.height())
        .clamp(MIN_ZOOM, 1.0);
    tab.view.zoom = zoom;
    tab.view.offset = bounds.center().to_vec2() - rect.size() / (2.0 * zoom);
}

/// Fits the whole graph if it's small enough to read, otherwise shows where it starts.
fn frame_start(tab: &mut GraphTab, layouts: &[NodeLayout], rect: Rect) {
    let Some(bounds) = layouts.iter().map(|l| l.rect).reduce(|a, b| a.union(b)) else {
        return;
    };
    let bounds = bounds.expand(60.0);
    let fit = (rect.width() / bounds.width()).min(rect.height() / bounds.height());
    if fit >= 0.6 {
        frame_all(tab, layouts, rect);
        return;
    }
    tab.view.zoom = 0.75;
    // Start at the first event (or function entry), a little in from the top left.
    let start = layouts
        .iter()
        .filter(|l| l.kind == Some(NodeKind::Entry))
        .min_by(|a, b| {
            (a.rect.min.y, a.rect.min.x)
                .partial_cmp(&(b.rect.min.y, b.rect.min.x))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map_or(bounds.min, |l| l.rect.min);
    tab.view.offset = start.to_vec2() - vec2(120.0, 80.0);
}

fn open_search(
    tab: &mut GraphTab,
    frame: Frame,
    at: Pos2,
    from: Option<(PinRef, PinDir, PinKind)>,
) {
    tab.search = Some(Search {
        query: String::new(),
        canvas: frame.canvas(at),
        screen: at,
        from,
        hits_for: None,
        hits: Vec::new(),
        focus: true,
        favourites: None,
    });
}

fn selected_nodes(tab: &GraphTab) -> Vec<NodeId> {
    tab.selection.iter().copied().collect()
}

fn toggle_breakpoints(editor: &mut Editor, tab: &mut GraphTab) {
    let (Some(graph), Some(section)) = (
        tab.type_name.clone(),
        GraphSection::from_section(&tab.section),
    ) else {
        tab.message = Some(Err(
            "breakpoints need a graph that belongs to the project's graph modules".into(),
        ));
        return;
    };
    for node in selected_nodes(tab) {
        let breakpoint = GraphBreakpoint {
            graph: graph.clone(),
            section: section.clone(),
            node: node.0,
        };
        let on = !editor.graph_breakpoints().any(|b| b == &breakpoint);
        editor.set_graph_breakpoint(breakpoint, on);
    }
}

fn copy_selection(tab: &mut GraphTab, ui: &egui::Ui, clipboard: &mut Option<String>) -> bool {
    match tab.doc.copy(&tab.section, &selected_nodes(tab)) {
        Ok(text) => {
            ui.ctx().copy_text(text.clone());
            *clipboard = Some(text);
            true
        }
        Err(error) => {
            tab.message = Some(Err(error));
            false
        }
    }
}

fn paste(tab: &mut GraphTab, text: &str, at: Pos2) {
    let section = tab.section.clone();
    let result = tab.doc.paste(&section, text, [at.x, at.y]);
    if let Some(ids) = tab.report(result, "Pasted") {
        tab.selection = ids.into_iter().collect();
    }
}

fn keyboard(
    ui: &egui::Ui,
    editor: &mut Editor,
    tab: &mut GraphTab,
    clipboard: &mut Option<String>,
    frame: Frame,
    pointer: Option<Pos2>,
) {
    let section = tab.section.clone();
    let at = pointer.unwrap_or(frame.rect.center());
    let (command, shift, pasted, cut, copied) = ui.input(|i| {
        let pasted = i.events.iter().find_map(|e| match e {
            egui::Event::Paste(text) => Some(text.clone()),
            _ => None,
        });
        (
            i.modifiers.command,
            i.modifiers.shift,
            pasted,
            i.events.iter().any(|e| matches!(e, egui::Event::Cut)),
            i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
        )
    });
    let key = |k: Key| ui.input(|i| i.key_pressed(k));
    if (key(Key::Delete) || key(Key::Backspace)) && !tab.selection.is_empty() {
        let result = tab.doc.remove(&section, &selected_nodes(tab));
        tab.report(result, "Deleted");
        tab.selection.clear();
    }
    if copied || (command && key(Key::C)) {
        copy_selection(tab, ui, clipboard);
    }
    if (cut || (command && key(Key::X))) && copy_selection(tab, ui, clipboard) {
        let result = tab.doc.remove(&section, &selected_nodes(tab));
        tab.report(result, "Cut");
        tab.selection.clear();
    }
    if let Some(text) = pasted.or_else(|| {
        (command && key(Key::V))
            .then(|| clipboard.clone())
            .flatten()
    }) {
        paste(tab, &text, frame.canvas(at));
    }
    if command && key(Key::D) && !tab.selection.is_empty() {
        let result = tab.doc.duplicate(&section, &selected_nodes(tab));
        if let Some(ids) = tab.report(result, "Duplicated") {
            tab.selection = ids.into_iter().collect();
        }
    }
    if !command && (key(Key::Space) || key(Key::Tab)) {
        open_search(tab, frame, at, None);
    }
    if !command && key(Key::C) && !tab.selection.is_empty() {
        let result = tab
            .doc
            .comment_selection(&section, &selected_nodes(tab), "Comment");
        tab.report(result, "Commented");
    }
    if key(Key::F9) {
        toggle_breakpoints(editor, tab);
    }
    if editor.graph_pause().is_some() {
        let mode = if key(Key::F5) {
            Some(StepMode::Continue)
        } else if key(Key::F10) {
            Some(StepMode::Over)
        } else if key(Key::F11) {
            Some(if shift { StepMode::Out } else { StepMode::Into })
        } else {
            None
        };
        if let Some(mode) = mode {
            editor.graph_step(mode);
        }
    }
}

fn context_menu(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    tab: &mut GraphTab,
    registry: &NodeRegistry,
    clipboard: &mut Option<String>,
    frame: Frame,
) {
    let section = tab.section.clone();
    let at = tab.menu_at;
    if ui.button("Add Node...").clicked() {
        open_search(tab, frame, frame.screen(at), None);
        ui.close();
    }
    if ui.button("Add Comment").clicked() {
        let result = tab
            .doc
            .add_comment_box(&section, [at.x, at.y], [320.0, 180.0], "Comment");
        tab.report(result, "Added a comment");
        ui.close();
    }
    if ui
        .add_enabled(
            clipboard.is_some(),
            egui::Button::new("Paste").shortcut_text(crate::keymap::platform_text("Ctrl+V")),
        )
        .clicked()
    {
        if let Some(text) = clipboard.clone() {
            paste(tab, &text, at);
        }
        ui.close();
    }
    if ui.button("Auto Arrange").clicked() {
        let result = tab.doc.auto_arrange(registry, &section);
        tab.report(result, "Arranged the graph");
        ui.close();
    }
    if ui.button("Add Bookmark").clicked() {
        add_bookmark(editor, tab);
        ui.close();
    }
    if tab.selection.is_empty() {
        return;
    }
    ui.separator();
    if ui
        .add(egui::Button::new("Duplicate").shortcut_text(crate::keymap::platform_text("Ctrl+D")))
        .clicked()
    {
        let result = tab.doc.duplicate(&section, &selected_nodes(tab));
        if let Some(ids) = tab.report(result, "Duplicated") {
            tab.selection = ids.into_iter().collect();
        }
        ui.close();
    }
    ui.menu_button("Arrange", |ui| {
        use ackee_editor_core::graph_arrange::Alignment;
        for (alignment, label) in [
            (Alignment::Left, "Align Left"),
            (Alignment::Centre, "Align Centre"),
            (Alignment::Right, "Align Right"),
            (Alignment::Top, "Align Top"),
            (Alignment::Middle, "Align Middle"),
            (Alignment::Bottom, "Align Bottom"),
        ] {
            if ui.button(label).clicked() {
                let result = tab
                    .doc
                    .align(registry, &section, &selected_nodes(tab), alignment);
                tab.report(result, "Aligned");
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Straighten Connections").clicked() {
            let result = tab.doc.straighten(registry, &section, &selected_nodes(tab));
            tab.report(result, "Straightened");
            ui.close();
        }
    });
    if ui
        .add(egui::Button::new("Copy").shortcut_text(crate::keymap::platform_text("Ctrl+C")))
        .clicked()
    {
        copy_selection(tab, ui, clipboard);
        ui.close();
    }
    if ui
        .add(egui::Button::new("Delete").shortcut_text("Del"))
        .clicked()
    {
        let result = tab.doc.remove(&section, &selected_nodes(tab));
        tab.report(result, "Deleted");
        tab.selection.clear();
        ui.close();
    }
    if ui
        .add(egui::Button::new("Comment Selection").shortcut_text("C"))
        .clicked()
    {
        let result = tab
            .doc
            .comment_selection(&section, &selected_nodes(tab), "Comment");
        tab.report(result, "Commented");
        ui.close();
    }
    if ui.button("Collapse to Function...").clicked() {
        tab.naming = Some((Naming::Collapse, "NewFunction".into()));
        ui.close();
    }
    if ui.button("Collapse to Macro...").clicked() {
        tab.naming = Some((Naming::CollapseMacro, "NewMacro".into()));
        ui.close();
    }
    if ui
        .add(egui::Button::new("Toggle Breakpoint").shortcut_text("F9"))
        .clicked()
    {
        toggle_breakpoints(editor, tab);
        ui.close();
    }
    if tab.selection.len() == 1
        && let Some(node) = tab.selection.first().copied()
        && let Some(key) = tab
            .doc
            .asset()
            .bodies()
            .into_iter()
            .find(|(s, _)| s == &section)
            .and_then(|(_, b)| b.node(node).map(|n| n.key.clone()))
        && ui.button("Find References to This Node").clicked()
    {
        tab.references = tab
            .doc
            .find_references(&ackee_editor_core::graph_editor::Reference::Key(key));
        ui.close();
    }
    // Wires at the selected node's pins.
    if tab.selection.len() == 1
        && let Some(node) = tab.selection.first().copied()
        && let Some(def) = tab.doc.resolve(registry, &section, node)
    {
        let graph = tab
            .doc
            .asset()
            .bodies()
            .into_iter()
            .find(|(s, _)| s == &section)
            .and_then(|(_, b)| b.node(node).cloned());
        let value_pins: Vec<_> = def
            .pins
            .iter()
            .filter(|p| matches!(p.kind, PinKind::Value(_)))
            .cloned()
            .collect();
        if !value_pins.is_empty() {
            ui.menu_button("Promote to Variable", |ui| {
                for pin in &value_pins {
                    let dir = if pin.dir == PinDir::In { "in" } else { "out" };
                    if ui.button(format!("{} ({dir})", pin.name)).clicked() {
                        tab.naming = Some((
                            Naming::Promote(PinRef::new(node, &pin.name), pin.dir),
                            format!("New{}", pin.name),
                        ));
                        ui.close();
                    }
                }
            });
        }
        let structs: Vec<&PinDef> = def
            .pins
            .iter()
            .filter(|p| matches!(p.kind, PinKind::Value(TypeDesc::Struct(_))))
            .collect();
        if let Some(graph) = &graph
            && !structs.is_empty()
        {
            ui.menu_button("Split Struct Pin", |ui| {
                for pin in structs {
                    let input = pin.dir == PinDir::In;
                    let split = if input {
                        graph.split_inputs.contains(&pin.name)
                    } else {
                        graph.split.contains(&pin.name)
                    };
                    let side = if input { "input" } else { "output" };
                    let label = if split {
                        format!("Recombine {} ({side})", pin.name)
                    } else {
                        format!("Split {} ({side})", pin.name)
                    };
                    if ui.button(label).clicked() {
                        let result = match (input, split) {
                            (true, true) => tab.doc.recombine_input(&section, node, &pin.name),
                            (true, false) => {
                                tab.doc.split_input(registry, &section, node, &pin.name)
                            }
                            (false, true) => tab.doc.recombine_pin(&section, node, &pin.name),
                            (false, false) => {
                                tab.doc.split_pin(registry, &section, node, &pin.name)
                            }
                        };
                        tab.report(result, if split { "Recombined" } else { "Split" });
                        ui.close();
                    }
                }
            });
        }
        ui.menu_button("Disconnect Pin", |ui| {
            for pin in &def.pins {
                if ui.button(format!("{} ({:?})", pin.name, pin.dir)).clicked() {
                    let result = tab.doc.disconnect(&section, &PinRef::new(node, &pin.name));
                    tab.report(result, "Disconnected");
                    ui.close();
                }
            }
        });
    }
}

/// The node search's heading for starred nodes.
const FAVOURITES: &str = "Favourites";

/// Remembers the view of this section in the project's user file.
fn add_bookmark(editor: &Editor, tab: &mut GraphTab) {
    let Some(section) = GraphSection::from_section(&tab.section) else {
        return;
    };
    let graph = editor
        .project()
        .and_then(|p| tab.doc.path().strip_prefix(&p.dir).ok())
        .map(|p| p.to_string_lossy().replace('\\', "/"));
    let Some(graph) = graph else {
        tab.message = Some(Err("open a project to keep bookmarks".into()));
        return;
    };
    let result = editor.update_user_file(|file| {
        let name = format!(
            "{} {}",
            section_name(&tab.section),
            file.graph_bookmarks.len() + 1
        );
        file.graph_bookmarks
            .push(ackee_editor_core::graph_debug::GraphBookmark {
                name,
                graph,
                section,
                offset: [tab.view.offset.x, tab.view.offset.y],
                zoom: tab.view.zoom,
            });
    });
    tab.report(result, "Bookmarked");
}

fn search_popup(ui: &egui::Ui, editor: &Editor, tab: &mut GraphTab, registry: &NodeRegistry) {
    let Some(search) = &mut tab.search else {
        return;
    };
    let section = tab.section.clone();
    let favourites = search
        .favourites
        .get_or_insert_with(|| editor.user_file().palette_favourites)
        .clone();
    if search.hits_for.as_deref() != Some(search.query.as_str()) {
        let filter = search.from.as_ref().map(|(_, dir, kind)| (*dir, kind));
        search.hits = tab.doc.search(registry, &section, &search.query, filter);
        // Starred nodes come first, under their own heading.
        for hit in &mut search.hits {
            if favourites.contains(&hit.entry.key) {
                hit.entry.category = FAVOURITES.to_owned();
            }
        }
        search
            .hits
            .sort_by_key(|hit| hit.entry.category != FAVOURITES);
        search.hits.truncate(60);
        search.hits_for = Some(search.query.clone());
    }
    let mut star = None;
    let mut chosen = None;
    let mut close = false;
    let area = egui::Area::new(egui::Id::new(("graph search", tab.id)))
        .fixed_pos(search.screen)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(320.0);
                let field = crate::widgets::filter_field(
                    ui,
                    &mut search.query,
                    "Search nodes",
                    f32::INFINITY,
                );
                if search.focus {
                    field.request_focus();
                    search.focus = false;
                }
                if ui.input(|i| i.key_pressed(Key::Escape)) {
                    close = true;
                }
                if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    chosen = search.hits.first().cloned();
                }
                // Dragged from a pin, the list is only the nodes that pin can connect to.
                if let Some((pin, _, kind)) = &search.from {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        crate::widgets::dot(ui, type_color(kind));
                        ui.label(
                            egui::RichText::new(format!(
                                "Nodes that connect to `{}` ({kind})",
                                pin.pin()
                            ))
                            .size(11.0)
                            .color(theme::TEXT_TERTIARY),
                        );
                    });
                }
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        // Grouped by category, in the order the best hits put them, so the
                        // first row is still the one Enter takes.
                        let mut categories: Vec<&str> = Vec::new();
                        for hit in &search.hits {
                            if !categories.contains(&hit.entry.category.as_str()) {
                                categories.push(&hit.entry.category);
                            }
                        }
                        let mut first = true;
                        for category in categories {
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(category.to_uppercase())
                                    .monospace()
                                    .size(9.5)
                                    .color(theme::TEXT_TERTIARY),
                            );
                            for hit in search.hits.iter().filter(|h| h.entry.category == category) {
                                let (rect, response) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), theme::ROW),
                                    Sense::click(),
                                );
                                if first {
                                    ui.painter().rect_filled(rect, 4.0, theme::ACCENT_TINT);
                                } else if response.hovered() {
                                    ui.painter().rect_filled(rect, 4.0, theme::HOVER);
                                }
                                ui.painter().with_clip_rect(rect).text(
                                    pos2(rect.left() + 8.0, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    &hit.entry.title,
                                    FontId::proportional(12.5),
                                    if first {
                                        theme::TEXT
                                    } else {
                                        theme::TEXT_SECONDARY
                                    },
                                );
                                if first {
                                    ui.painter().text(
                                        pos2(rect.right() - 8.0, rect.center().y),
                                        Align2::RIGHT_CENTER,
                                        "Enter",
                                        FontId::monospace(10.0),
                                        theme::TEXT_TERTIARY,
                                    );
                                }
                                first = false;
                                let starred = favourites.contains(&hit.entry.key);
                                let star_rect = Rect::from_center_size(
                                    pos2(rect.right() - 50.0, rect.center().y),
                                    vec2(16.0, 16.0),
                                );
                                let star_response = ui
                                    .interact(
                                        star_rect,
                                        egui::Id::new(("favourite", &hit.entry.key)),
                                        Sense::click(),
                                    )
                                    .on_hover_text(if starred {
                                        "Remove from favourites"
                                    } else {
                                        "Add to favourites"
                                    });
                                if starred || response.hovered() || star_response.hovered() {
                                    ui.painter().text(
                                        star_rect.center(),
                                        Align2::CENTER_CENTER,
                                        if starred { "★" } else { "☆" },
                                        FontId::proportional(12.0),
                                        theme::TEXT_SECONDARY,
                                    );
                                }
                                if star_response.clicked() {
                                    star = Some((hit.entry.key.clone(), !starred));
                                } else if response.on_hover_text(&hit.entry.key).clicked() {
                                    chosen = Some(hit.clone());
                                }
                            }
                        }
                        if search.hits.is_empty() {
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new("No node matches").color(theme::TEXT_TERTIARY),
                            );
                        }
                    });
            });
        });
    if let Some((key, on)) = star {
        let result = editor.update_user_file(|file| {
            if on {
                file.palette_favourites.insert(key.clone());
            } else {
                file.palette_favourites.remove(&key);
            }
        });
        if let Some(search) = &mut tab.search {
            search.favourites = None;
            search.hits_for = None;
        }
        tab.report(result, if on { "Starred" } else { "Unstarred" });
        return;
    }
    if area.response.clicked_elsewhere() && chosen.is_none() {
        close = true;
    }
    if let Some(hit) = chosen {
        let search = tab.search.take().expect("open");
        let pos = [search.canvas.x, search.canvas.y];
        let settings: BTreeMap<_, _> = hit.entry.settings.clone();
        let result = match &search.from {
            Some((pin, dir, _)) => tab.doc.add_connected_node(
                registry,
                &section,
                pin,
                *dir,
                &hit.entry.key,
                settings,
                pos,
            ),
            None => tab.doc.add_node(&section, &hit.entry.key, pos, settings),
        };
        if let Some(id) = tab.report(result, "Added a node") {
            tab.selection = BTreeSet::from([id]);
        }
    } else if close {
        tab.search = None;
    }
}
