//! Controls the panels share: icon buttons, tool buttons, chips, segmented switches, count
//! badges and the component card, all drawn from [`crate::theme`].

use egui::{Align2, Color32, CornerRadius, FontId, Rect, Response, Sense, Stroke, Ui, Vec2};

use crate::icons::{self, Icon};
use crate::theme;

/// Paints `icon` at the usual size, in `color`, as one item of the layout.
pub fn icon(ui: &mut Ui, icon: Icon, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(theme::ICON), Sense::hover());
    icons::paint(ui.painter(), rect, icon, color);
    response
}

/// A borderless button that is only an icon; `tooltip` says what it does.
pub fn icon_button(ui: &mut Ui, icon: Icon, tooltip: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(24.0, theme::CONTROL), Sense::click());
    // An icon says nothing to a screen reader: its tooltip is its name.
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tooltip));
    let enabled = ui.is_enabled();
    if enabled && response.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(theme::RADIUS), theme::HOVER);
    }
    let color = match (enabled, response.hovered()) {
        (false, _) => theme::TEXT_DISABLED,
        (true, true) => theme::TEXT,
        (true, false) => theme::TEXT_SECONDARY,
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(rect.center(), Vec2::splat(theme::ICON)),
        icon,
        color,
    );
    response.on_hover_text(tooltip)
}

/// An icon button that stays lit while `on`: a viewport overlay, a console filter.
pub fn icon_toggle(ui: &mut Ui, on: &mut bool, icon: Icon, tooltip: &str) -> Response {
    let (rect, mut response) =
        ui.allocate_exact_size(egui::vec2(24.0, theme::CONTROL), Sense::click());
    let is_on = *on;
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, is_on, tooltip)
    });
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let radius = CornerRadius::same(theme::RADIUS);
    if *on {
        ui.painter().rect_filled(rect, radius, theme::ACCENT_TINT);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, radius, theme::HOVER);
    }
    let color = if *on {
        theme::ACCENT
    } else if response.hovered() {
        theme::TEXT
    } else {
        theme::TEXT_TERTIARY
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(rect.center(), Vec2::splat(theme::ICON)),
        icon,
        color,
    );
    response.on_hover_text(tooltip)
}

/// One of a group of tools, filled with the accent while it is the active one.
pub fn tool_button(ui: &mut Ui, selected: bool, icon: Icon, tooltip: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(28.0, 24.0), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, tooltip)
    });
    let radius = CornerRadius::same(theme::RADIUS);
    let enabled = ui.is_enabled();
    let (fill, color) = match (selected, enabled, response.hovered()) {
        (true, true, _) => (Some(theme::ACCENT), theme::ON_ACCENT),
        (true, false, _) => (Some(theme::LINE), theme::TEXT_TERTIARY),
        (false, false, _) => (None, theme::TEXT_DISABLED),
        (false, true, true) => (Some(theme::HOVER), theme::TEXT),
        (false, true, false) => (None, theme::TEXT_SECONDARY),
    };
    if let Some(fill) = fill {
        ui.painter().rect_filled(rect, radius, fill);
    }
    icons::paint(
        ui.painter(),
        Rect::from_center_size(rect.center(), Vec2::splat(15.0)),
        icon,
        color,
    );
    response.on_hover_text(tooltip)
}

/// How a [`button`] is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ButtonKind {
    /// Raised, with an outline.
    Normal,
    /// No fill until hovered.
    Quiet,
    /// Lit with the accent: a toggle that is on.
    On,
    /// A solid fill with its own text color: Play, Stop.
    Solid(Color32, Color32),
    /// Outlined in the accent: the one thing to do next.
    Accent,
}

