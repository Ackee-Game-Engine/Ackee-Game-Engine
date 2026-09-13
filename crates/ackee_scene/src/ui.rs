//! In-game UI draw commands.
//!
//! Gameplay code adds commands to the [`UiCanvas`] resource during the frame; the renderer
//! draws them over the scene and clears the canvas. Positions are in UI units: the screen is
//! [`UI_HEIGHT`] units tall and as wide as its aspect ratio makes it, with (0, 0) at the top
//! left, so layouts look the same at any resolution.

/// Height of the screen in UI units.
pub const UI_HEIGHT: f32 = 720.0;

/// Advance width of one character of the UI font (Hack, a monospace font), as a fraction
/// of the text size.
pub const CHARACTER_ADVANCE: f32 = 0.6021;

/// Approximate width of a line of text in UI units.
pub fn text_width(text: &str, size: f32) -> f32 {
    text.chars().count() as f32 * CHARACTER_ADVANCE * size
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

impl TextAlign {
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            1 => Self::Center,
            2 => Self::Right,
            _ => Self::Left,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum UiCommand {
    /// A filled rectangle: x, y, width, height.
    Rect { rect: [f32; 4], color: [f32; 4] },
    /// A line of text. `position` is the top of the line at its left, center or right edge.
    Text {
        position: [f32; 2],
        size: f32,
        color: [f32; 4],
        align: TextAlign,
        text: String,
    },
    /// An image file (relative to the asset directory) stretched over a rectangle.
    Image {
        rect: [f32; 4],
        color: [f32; 4],
        path: String,
    },
}

/// This frame's UI.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UiCanvas {
    pub commands: Vec<UiCommand>,
    /// Screen size in UI units, as of the last rendered frame.
    pub size: [f32; 2],
}

impl UiCanvas {
    pub fn rect(&mut self, rect: [f32; 4], color: [f32; 4]) {
        self.commands.push(UiCommand::Rect { rect, color });
    }

    pub fn text(
        &mut self,
        position: [f32; 2],
        size: f32,
        color: [f32; 4],
        align: TextAlign,
        text: impl Into<String>,
    ) {
        self.commands.push(UiCommand::Text {
            position,
            size,
            color,
            align,
            text: text.into(),
        });
    }

    pub fn image(&mut self, rect: [f32; 4], color: [f32; 4], path: impl Into<String>) {
        self.commands.push(UiCommand::Image {
            rect,
            color,
            path: path.into(),
        });
    }

    /// Width and height of the screen in UI units (16:9 until the first frame is drawn).
    pub fn screen_size(&self) -> [f32; 2] {
        if self.size[1] > 0.0 {
            self.size
        } else {
            [UI_HEIGHT * 16.0 / 9.0, UI_HEIGHT]
        }
    }
}
