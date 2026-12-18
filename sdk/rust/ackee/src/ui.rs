//! UI and accessibility (ABI 1.40, Phase 59): rounded rectangles, borders, gradients,
//! nine-slices, turned quads and rich text; strings in the run's locale; captions; and canvases
//! in the world. ABI 1.58 adds filled triangles with a colour at each corner.
//!
//! [`Context::text`] reads a key from the project's string tables in the run's locale
//! (`strings/<locale>.strings.ron`), filled from named arguments; a plural entry picks its form
//! from `count` by the locale's rules. A key no table has answers with itself, so a missing
//! string shows up on screen rather than as nothing.
//!
//! [`Context::ui_world_target`] sends the `ui_*` draws that follow to an entity's world canvas
//! (a panel in the scene, or a billboard over a head) until it is set back to the screen with
//! `None`, which every callback starts with. [`Context::ui_world_hit`] is where the mouse points
//! on one, in its units, for a button on it.
//!
//! On an engine older than 1.40, the rounded rectangle and the gradients draw as plain
//! rectangles (the gradient in its first colour), rich text draws as plain text with its markup,
//! the other draws draw nothing, a key answers with itself, the locale is `en`, no caption
//! shows and there are no world canvases. On one older than 1.58 triangles draw nothing.

use ackee_script_api::*;
use glam::Vec2;

use crate::text::{Font, align_raw, read_text};
use crate::{Align, Color, Context, Entity, Rect};