/// A button with an optional icon before its label.
pub fn button(ui: &mut Ui, icon: Option<Icon>, label: &str, kind: ButtonKind) -> Response {
    let font = FontId::proportional(12.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let icon_width = if icon.is_some() {
        theme::ICON + 6.0
    } else {
        0.0
    };
    let width = 9.0 + icon_width + galley.size().x + 9.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 24.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let enabled = ui.is_enabled();
    let hovered = enabled && response.hovered();
    let (fill, line, mut color) = match kind {
        ButtonKind::Normal => (
            Some(if hovered { theme::HOVER } else { theme::RAISED }),
            Some(theme::LINE),
            theme::TEXT,
        ),
        ButtonKind::Quiet => (hovered.then_some(theme::HOVER), None, theme::TEXT_SECONDARY),
        ButtonKind::On => (
            Some(theme::ACCENT_TINT),
            Some(theme::ACCENT_LINE),
            theme::ACCENT,
        ),
        ButtonKind::Solid(fill, text) => (
            Some(if hovered {
                fill.gamma_multiply(1.15)
            } else {
                fill
            }),
            None,
            text,
        ),
        ButtonKind::Accent => (
            hovered.then_some(theme::ACCENT_TINT),
            Some(theme::ACCENT_LINE),
            theme::ACCENT,
        ),
    };
    let mut fill = fill;
    if !enabled {
        color = theme::TEXT_DISABLED;
        if matches!(kind, ButtonKind::Solid(..)) {
            fill = Some(theme::RAISED);
        }
    }
    let radius = CornerRadius::same(5);
    if let Some(fill) = fill {
        ui.painter().rect_filled(rect, radius, fill);
    }
    if let Some(line) = line {
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, line),
            egui::StrokeKind::Inside,
        );
    }
    let mut x = rect.left() + 9.0;
    if let Some(icon) = icon {
        let side = if icon == Icon::Play || icon == Icon::Stop {
            11.0
        } else {
            theme::ICON
        };
        icons::paint(
            ui.painter(),
            Rect::from_center_size(
                egui::pos2(x + theme::ICON * 0.5, rect.center().y),
                Vec2::splat(side),
            ),
            icon,
            color,
        );
        x += icon_width;
    }
    ui.painter().galley(
        egui::pos2(x, rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
    response
}

/// A pill that filters a list; filled with the accent while it is the chosen one.
pub fn chip(ui: &mut Ui, selected: bool, label: &str) -> Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::proportional(12.0),
        Color32::PLACEHOLDER,
    );
    let size = egui::vec2(galley.size().x + 18.0, 20.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, label)
    });
    let radius = CornerRadius::same(10);
    let color = if selected {
        ui.painter().rect_filled(rect, radius, theme::ACCENT);
        theme::ON_ACCENT
    } else {
        if response.hovered() {
            ui.painter().rect_filled(rect, radius, theme::HOVER);
        }
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, theme::LINE),
            egui::StrokeKind::Inside,
        );
        theme::TEXT_SECONDARY
    };
    ui.painter()
        .galley(rect.center() - galley.size() * 0.5, galley, color);
    response
}

/// A two-or-more-way switch set into the panel, like the viewport's Scene and Game.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) {
    let font = FontId::proportional(12.0);
    let galleys: Vec<_> = options
        .iter()
        .map(|(_, label)| {
            ui.painter()
                .layout_no_wrap((*label).to_owned(), font.clone(), Color32::PLACEHOLDER)
        })
        .collect();
    let width: f32 = galleys.iter().map(|g| g.size().x + 18.0).sum::<f32>() + 4.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, theme::CONTROL), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(5), theme::INSET);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(5),
        Stroke::new(1.0, theme::LINE),
        egui::StrokeKind::Inside,
    );
    let mut left = rect.left() + 2.0;
    for ((option, label), galley) in options.iter().zip(galleys) {
        let cell = Rect::from_min_size(
            egui::pos2(left, rect.top() + 2.0),
            egui::vec2(galley.size().x + 18.0, rect.height() - 4.0),
        );
        left = cell.right();
        let response = ui.interact(
            cell,
            ui.id().with(("segment", left as i32, rect.top() as i32)),
            Sense::click(),
        );
        if response.clicked() {
            *value = *option;
        }
        let selected = *value == *option;
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, *label)
        });
        if selected {
            ui.painter()
                .rect_filled(cell, CornerRadius::same(3), theme::LINE);
        }
        let color = if selected || response.hovered() {
            theme::TEXT
        } else {
            theme::TEXT_TERTIARY
        };
        ui.painter()
            .galley(cell.center() - galley.size() * 0.5, galley, color);
    }
}

