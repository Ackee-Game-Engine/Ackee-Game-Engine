//! The look of the editor and the launcher, in one place: the Workbench palette (warm seed
//! black with the aril accent from the Ackee mark), the semantic colors every panel shares,
//! the sizes rows and controls are built on, and the egui style made from them. (The dock's
//! style, made from the same palette, is the editor's: `ackee_editor::theme::dock`.)
//!
//! Panels take their colors from here rather than spelling them out, so "error red" is one
//! color and a change to it is one edit.

use egui::{Color32, CornerRadius, Margin, Stroke};

// ----- Surfaces -----------------------------------------------------------------------------

/// The window behind everything: menu bar, status bar, the gaps between docks.
pub const WINDOW: Color32 = Color32::from_rgb(0x14, 0x11, 0x0E);
/// A docked panel.
pub const PANEL: Color32 = Color32::from_rgb(0x1B, 0x17, 0x13);
/// A component card's header, a table's header row.
pub const HEADER: Color32 = Color32::from_rgb(0x21, 0x1C, 0x17);
/// Buttons, combo boxes, anything that stands above the panel.
pub const RAISED: Color32 = Color32::from_rgb(0x25, 0x20, 0x19);
/// A raised thing under the pointer.
pub const HOVER: Color32 = Color32::from_rgb(0x2E, 0x28, 0x20);
/// Text fields, number fields, slider rails: anything set into the panel.
pub const INSET: Color32 = Color32::from_rgb(0x12, 0x0F, 0x0C);

pub const LINE_SOFT: Color32 = Color32::from_rgb(0x2A, 0x24, 0x1D);
pub const LINE: Color32 = Color32::from_rgb(0x33, 0x2C, 0x24);
/// The line between docks, darker than either side of it.
pub const LINE_DARK: Color32 = Color32::from_rgb(0x0C, 0x0A, 0x08);

// ----- Text ---------------------------------------------------------------------------------

pub const TEXT: Color32 = Color32::from_rgb(0xEF, 0xE8, 0xDC);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0xB8, 0xAE, 0x9E);
/// Captions and hints. The dimmest text that still reads on a panel (4.6:1).
pub const TEXT_TERTIARY: Color32 = Color32::from_rgb(0x8C, 0x82, 0x74);
pub const TEXT_DISABLED: Color32 = Color32::from_rgb(0x5E, 0x56, 0x4B);

// ----- Brand and accent -----------------------------------------------------------------------

/// Aril yellow, the ring around the seed in the mark: selection, the active tool, emphasis.
pub const ACCENT: Color32 = Color32::from_rgb(0xF2, 0xD4, 0x8A);
/// Text and icons on an accent fill.
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x17, 0x13, 0x0F);
/// A selected row: the accent at about one part in six over the panel.
pub const ACCENT_TINT: Color32 = Color32::from_rgb(0x3D, 0x35, 0x26);
/// The outline of something accented but not filled.
pub const ACCENT_LINE: Color32 = Color32::from_rgb(0x4A, 0x40, 0x30);
/// The Rust leg of the mark: play mode, Rust gameplay components.
pub const RUST: Color32 = Color32::from_rgb(0xCE, 0x42, 0x2B);
/// The C++ leg of the mark as it is drawn on dark: prefabs, links, C++ components.
pub const BLUE: Color32 = Color32::from_rgb(0x6F, 0xAE, 0xEA);
/// Visual scripting graphs.
pub const GRAPH: Color32 = Color32::from_rgb(0xE6, 0x82, 0xC8);

// ----- Meaning --------------------------------------------------------------------------------