impl Context<'_> {
    /// Whether the engine has the ABI 1.40 draws, strings, captions and world canvases.
    pub fn has_ui_v2(&self) -> bool {
        self.api().abi_minor >= ACKEE_UI_MINOR
    }

    /// A rectangle with corners rounded to `radius` UI units.
    pub fn ui_rounded_rect(&mut self, rect: Rect, radius: f32, color: Color) {
        if !self.has_ui_v2() {
            return self.ui_rect(rect, color);
        }
        // SAFETY: both values are readable.
        unsafe { (self.api().ui_rounded_rect)(self.raw.host, &rect.raw(), radius, &color.raw()) };
    }

    /// A rectangle's outline `width` thick, inside its edge, corners rounded to `radius`.
    pub fn ui_border(&mut self, rect: Rect, width: f32, radius: f32, color: Color) {
        if self.has_ui_v2() {
            // SAFETY: both values are readable.
            unsafe {
                (self.api().ui_border)(self.raw.host, &rect.raw(), width, radius, &color.raw())
            };
        }
    }

    /// A rectangle filled from `from` to `to` along `angle` radians (0 left to right, a
    /// quarter turn top to bottom).
    pub fn ui_linear_gradient(&mut self, rect: Rect, angle: f32, from: Color, to: Color) {
        if !self.has_ui_v2() {
            return self.ui_rect(rect, from);
        }
        // SAFETY: the values are readable.
        unsafe {
            (self.api().ui_linear_gradient)(
                self.raw.host,
                &rect.raw(),
                angle,
                &from.raw(),
                &to.raw(),
            )
        };
    }

    /// The ellipse in a rectangle, `inner` at its centre and `outer` at its edge.
    pub fn ui_radial_gradient(&mut self, rect: Rect, inner: Color, outer: Color) {
        if !self.has_ui_v2() {
            return self.ui_rect(rect, inner);
        }
        // SAFETY: the values are readable.
        unsafe {
            (self.api().ui_radial_gradient)(self.raw.host, &rect.raw(), &inner.raw(), &outer.raw())
        };
    }

    /// An image as a nine-slice: its corners kept, its edges and middle stretched. `slice` is
    /// the image's borders as fractions of it (left, top, right, bottom in `x`, `y`, `width`,
    /// `height`) and `borders` how wide they are drawn, in UI units.
    pub fn ui_nine_slice(
        &mut self,
        rect: Rect,
        path: &str,
        slice: Rect,
        borders: Rect,
        color: Color,
    ) {
        if self.has_ui_v2() {
            // SAFETY: `path` is valid for its length and the values are readable.
            unsafe {
                (self.api().ui_nine_slice)(
                    self.raw.host,
                    &rect.raw(),
                    path.as_ptr().cast(),
                    path.len(),
                    &slice.raw(),
                    &borders.raw(),
                    &color.raw(),
                )
            };
        }
    }

    /// A quad `size` big about `center`, turned `rotation` radians clockwise: solid, or showing
    /// the `uv` rectangle (0 to 1) of an image.
    pub fn ui_quad(
        &mut self,
        center: Vec2,
        size: Vec2,
        rotation: f32,
        color: Color,
        image: Option<(&str, Rect)>,
    ) {
        if !self.has_ui_v2() {
            return;
        }
        let (path, uv) = image.unwrap_or(("", Rect::new(0.0, 0.0, 1.0, 1.0)));
        // SAFETY: `path` is valid for its length and the values are readable.
        unsafe {
            (self.api().ui_quad)(
                self.raw.host,
                &AckeeVec2 {
                    x: center.x,
                    y: center.y,
                },
                &AckeeVec2 {
                    x: size.x,
                    y: size.y,
                },
                rotation,
                &color.raw(),
                path.as_ptr().cast(),
                path.len(),
                &uv.raw(),
            )
        };
    }

    /// Whether the engine fills triangles in the UI (ABI 1.58).
    pub fn has_ui_triangles(&self) -> bool {
        self.api().abi_minor >= ACKEE_UI_TRIANGLES_MINOR
    }

    /// Filled triangles: every three points one, each point with its own colour, blended across
    /// the triangle. Points are UI units, cut by the clip rectangle like every other draw. The
    /// shorter of the two lists, down to a multiple of three, is how many points are drawn. On an
    /// engine older than 1.58 nothing is drawn.
    pub fn ui_triangles(&mut self, points: &[Vec2], colors: &[Color]) {
        let count = points.len().min(colors.len()) / 3 * 3;
        if count == 0 || !self.has_ui_triangles() {
            return;
        }
        let points: Vec<AckeeVec2> = points[..count]
            .iter()
            .map(|p| AckeeVec2 { x: p.x, y: p.y })
            .collect();
        let colors: Vec<AckeeColor> = colors[..count].iter().map(|c| c.raw()).collect();
        host_call!(self, ui_triangles, points.as_ptr(), colors.as_ptr(), count);
    }

    /// Text with inline spans: `[color=#rrggbb]…[/color]`, `[b]…[/b]` (in `bold`),
    /// `[size=N]…[/size]`, `[img=path]` and `[icon=Action]` (the glyph of the key or button
    /// the action is bound to on the device last used). `[[` is a bracket.
    #[allow(clippy::too_many_arguments)]
    pub fn ui_rich_text(
        &mut self,
        position: Vec2,
        size: f32,
        text: &str,
        color: Color,
        align: Align,
        font: Font,
        bold: Font,
    ) {
        if !self.has_ui_v2() {
            return self.ui_text(position, size, text, color, align);
        }
        // SAFETY: `text` is valid for its length and the values are readable.
        unsafe {
            (self.api().ui_rich_text)(
                self.raw.host,
                &AckeeVec2 {
                    x: position.x,
                    y: position.y,
                },
                size,
                &color.raw(),
                align_raw(align),
                font.0,
                bold.0,
                text.as_ptr().cast(),
                text.len(),
            )
        };
    }

    /// The string `key` in the run's locale, `{name}` filled from `args`; a plural entry picks
    /// its form from the argument named `count`. A key no table has answers with itself.
    pub fn text(&self, key: &str, args: &[(&str, &str)]) -> String {
        if !self.has_ui_v2() {
            return key.to_owned();
        }
        let pairs: Vec<AckeeStr> = args
            .iter()
            .flat_map(|(name, value)| [*name, *value])
            .map(|part| AckeeStr {
                data: part.as_ptr().cast(),
                length: part.len(),
            })
            .collect();
        read_text(|buffer| {
            // SAFETY: the key and the pairs are readable, `buffer` writable for its length.
            unsafe {
                (self.api().text_get)(
                    self.raw.host,
                    key.as_ptr().cast(),
                    key.len(),
                    pairs.as_ptr(),
                    args.len(),
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                )
            }
        })
    }

    /// The string `key` for `count` of something: [`Context::text`] with `count` its argument.
    pub fn text_count(&self, key: &str, count: i64) -> String {
        self.text(key, &[("count", &count.to_string())])
    }

    /// The run's locale, as `pt-BR`: the player's setting, else the system's, else the
    /// project's default.
    pub fn locale(&self) -> String {
        if !self.has_ui_v2() {
            return "en".to_owned();
        }
        read_text(|buffer| {
            // SAFETY: `buffer` is writable for its length.
            unsafe {
                (self.api().locale_get)(self.raw.host, buffer.as_mut_ptr().cast(), buffer.len())
            }
        })
    }

    /// Shows a caption for `seconds`: `text` a string key or the line itself, `speaker` (a
    /// name, or empty) before it. False for an empty line or a time that isn't positive. A
    /// player with captions off sees none; the report still lists it.
    pub fn show_caption(&mut self, speaker: &str, text: &str, seconds: f32) -> bool {
        // SAFETY: both strings are valid for their lengths.
        self.has_ui_v2()
            && unsafe {
                (self.api().caption_show)(
                    self.raw.host,
                    speaker.as_ptr().cast(),
                    speaker.len(),
                    text.as_ptr().cast(),
                    text.len(),
                    seconds,
                )
            }
    }

    /// Sends the `ui_*` draws that follow to the entity's world canvas, or back to the screen
    /// with `None`. False when the entity has no world canvas (the draws stay where they were
    /// going).
    pub fn ui_world_target(&mut self, canvas: Option<Entity>) -> bool {
        let entity = canvas.map_or_else(AckeeEntity::default, |e| e.0);
        // SAFETY: plain values.
        self.has_ui_v2() && unsafe { (self.api().ui_world_target)(self.raw.host, entity) }
    }

    /// Draws on the entity's world canvas inside `draw`, then on the screen again. False, and
    /// nothing drawn, when the entity has no world canvas.
    pub fn ui_on_world(&mut self, canvas: Entity, draw: impl FnOnce(&mut Self)) -> bool {
        if !self.ui_world_target(Some(canvas)) {
            return false;
        }
        draw(self);
        self.ui_world_target(None);
        true
    }

    /// Where the mouse's ray from the active camera meets the entity's world canvas, in its UI
    /// units; `None` when it misses.
    pub fn ui_world_hit(&self, canvas: Entity) -> Option<Vec2> {
        if !self.has_ui_v2() {
            return None;
        }
        let mut out = AckeeVec2::default();
        // SAFETY: `out` is writable.
        let hit = unsafe { (self.api().ui_world_hit)(self.raw.host, canvas.0, &mut out) };
        hit.then(|| Vec2::new(out.x, out.y))
    }
}