/// A small count in a pill, as beside the Console tab's warnings.
pub fn badge(ui: &mut Ui, text: &str, color: Color32) {
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        FontId::monospace(10.0),
        Color32::PLACEHOLDER,
    );
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(galley.size().x + 10.0, 14.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(7), color.gamma_multiply(0.22));
    ui.painter()
        .galley(rect.center() - galley.size() * 0.5, galley, color);
}

/// A filled dot: unsaved changes, a build's state, an overridden property.
pub fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.0, color);
}

/// A text field with a magnifier in it, for filtering the list below it.
pub fn filter_field(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    let response = ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(hint)
            .desired_width(width)
            .margin(egui::Margin {
                left: 24,
                right: 6,
                top: 3,
                bottom: 3,
            }),
    );
    icons::paint(
        ui.painter(),
        Rect::from_center_size(
            egui::pos2(response.rect.left() + 13.0, response.rect.center().y),
            Vec2::splat(12.0),
        ),
        Icon::Search,
        theme::TEXT_TERTIARY,
    );
    response
}

/// What a panel says when it has nothing to show: an icon, a line, and what to do about it.
pub fn empty_state(ui: &mut Ui, icon: Icon, title: &str, detail: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(18.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), theme::RAISED);
        icons::paint(
            ui.painter(),
            Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
            icon,
            theme::TEXT_TERTIARY,
        );
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(title)
                .font(theme::semibold(12.5))
                .color(theme::TEXT),
        );
        ui.label(egui::RichText::new(detail).color(theme::TEXT_TERTIARY));
    });
}

/// A switch with its label after it: a track with a knob, at the accent when it is on.
/// A checkbox says "this one is included"; a switch says "this is running", which is what a
/// renderer feature is.
pub fn switch(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    const TRACK: Vec2 = egui::vec2(28.0, 16.0);
    let text =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(12.5), theme::TEXT);
    let size = egui::vec2(TRACK.x + 8.0 + text.size().x, theme::CONTROL);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let is_on = *on;
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, is_on, label));
    let track = Rect::from_min_size(
        egui::pos2(rect.left(), rect.center().y - TRACK.y * 0.5),
        TRACK,
    );
    let how = ui.ctx().animate_bool_responsive(response.id, is_on);
    let painter = ui.painter();
    painter.rect_filled(
        track,
        CornerRadius::same(8),
        if is_on { theme::ACCENT } else { theme::INSET },
    );
    painter.rect_stroke(
        track,
        CornerRadius::same(8),
        Stroke::new(
            1.0,
            if is_on {
                theme::ACCENT
            } else if response.hovered() {
                theme::ACCENT_LINE
            } else {
                theme::LINE
            },
        ),
        egui::StrokeKind::Inside,
    );
    let knob = egui::lerp((track.left() + 8.0)..=(track.right() - 8.0), how);
    painter.circle_filled(
        egui::pos2(knob, track.center().y),
        5.0,
        if is_on {
            theme::ON_ACCENT
        } else {
            theme::TEXT_SECONDARY
        },
    );
    painter.galley(
        egui::pos2(track.right() + 8.0, rect.center().y - text.size().y * 0.5),
        text,
        theme::TEXT,
    );
    response
}

/// One component of a vector: a drag field with its axis as a tag in the axis's colour joined
/// to its left edge, the two `width` points wide together.
///
/// The tag is why a row of them reads at a glance: X, Y and Z are the colours the gizmo draws
/// those axes in. A fixed width is why three rows of them (position, rotation, scale) line up
/// as columns whatever numbers they hold.
pub fn axis_drag(ui: &mut Ui, axis: &str, drag: egui::DragValue<'_>, width: f32) -> Response {
    const TAG: f32 = 14.0;
    let color = theme::axis_color(axis);
    let radius = theme::RADIUS;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.spacing_mut().button_padding.x = 2.0;
        let (tag, _) = ui.allocate_exact_size(egui::vec2(TAG, theme::CONTROL), Sense::hover());
        ui.painter().rect_filled(
            tag,
            CornerRadius {
                nw: radius,
                sw: radius,
                ne: 0,
                se: 0,
            },
            color.gamma_multiply(0.22),
        );
        ui.painter().text(
            tag.center(),
            Align2::CENTER_CENTER,
            axis,
            FontId::monospace(10.0),
            color,
        );
        // The field's left corners are square, where the tag meets it.
        let joined = CornerRadius {
            nw: 0,
            sw: 0,
            ne: radius,
            se: radius,
        };
        let widgets = &mut ui.visuals_mut().widgets;
        for visuals in [
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
            &mut widgets.open,
        ] {
            visuals.corner_radius = joined;
        }
        ui.add_sized([(width - TAG).max(24.0), theme::CONTROL], drag)
    })
    .inner
}