pub const ERROR: Color32 = Color32::from_rgb(0xF0, 0x77, 0x6B);
pub const WARNING: Color32 = Color32::from_rgb(0xE6, 0xBE, 0x5A);
pub const OK: Color32 = Color32::from_rgb(0x7C, 0xC3, 0x6A);
pub const INFO: Color32 = BLUE;
/// Build output in the console.
pub const BUILD: Color32 = Color32::from_rgb(0x96, 0xBE, 0xE6);
/// The Play button.
pub const PLAY: Color32 = Color32::from_rgb(0x2F, 0x6B, 0x3C);
pub const ON_PLAY: Color32 = Color32::from_rgb(0xF1, 0xFB, 0xEF);
/// The Stop button, and the frame around everything while the game runs.
pub const STOP: Color32 = RUST;
/// Numbers that are the running game's rather than the scene's.
pub const LIVE: Color32 = Color32::from_rgb(0xF0, 0xA0, 0x8C);

/// The scene view in wireframe: its background, and the edges on it.
pub const WIREFRAME_BACKGROUND: Color32 = Color32::from_rgb(0x12, 0x13, 0x16);
pub const WIREFRAME: Color32 = Color32::from_rgb(0x9A, 0xA3, 0xB0);
pub const AXIS_X: Color32 = Color32::from_rgb(0xE5, 0x60, 0x4D);
pub const AXIS_Y: Color32 = Color32::from_rgb(0x7C, 0xC3, 0x6A);
pub const AXIS_Z: Color32 = Color32::from_rgb(0x5A, 0xA2, 0xE6);

// ----- Sizes ----------------------------------------------------------------------------------

/// The colour a vector's component is tagged with, by its letter: X, Y and Z as the gizmo
/// draws those axes, and anything else (W, the ends of a range) quiet.
pub fn axis_color(axis: &str) -> Color32 {
    match axis {
        "X" => AXIS_X,
        "Y" => AXIS_Y,
        "Z" => AXIS_Z,
        _ => TEXT_TERTIARY,
    }
}

/// A row in a list or a tree.
pub const ROW: f32 = 23.0;
/// A control: button, field, combo box.
pub const CONTROL: f32 = 22.0;
/// A component card's header, a panel's tool strip.
pub const STRIP: f32 = 28.0;
pub const RADIUS: u8 = 4;
/// The side of an icon in a row or a button.
pub const ICON: f32 = 14.0;

/// The family of the heavier cut of the UI face: card titles, panel headings.
const SEMIBOLD: &str = "ackee-semibold";

/// The UI face at its heavier weight, at `size`. (egui picks a face by family, not weight.)
pub fn semibold(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name(SEMIBOLD.into()))
}

/// The editor's typefaces, both under the SIL Open Font License (see `fonts/`): Hanken
/// Grotesk for the interface, and Azeret Mono, the face of the Ackee wordmark, for numbers,
/// paths and code. egui's own fonts stay behind them for the glyphs they lack.
fn fonts() -> egui::FontDefinitions {
    use egui::{FontData, FontFamily};
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in [
        (
            "hanken-grotesk",
            &include_bytes!("../fonts/HankenGrotesk-Regular.ttf")[..],
        ),
        (
            "hanken-grotesk-semibold",
            &include_bytes!("../fonts/HankenGrotesk-SemiBold.ttf")[..],
        ),
        (
            "azeret-mono",
            &include_bytes!("../fonts/AzeretMono-Regular.ttf")[..],
        ),
    ] {
        fonts
            .font_data
            .insert(name.to_owned(), FontData::from_static(bytes).into());
    }
    let fallback = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "hanken-grotesk".to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "azeret-mono".to_owned());
    let mut semibold = vec!["hanken-grotesk-semibold".to_owned()];
    semibold.extend(fallback);
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD.into()), semibold);
    fonts
}

/// The graph editor's own colors: the canvas, a node's header by what kind of node it is, and
/// the debugger's marks. (A pin's color is its type's, which the canvas decides.)
pub mod graph {
    use egui::Color32;