/// What a widget is to a screen reader (ABI 1.49).
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccessRole {
    /// Text that is read and not used.
    Label = ACKEE_ROLE_LABEL,
    Button = ACKEE_ROLE_BUTTON,
    /// A switch, on or off (a check box).
    Toggle = ACKEE_ROLE_TOGGLE,
    Slider = ACKEE_ROLE_SLIDER,
    ListItem = ACKEE_ROLE_LIST_ITEM,
    Tab = ACKEE_ROLE_TAB,
    TextField = ACKEE_ROLE_TEXT_FIELD,
    /// A choice stepped through one option at a time (a combo box).
    Cycle = ACKEE_ROLE_CYCLE,
}

impl Context<'_> {
    /// Whether the engine hears about widgets for a screen reader and sets a world canvas's
    /// depth test (ABI 1.49).
    pub fn has_accessible(&self) -> bool {
        self.api().abi_minor >= ACKEE_ACCESSIBLE_MINOR
    }

    /// Tells a screen reader about a widget drawn this frame: its role, the label it reads and
    /// whether it has the focus. The widget kit does this for every widget it draws; nothing
    /// on an older engine.
    pub fn ui_accessible(&mut self, role: AccessRole, label: &str, focused: bool) {
        if self.has_accessible() {
            // SAFETY: `label` is valid for its length.
            unsafe {
                (self.api().ui_accessible)(
                    self.raw.host,
                    role as u32,
                    label.as_ptr().cast(),
                    label.len(),
                    focused,
                );
            }
        }
    }

    /// Whether an entity's world canvas is hidden by what is in front of it (`true`) or drawn
    /// over the scene. False for an entity without one, and on an older engine.
    pub fn set_world_canvas_depth_test(&mut self, canvas: Entity, depth_test: bool) -> bool {
        // SAFETY: plain values.
        self.has_accessible()
            && unsafe {
                (self.api().ui_world_canvas_depth_test)(self.raw.host, canvas.0, depth_test)
            }
    }
}