/// A component in the inspector: a header strip (arrow, icon, title, then whatever `extra`
/// adds at its right end, such as a menu) over a body that folds away.
///
/// `extra` is given the header's right-hand strip, laid out right to left.
#[allow(clippy::too_many_arguments)]
pub fn card(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    icon: Icon,
    tint: Color32,
    title: &str,
    tag: Option<(&str, Color32)>,
    extra: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui),
) {
    let id = ui.make_persistent_id(("ackee_card", id_salt));
    let mut state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true);
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, theme::STRIP), Sense::click());
    if response.clicked() {
        state.toggle(ui);
    }
    let painter = ui.painter();
    // Open, the header is the top of a box that holds the body; shut, it is the whole box.
    let foot = if state.is_open() { 0 } else { theme::RADIUS };
    painter.rect_filled(
        rect,
        CornerRadius {
            nw: theme::RADIUS,
            ne: theme::RADIUS,
            sw: foot,
            se: foot,
        },
        if response.hovered() {
            theme::RAISED
        } else {
            theme::HEADER
        },
    );
    let middle = rect.center().y;
    icons::paint(
        painter,
        Rect::from_center_size(egui::pos2(rect.left() + 12.0, middle), Vec2::splat(10.0)),
        if state.is_open() {
            Icon::Down
        } else {
            Icon::Right
        },
        theme::TEXT_TERTIARY,
    );
    icons::paint(
        painter,
        Rect::from_center_size(egui::pos2(rect.left() + 30.0, middle), Vec2::splat(13.0)),
        icon,
        tint,
    );
    let title_rect = painter.text(
        egui::pos2(rect.left() + 42.0, middle),
        Align2::LEFT_CENTER,
        title,
        theme::semibold(12.5),
        theme::TEXT,
    );
    if let Some((tag, color)) = tag {
        let galley = painter.layout_no_wrap(tag.to_owned(), FontId::monospace(9.5), color);
        let tag_rect = Rect::from_min_size(
            egui::pos2(title_rect.right() + 8.0, middle - 7.0),
            egui::vec2(galley.size().x + 10.0, 14.0),
        );
        painter.rect_filled(tag_rect, CornerRadius::same(3), color.gamma_multiply(0.2));
        painter.galley(tag_rect.center() - galley.size() * 0.5, galley, color);
    }
    let strip = Rect::from_min_max(
        egui::pos2(rect.right() - 120.0, rect.top()),
        egui::pos2(rect.right() - 4.0, rect.bottom()),
    );
    let mut right = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(strip)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    extra(&mut right);

    let shown = state.show_body_unindented(ui, |ui| {
        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: 10,
                right: 4,
                top: 6,
                bottom: 8,
            })
            .show(ui, body);
    });
    // One line around the header and what it holds, so a panel of cards reads as that many
    // things and not as a column of rows with headings in it.
    let bottom = shown.map_or(rect.bottom(), |body| body.response.rect.bottom());
    ui.painter().rect_stroke(
        Rect::from_min_max(
            rect.min,
            egui::pos2(rect.right(), bottom.max(rect.bottom())),
        ),
        CornerRadius::same(theme::RADIUS),
        Stroke::new(1.0, theme::LINE_SOFT),
        egui::StrokeKind::Inside,
    );
    ui.add_space(4.0);
}

/// The `...` at the end of a card's header, opening `menu`.
pub fn kebab_menu(ui: &mut Ui, menu: impl FnOnce(&mut Ui)) {
    let response = icon_button(ui, Icon::Kebab, "More");
    egui::Popup::menu(&response).show(menu);
}
