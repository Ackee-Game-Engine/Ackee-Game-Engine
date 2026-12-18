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

/// How [`UiCommand::StyledText`] is drawn (Phase 70c). The default draws exactly what
/// [`UiCommand::TextBox`] does.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TextStyle {
    /// Drawn from the multi-channel signed distance field atlas instead of the coverage atlas:
    /// sharp at any scale, on a world canvas or zoomed, with true outlines and soft shadows.
    /// The coverage atlas, which rasterizes each glyph at the size it is drawn, stays the
    /// default.
    pub distance_field: bool,
    /// UI units added between characters.
    pub letter_spacing: f32,
    /// Lines this many times the size apart; zero is one, as text always was.
    pub line_height: f32,
    /// Wrapped lines but the last of each paragraph stretched to the width, at their spaces
    /// (between their characters where they have none, as Chinese and Japanese do).
    pub justify: bool,
    /// At most this many lines; zero is any number.
    pub max_lines: u32,
    /// Text cut short by `max_lines`, or a line that will not fit the width, ends in "…".
    pub ellipsis: bool,
    /// An outline round each glyph this many UI units wide; zero is none.
    pub outline_width: f32,
    pub outline_color: [f32; 4],
    /// A shadow this far right and down in UI units, behind the outline; a transparent
    /// `shadow_color` is none.
    pub shadow_offset: [f32; 2],
    /// How far the shadow's edge spreads, in UI units (drawn soft with the distance field;
    /// the coverage atlas draws it hard).
    pub shadow_softness: f32,
    pub shadow_color: [f32; 4],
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
    /// Text in a font (ABI 1.22): broken at `\n` and wrapped at `max_width` UI units (none at
    /// zero or less), each line aligned on its own. `font` is an id from the world's
    /// `UiFonts` (`ackee_render::text`), 0 the default.
    TextBox {
        position: [f32; 2],
        size: f32,
        color: [f32; 4],
        align: TextAlign,
        font: u32,
        max_width: f32,
        text: String,
    },
    /// Clips every command after it to a rectangle (x, y, width, height), or stops clipping
    /// (ABI 1.22).
    Clip(Option<[f32; 4]>),
    /// Text in a font as [`UiCommand::TextBox`] draws it, with a [`TextStyle`] (Phase 70c):
    /// the distance-field atlas, letter spacing, line height, justification, an ellipsis,
    /// outlines and shadows.
    StyledText {
        position: [f32; 2],
        size: f32,
        color: [f32; 4],
        align: TextAlign,
        font: u32,
        max_width: f32,
        text: String,
        style: TextStyle,
    },
    /// An image as a nine-slice (Phase 59a): `slice` is the borders of the image (left, top,
    /// right, bottom, as fractions of its width and height) that are drawn `borders` UI units
    /// wide and never stretched; the edges stretch along one axis and the middle along both.
    NineSlice {
        rect: [f32; 4],
        color: [f32; 4],
        path: String,
        slice: [f32; 4],
        borders: [f32; 4],
    },
    /// Text with inline spans (Phase 59b, [`crate::rich_text`]): colour, bold through
    /// `bold_font`, size, images and button icons; one line a `\n`. Text without markup is
    /// drawn exactly as [`UiCommand::TextBox`] draws it.
    RichText {
        position: [f32; 2],
        size: f32,
        color: [f32; 4],
        align: TextAlign,
        font: u32,
        bold_font: u32,
        text: String,
    },
    /// A filled rectangle with corners rounded to `radius` UI units (Phase 59a).
    RoundedRect {
        rect: [f32; 4],
        radius: f32,
        color: [f32; 4],
    },
    /// A rectangle's outline `width` UI units thick, inside its edge, with corners rounded to
    /// `radius` (Phase 59a).
    Border {
        rect: [f32; 4],
        width: f32,
        radius: f32,
        color: [f32; 4],
    },
    /// A rectangle filled from `from` to `to` along `angle` (radians: 0 left to right, a
    /// quarter turn top to bottom), the colours reaching its corners (Phase 59a).
    LinearGradient {
        rect: [f32; 4],
        angle: f32,
        from: [f32; 4],
        to: [f32; 4],
    },
    /// The ellipse inscribed in a rectangle, `inner` at its centre and `outer` at its edge
    /// (Phase 59a).
    RadialGradient {
        rect: [f32; 4],
        inner: [f32; 4],
        outer: [f32; 4],
    },
    /// A quad `size` UI units across at `center`, turned `rotation` radians clockwise on
    /// screen, filled with `color` or, with a `path`, with that image's `uv_rect` (Phase 59a).
    Quad {
        center: [f32; 2],
        size: [f32; 2],
        rotation: f32,
        color: [f32; 4],
        path: Option<String>,
        uv_rect: [f32; 4],
    },
    /// Filled triangles (ABI 1.58): every three points one triangle, each point its own colour,
    /// blended across the triangle. `colors` is as long as `points`, whose length is a multiple
    /// of three.
    Triangles {
        points: Vec<[f32; 2]>,
        colors: Vec<[f32; 4]>,
    },
}