    pub const CANVAS: Color32 = Color32::from_rgb(0x18, 0x14, 0x10);
    pub const GRID: Color32 = Color32::from_rgb(0x24, 0x1F, 0x19);
    pub const NODE: Color32 = Color32::from_rgba_premultiplied(0x15, 0x13, 0x10, 0xF0);
    /// An event: where execution enters the graph.
    pub const ENTRY: Color32 = Color32::from_rgb(0x96, 0x2D, 0x2D);
    /// A node with an exec pin: it does something.
    pub const IMPURE: Color32 = Color32::from_rgb(0x2D, 0x55, 0x8C);
    /// A node that only computes a value.
    pub const PURE: Color32 = Color32::from_rgb(0x37, 0x6E, 0x3C);
    /// A node that finishes on a later frame.
    pub const LATENT: Color32 = Color32::from_rgb(0x6E, 0x3C, 0x8C);
    pub const UNKNOWN: Color32 = Color32::from_rgb(0x5A, 0x54, 0x4C);
    pub const BREAKPOINT: Color32 = Color32::from_rgb(0xE6, 0x32, 0x32);
    /// The node execution has stopped on.
    pub const PAUSED: Color32 = Color32::from_rgb(0xFF, 0xDC, 0x3C);
    /// A node further up the call stack.
    pub const CALLER: Color32 = Color32::from_rgb(0xF0, 0x96, 0x3C);
    /// A node that ran this frame.
    pub const TRACED: Color32 = Color32::from_rgb(0x78, 0xFF, 0x8C);
}

/// What the viewport draws over the scene for the selection: one color per kind of thing, so
/// a collider is never mistaken for a light's reach.
pub mod gizmo {
    use egui::Color32;

    pub const LIGHT: Color32 = Color32::from_rgb(0xFF, 0xD6, 0x5A);
    pub const CAMERA: Color32 = Color32::from_rgb(0x96, 0xC8, 0xFF);
    pub const PROBE: Color32 = Color32::from_rgb(0x5A, 0xDC, 0xE6);
    pub const VOLUME: Color32 = Color32::from_rgb(0xC8, 0xA0, 0xFF);
    pub const COLLIDER: Color32 = Color32::from_rgb(0x78, 0xE6, 0x78);
    /// Joints, and particle emitters' markers.
    pub const JOINT: Color32 = Color32::from_rgb(0xFF, 0x96, 0x3C);
    pub const RAGDOLL: Color32 = Color32::from_rgb(0xE6, 0x78, 0xE6);
    /// Where a previewed ragdoll's bones go.
    pub const PREVIEW: Color32 = Color32::from_rgb(0x5A, 0xE6, 0xFF);
    /// Where a dragged asset will land.
    pub const DROP: Color32 = Color32::from_rgb(0x78, 0xDC, 0x8C);
}

/// Applies the Workbench look to `context`.
///
/// The look is dark whatever the system's theme is. egui keeps a style for a dark theme and
/// one for a light one, and follows the system between them: a window on a Windows set to
/// light mode is told so, and switches to the light style. With only the dark one filled
/// in, every control the kit does not paint itself (text fields, combo boxes, plain
/// buttons) came out in egui's own light grey and white, and the menu bar's words faded. So
/// the theme is pinned to dark, and the light style is given the same look as well, for
/// anything that ever asks for it.
pub fn apply(context: &egui::Context) {
    context.set_fonts(fonts());
    context.set_theme(egui::Theme::Dark);
    context.set_visuals_of(egui::Theme::Dark, visuals());
    context.set_visuals_of(egui::Theme::Light, visuals());
    context.global_style_mut(|style| {
        let spacing = &mut style.spacing;
        spacing.item_spacing = egui::vec2(6.0, 4.0);
        spacing.button_padding = egui::vec2(8.0, 3.0);
        spacing.interact_size = egui::vec2(32.0, CONTROL);
        spacing.indent = 14.0;
        spacing.menu_margin = Margin::same(6);
        spacing.window_margin = Margin::same(10);
        spacing.slider_rail_height = 4.0;
        spacing.scroll.bar_width = 8.0;
        spacing.scroll.floating = true;
        style.interaction.tooltip_delay = 0.4;

        use egui::{FontFamily::Monospace, FontFamily::Proportional, FontId, TextStyle};
        style.text_styles = [
            (TextStyle::Small, FontId::new(10.5, Proportional)),
            (TextStyle::Body, FontId::new(12.5, Proportional)),
            (TextStyle::Button, FontId::new(12.5, Proportional)),
            (TextStyle::Heading, FontId::new(16.0, Proportional)),
            (TextStyle::Monospace, FontId::new(11.5, Monospace)),
        ]
        .into();
    });
}

