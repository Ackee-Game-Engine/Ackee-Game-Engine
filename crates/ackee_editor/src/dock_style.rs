//! The one piece of the Workbench theme that is the editor's alone: the dock's style. The rest
//! of the theme lives in `ackee_ui_kit`, so that the Ackee Launcher wears it too (Phase 93c),
//! and the kit must not depend on `egui_dock`. Both are `crate::theme`, as they always were.

use ackee_ui_kit::theme::{
    ACCENT, ACCENT_LINE, HEADER, HOVER, LINE_DARK, LINE_SOFT, PANEL, TEXT, TEXT_SECONDARY,
    TEXT_TERTIARY, WINDOW,
};
use egui::{Color32, CornerRadius, Margin, Stroke};

/// The dock's tabs and separators, in the same palette.
pub fn dock(style: &egui::Style) -> egui_dock::Style {
    let mut dock = egui_dock::Style::from_egui(style);
    dock.dock_area_padding = None;
    dock.main_surface_border_stroke = Stroke::NONE;
    dock.separator.width = 1.0;
    dock.separator.extra_interact_width = 6.0;
    dock.separator.color_idle = LINE_DARK;
    dock.separator.color_hovered = ACCENT_LINE;
    dock.separator.color_dragged = ACCENT;

    // The bar is a shade darker than the panels, and the tab in front is the panel's own
    // colour with nothing ruled under it: the tab that is showing is the one joined to what
    // it shows, which a row of names in one colour never said.
    dock.tab_bar.bg_fill = WINDOW;
    dock.tab_bar.height = 30.0;
    dock.tab_bar.hline_color = LINE_SOFT;
    dock.tab_bar.corner_radius = CornerRadius::ZERO;
    dock.tab_bar.fill_tab_bar = false;

    let tab = |text: Color32, fill: Color32, outline: Color32| egui_dock::TabInteractionStyle {
        outline_color: outline,
        corner_radius: CornerRadius {
            nw: 5,
            ne: 5,
            sw: 0,
            se: 0,
        },
        bg_fill: fill,
        text_color: text,
    };
    dock.tab.active = tab(TEXT, PANEL, LINE_SOFT);
    dock.tab.focused = tab(ACCENT, PANEL, LINE_SOFT);
    dock.tab.inactive = tab(TEXT_TERTIARY, WINDOW, Color32::TRANSPARENT);
    dock.tab.hovered = tab(TEXT_SECONDARY, HEADER, Color32::TRANSPARENT);
    dock.tab.active_with_kb_focus = dock.tab.active.clone();
    dock.tab.focused_with_kb_focus = dock.tab.focused.clone();
    dock.tab.inactive_with_kb_focus = dock.tab.inactive.clone();
    dock.tab.hline_below_active_tab_name = false;
    dock.tab.spacing = 0.0;
    dock.tab.tab_body.bg_fill = PANEL;
    dock.tab.tab_body.stroke = Stroke::NONE;
    dock.tab.tab_body.corner_radius = CornerRadius::ZERO;
    dock.tab.tab_body.inner_margin = Margin::same(6);

    dock.buttons.close_tab_color = TEXT_TERTIARY;
    dock.buttons.close_tab_active_color = TEXT;
    dock.buttons.close_tab_bg_fill = HOVER;
    dock.overlay.selection_color = ACCENT.gamma_multiply(0.25);
    dock
}