impl UiCommand {
    /// The image files a command draws: what the engine has to have uploaded.
    pub fn image_paths(&self) -> Vec<String> {
        match self {
            Self::Image { path, .. } | Self::NineSlice { path, .. } => vec![path.clone()],
            Self::Quad { path, .. } => path.iter().cloned().collect(),
            Self::RichText { text, .. } if crate::rich_text::has_markup(text) => {
                crate::rich_text::parse(text)
                    .into_iter()
                    .filter_map(|span| span.image.map(|(path, _)| path))
                    .collect()
            }
            _ => Vec::new(),
        }
    }
}

/// This frame's UI.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UiCanvas {
    pub commands: Vec<UiCommand>,
    /// Screen size in UI units, as of the last rendered frame.
    pub size: [f32; 2],
    /// The player's UI scale (Phase 59e, `accessibility.ui_scale`): a UI unit is this many
    /// times larger, so a layout made against [`UiCanvas::screen_size`] grows with it. Zero
    /// (the default) is one.
    pub ui_scale: f32,
    /// The world canvases this frame draws (Phase 59c), placed by the renderer: drawn before
    /// the screen's own commands, so the screen's UI is on top.
    pub world: Vec<WorldDraw>,
    /// The widgets gameplay described to a screen reader this frame (ABI 1.49's
    /// `ui_accessible`), in the order they were drawn. Cleared with the commands.
    pub accessible: Vec<AccessibleWidget>,
}

/// A widget as a screen reader is told of it (Phase 59e, ABI 1.49).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessibleWidget {
    /// The ABI's `ACKEE_ROLE_*`.
    pub role: u32,
    pub label: String,
    /// Whether it has the keyboard's focus.
    pub focused: bool,
}

/// A canvas on a quad in the scene (Phase 59c): nameplates, health bars, terminals.
///
/// Gameplay draws into it in its own UI units (`units` across and down, (0, 0) at its top
/// left), and it is shown `size` world units across on the entity's XY plane, centred on the
/// entity, or facing the camera with `billboard`. It is drawn over the scene, or with
/// `depth_test` hidden where the scene is nearer the camera (a terminal behind a pillar), and
/// cleared each frame, like the screen's canvas.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorldCanvas {
    pub size: [f32; 2],
    pub units: [f32; 2],
    pub billboard: bool,
    /// Hidden behind what the scene drew nearer the camera (Phase 59c); on top of it when
    /// false.
    pub depth_test: bool,
    pub commands: Vec<UiCommand>,
}

impl ackee_ecs::Component for WorldCanvas {}

/// A world canvas as a scene describes it (see [`WorldCanvas`]).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WorldCanvasDesc {
    /// World units across and down.
    pub size: [f32; 2],
    /// UI units across and down.
    pub units: [f32; 2],
    pub billboard: bool,
    /// Hidden behind what the scene drew nearer the camera; drawn over the scene when false,
    /// which is what every scene written before Phase 59c's depth testing gets.
    pub depth_test: bool,
}

impl Default for WorldCanvasDesc {
    fn default() -> Self {
        Self {
            size: [2.0, 0.5],
            units: [400.0, 100.0],
            billboard: false,
            depth_test: false,
        }
    }
}

/// A world canvas as one frame draws it: its commands and the matrix from its UI units to
/// clip space.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldDraw {
    /// Column-major, as `Mat4::to_cols_array_2d` gives it.
    pub to_clip: [[f32; 4]; 4],
    pub units: [f32; 2],
    /// Tested against the scene's depth ([`WorldCanvas::depth_test`]).
    pub depth_test: bool,
    pub commands: Vec<UiCommand>,
}