fn visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    let radius = CornerRadius::same(RADIUS);
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.window_stroke = Stroke::new(1.0, LINE);
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.menu_corner_radius = CornerRadius::same(6);
    visuals.extreme_bg_color = INSET;
    visuals.text_edit_bg_color = Some(INSET);
    visuals.faint_bg_color = HEADER;
    visuals.code_bg_color = INSET;
    visuals.hyperlink_color = BLUE;
    visuals.warn_fg_color = WARNING;
    visuals.error_fg_color = ERROR;
    visuals.weak_text_color = Some(TEXT_TERTIARY);
    visuals.selection.bg_fill = ACCENT_TINT;
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.slider_trailing_fill = true;
    visuals.indent_has_left_vline = false;
    visuals.collapsing_header_frame = false;

    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = PANEL;
    widgets.noninteractive.weak_bg_fill = PANEL;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE_SOFT);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_SECONDARY);
    widgets.noninteractive.corner_radius = radius;

    widgets.inactive.bg_fill = RAISED;
    widgets.inactive.weak_bg_fill = RAISED;
    widgets.inactive.bg_stroke = Stroke::new(1.0, LINE);
    widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    widgets.inactive.corner_radius = radius;

    widgets.hovered.bg_fill = HOVER;
    widgets.hovered.weak_bg_fill = HOVER;
    widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_LINE);
    widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    widgets.hovered.corner_radius = radius;
    widgets.hovered.expansion = 0.0;

    widgets.active.bg_fill = ACCENT_TINT;
    widgets.active.weak_bg_fill = ACCENT_TINT;
    widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    widgets.active.fg_stroke = Stroke::new(1.0, TEXT);
    widgets.active.corner_radius = radius;
    widgets.active.expansion = 0.0;

    widgets.open.bg_fill = HOVER;
    widgets.open.weak_bg_fill = HOVER;
    widgets.open.bg_stroke = Stroke::new(1.0, ACCENT_LINE);
    widgets.open.fg_stroke = Stroke::new(1.0, TEXT);
    widgets.open.corner_radius = radius;
    visuals
}

/// The color a line of log text is drawn in.
pub fn severity_color(severity: Severity) -> Color32 {
    match severity {
        Severity::Error => ERROR,
        Severity::Warning => WARNING,
        Severity::Build => BUILD,
        Severity::Info => TEXT_SECONDARY,
    }
}

/// What a console line is about, told from its text (the log buffer keeps lines, not levels).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warning,
    Error,
    Build,
}

impl Severity {
    pub const ALL: [Self; 4] = [Self::Info, Self::Warning, Self::Error, Self::Build];