/// The matrix from a world canvas's UI units to its entity's space: the quad `size` across,
/// centred, y up.
pub fn canvas_to_local(size: [f32; 2], units: [f32; 2]) -> ackee_core::math::Mat4 {
    use ackee_core::math::{Mat4, Vec3};
    Mat4::from_translation(Vec3::new(-size[0] * 0.5, size[1] * 0.5, 0.0))
        * Mat4::from_scale(Vec3::new(
            size[0] / units[0].max(1e-3),
            -size[1] / units[1].max(1e-3),
            1.0,
        ))
}

/// Where a ray meets a world canvas, in its UI units: `None` when it misses the quad or runs
/// along it. `model` is the canvas's placement (the entity's, or the billboard's).
pub fn world_canvas_hit(
    model: ackee_core::math::Mat4,
    size: [f32; 2],
    units: [f32; 2],
    origin: ackee_core::math::Vec3,
    direction: ackee_core::math::Vec3,
) -> Option<[f32; 2]> {
    let to_world = model * canvas_to_local(size, units);
    let to_canvas = to_world.inverse();
    let (o, d) = (
        to_canvas.transform_point3(origin),
        to_canvas.transform_vector3(direction),
    );
    if d.z.abs() < 1e-9 {
        return None;
    }
    let t = -o.z / d.z;
    if t < 0.0 {
        return None;
    }
    let p = o + d * t;
    ((0.0..=units[0]).contains(&p.x) && (0.0..=units[1]).contains(&p.y)).then_some([p.x, p.y])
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

    /// Text in a font, wrapped at `max_width` (see [`UiCommand::TextBox`]).
    #[allow(clippy::too_many_arguments)]
    pub fn text_box(
        &mut self,
        position: [f32; 2],
        size: f32,
        color: [f32; 4],
        align: TextAlign,
        font: u32,
        max_width: f32,
        text: impl Into<String>,
    ) {
        self.commands.push(UiCommand::TextBox {
            position,
            size,
            color,
            align,
            font,
            max_width,
            text: text.into(),
        });
    }

    /// Text with a [`TextStyle`] (Phase 70c), wrapped at `max_width` as
    /// [`UiCanvas::text_box`] is.
    #[allow(clippy::too_many_arguments)]
    pub fn styled_text(
        &mut self,
        position: [f32; 2],
        size: f32,
        color: [f32; 4],
        align: TextAlign,
        font: u32,
        max_width: f32,
        text: &str,
        style: TextStyle,
    ) {
        self.commands.push(UiCommand::StyledText {
            position,
            size,
            color,
            align,
            font,
            max_width,
            text: text.to_owned(),
            style,
        });
    }

    /// Clips what is drawn after this to `rect`, or stops clipping.
    pub fn set_clip(&mut self, rect: Option<[f32; 4]>) {
        self.commands.push(UiCommand::Clip(rect));
    }

    pub fn image(&mut self, rect: [f32; 4], color: [f32; 4], path: impl Into<String>) {
        self.commands.push(UiCommand::Image {
            rect,
            color,
            path: path.into(),
        });
    }

    /// An image drawn as a nine-slice (see [`UiCommand::NineSlice`]).
    pub fn nine_slice(
        &mut self,
        rect: [f32; 4],
        color: [f32; 4],
        path: impl Into<String>,
        slice: [f32; 4],
        borders: [f32; 4],
    ) {
        self.commands.push(UiCommand::NineSlice {
            rect,
            color,
            path: path.into(),
            slice,
            borders,
        });
    }

    /// Text with inline spans (see [`UiCommand::RichText`]).
    #[allow(clippy::too_many_arguments)]
    pub fn rich_text(
        &mut self,
        position: [f32; 2],
        size: f32,
        color: [f32; 4],
        align: TextAlign,
        font: u32,
        bold_font: u32,
        text: impl Into<String>,
    ) {
        self.commands.push(UiCommand::RichText {
            position,
            size,
            color,
            align,
            font,
            bold_font,
            text: text.into(),
        });
    }

    pub fn rounded_rect(&mut self, rect: [f32; 4], radius: f32, color: [f32; 4]) {
        self.commands.push(UiCommand::RoundedRect {
            rect,
            radius,
            color,
        });
    }

    pub fn border(&mut self, rect: [f32; 4], width: f32, radius: f32, color: [f32; 4]) {
        self.commands.push(UiCommand::Border {
            rect,
            width,
            radius,
            color,
        });
    }

    pub fn linear_gradient(&mut self, rect: [f32; 4], angle: f32, from: [f32; 4], to: [f32; 4]) {
        self.commands.push(UiCommand::LinearGradient {
            rect,
            angle,
            from,
            to,
        });
    }

    pub fn radial_gradient(&mut self, rect: [f32; 4], inner: [f32; 4], outer: [f32; 4]) {
        self.commands
            .push(UiCommand::RadialGradient { rect, inner, outer });
    }

    /// A turned, scaled quad, solid or showing part of an image.
    pub fn quad(
        &mut self,
        center: [f32; 2],
        size: [f32; 2],
        rotation: f32,
        color: [f32; 4],
        image: Option<(String, [f32; 4])>,
    ) {
        let (path, uv_rect) = match image {
            Some((path, uv)) => (Some(path), uv),
            None => (None, [0.0, 0.0, 1.0, 1.0]),
        };
        self.commands.push(UiCommand::Quad {
            center,
            size,
            rotation,
            color,
            path,
            uv_rect,
        });
    }

    /// Filled triangles, every three points one, each point with its own colour. The shorter
    /// list's length, down to a multiple of three, is how many points are drawn; none draws
    /// nothing.
    pub fn triangles(&mut self, points: &[[f32; 2]], colors: &[[f32; 4]]) {
        let count = points.len().min(colors.len()) / 3 * 3;
        if count == 0 {
            return;
        }
        self.commands.push(UiCommand::Triangles {
            points: points[..count].to_vec(),
            colors: colors[..count].to_vec(),
        });
    }

    /// The UI scale in force: [`UiCanvas::ui_scale`], or one.
    pub fn scale(&self) -> f32 {
        if self.ui_scale > 0.0 {
            self.ui_scale
        } else {
            1.0
        }
    }

    /// Width and height of the screen in UI units (16:9 until the first frame is drawn).
    pub fn screen_size(&self) -> [f32; 2] {
        if self.size[1] > 0.0 {
            self.size
        } else {
            [
                UI_HEIGHT * 16.0 / 9.0 / self.scale(),
                UI_HEIGHT / self.scale(),
            ]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_core::math::{Mat4, Quat, Vec3};

    #[test]
    fn a_ray_finds_where_it_meets_a_turned_world_canvas() {
        // A canvas 2 x 1 world units, 200 x 100 UI units, turned a quarter about y and moved
        // to x = 5: its face looks along +x.
        let model = Mat4::from_rotation_translation(
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            Vec3::new(5.0, 0.0, 0.0),
        );
        // A ray from the left along +x hits its middle.
        let hit = world_canvas_hit(
            model,
            [2.0, 1.0],
            [200.0, 100.0],
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::X,
        )
        .unwrap();
        assert!(
            (hit[0] - 100.0).abs() < 1e-3 && (hit[1] - 50.0).abs() < 1e-3,
            "{hit:?}"
        );
        // Up a quarter of a metre is a quarter of the canvas up.
        let hit = world_canvas_hit(
            model,
            [2.0, 1.0],
            [200.0, 100.0],
            Vec3::new(0.0, 0.25, 0.0),
            Vec3::X,
        )
        .unwrap();
        assert!((hit[1] - 25.0).abs() < 1e-3);
        // Past its edge, along it, or behind the ray: no hit.
        assert!(
            world_canvas_hit(
                model,
                [2.0, 1.0],
                [200.0, 100.0],
                Vec3::new(0.0, 2.0, 0.0),
                Vec3::X
            )
            .is_none()
        );
        assert!(world_canvas_hit(model, [2.0, 1.0], [200.0, 100.0], Vec3::ZERO, Vec3::Z).is_none());
        assert!(
            world_canvas_hit(
                model,
                [2.0, 1.0],
                [200.0, 100.0],
                Vec3::new(9.0, 0.0, 0.0),
                Vec3::X
            )
            .is_none()
        );
    }

    #[test]
    fn triangles_keep_whole_triangles_of_the_shorter_list() {
        let mut canvas = UiCanvas::default();
        let points = [[0.0, 0.0], [10.0, 0.0], [0.0, 10.0], [5.0, 5.0], [6.0, 6.0]];
        let colors = [[1.0, 0.0, 0.0, 1.0]; 7];
        canvas.triangles(&points, &colors);
        assert_eq!(
            canvas.commands,
            vec![UiCommand::Triangles {
                points: points[..3].to_vec(),
                colors: colors[..3].to_vec(),
            }]
        );
        // Fewer colours than a triangle needs: nothing at all.
        canvas.triangles(&points, &colors[..2]);
        assert_eq!(canvas.commands.len(), 1);
    }
}