    pub fn of(line: &str) -> Self {
        if line.contains("ERROR") || line.contains("error") {
            Self::Error
        } else if line.contains("WARN") || line.contains("warning") {
            Self::Warning
        } else if line.starts_with("[build]") {
            Self::Build
        } else {
            Self::Info
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Info => "Info",
            Self::Warning => "Warn",
            Self::Error => "Error",
            Self::Build => "Build",
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_fonts_are_first_in_their_families() {
        let fonts = fonts();
        for name in ["hanken-grotesk", "hanken-grotesk-semibold", "azeret-mono"] {
            let data = fonts
                .font_data
                .get(name)
                .unwrap_or_else(|| panic!("{name}"));
            // A TrueType file starts with its version, 1.0.
            assert_eq!(
                data.font[..4],
                [0, 1, 0, 0],
                "{name} is not a TrueType file"
            );
        }
        let first = |family: &egui::FontFamily| fonts.families[family][0].as_str();
        assert_eq!(first(&egui::FontFamily::Proportional), "hanken-grotesk");
        assert_eq!(first(&egui::FontFamily::Monospace), "azeret-mono");
        let semibold = &fonts.families[&egui::FontFamily::Name(SEMIBOLD.into())];
        assert_eq!(semibold[0], "hanken-grotesk-semibold");
        // egui's own fonts stay behind each, for the glyphs these lack.
        assert!(semibold.len() > 1);
        assert!(fonts.families[&egui::FontFamily::Proportional].len() > 1);
    }

    /// The theme on a context, with no window and no GPU: the three faces lay text out, each
    /// as itself, and the style is the Workbench one.
    #[test]
    fn the_theme_applies_and_its_fonts_lay_out_text() {
        let context = egui::Context::default();
        apply(&context);
        let mut widths = Vec::new();
        let output = context.run_ui(egui::RawInput::default(), |ui| {
            let visuals = ui.visuals();
            assert_eq!(visuals.panel_fill, PANEL);
            assert_eq!(visuals.selection.stroke.color, ACCENT);
            assert_eq!(ui.spacing().interact_size.y, CONTROL);
            assert_eq!(
                egui::TextStyle::Body.resolve(ui.style()),
                egui::FontId::proportional(12.5)
            );
            widths.clear();
            for font in [
                egui::FontId::proportional(14.0),
                semibold(14.0),
                egui::FontId::monospace(14.0),
            ] {
                let galley = ui.painter().layout_no_wrap(
                    "Ackee Launcher 0123456789".to_owned(),
                    font,
                    Color32::PLACEHOLDER,
                );
                widths.push(galley.size().x);
            }
        });
        // Nothing draws this frame, so the font atlas it made has nowhere to go.
        output.drop_without_applying_deltas();
        let [regular, heavier, mono] = widths[..] else {
            panic!("the frame did not run");
        };
        assert!(regular > 50.0, "the interface face laid nothing out");
        assert!(
            heavier > regular,
            "the semibold cut is not wider than the regular"
        );
        assert!(mono > heavier, "the monospaced face is not the widest");
    }

    /// A window on a system in light mode is told so with every frame's input. The look
    /// stays dark: text fields, combo boxes and buttons are the theme's, not egui's white.
    #[test]
    fn a_system_in_light_mode_keeps_the_dark_look() {
        let context = egui::Context::default();
        apply(&context);
        let input = egui::RawInput {
            system_theme: Some(egui::Theme::Light),
            ..Default::default()
        };
        let output = context.run_ui(input, |ui| {
            let visuals = ui.visuals();
            assert!(visuals.dark_mode, "egui switched to its light style");
            assert_eq!(visuals.panel_fill, PANEL);
            assert_eq!(visuals.extreme_bg_color, INSET, "text fields");
            assert_eq!(
                visuals.widgets.inactive.bg_fill, RAISED,
                "buttons and combo boxes"
            );
            assert_eq!(
                visuals.widgets.noninteractive.fg_stroke.color,
                TEXT_SECONDARY
            );
        });
        output.drop_without_applying_deltas();
        assert_eq!(context.theme(), egui::Theme::Dark);
    }

    #[test]
    fn a_log_line_is_told_by_its_text() {
        assert_eq!(Severity::of("ERROR no such file"), Severity::Error);
        assert_eq!(Severity::of("WARN slow frame"), Severity::Warning);
        assert_eq!(Severity::of("[build] Compiling"), Severity::Build);
        assert_eq!(Severity::of("loaded level.ron"), Severity::Info);
        assert_eq!(severity_color(Severity::Error), ERROR);
    }
}
