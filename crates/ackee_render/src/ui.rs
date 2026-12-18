//! In-game UI rendering: rectangles, text and images from the [`UiCanvas`], drawn over
//! the final image. Text is laid out by [`crate::text`] in the fonts of the world's
//! [`UiFonts`] (Hack by default, see `fonts/Hack-LICENSE.txt`) and
//! rasterized on demand into a glyph atlas at the exact pixel size it is drawn.
//!
//! The atlas is a list of pages. When a page is full the next glyph starts a new one; nothing
//! is cleared in the middle of a frame, because a glyph drawn earlier in the frame still points
//! at its place. Between frames, an atlas that has grown past [`MAX_PAGES`] starts again from
//! one page.
//!
//! Everything up to the GPU upload is plain CPU work ([`UiBuilder`]), so what a frame's UI
//! draws is tested without a device. Clipping (`UiCommand::Clip`) is done there too: quads are
//! cut to the clip rectangle with their texture coordinates, so a clip costs no draw call.
//!
//! **Styled text (Phase 70c).** `UiCommand::StyledText` adds letter spacing, line height,
//! justification, an ellipsis, outlines and shadows to a text box, and can draw from a second
//! atlas of multi-channel signed distance fields ([`crate::msdf`]) instead of the coverage
//! atlas: one field a glyph, made the first time it is drawn at [`crate::msdf::FIELD_EM`]
//! texels to the em, and drawn by a second pipeline that finds the edge from the field at any
//! scale (`fs_ui_field` in `ui.wgsl`). On the coverage atlas an outline is the glyph drawn
//! eight times round its place and a shadow is drawn hard; on the field, both are the field's
//! true distance (its alpha) read at a wider edge, the shadow softened.

use crate::graph::BeginPass as _;
use std::borrow::Cow;
use std::collections::HashMap;

use ackee_core::Handle;
use ackee_scene::ui::{TextAlign, UI_HEIGHT, UiCanvas, UiCommand};
use bytemuck::{Pod, Zeroable};

use crate::renderer::GpuTexture;
use crate::text::{Placed, TextStyle, UiFonts, kern, layout_styled, line_advance};

/// Width and height of an atlas page, in texels.
pub const ATLAS_SIZE: u32 = 1024;
/// Pages the atlas may grow to before it starts again, between frames.
pub const MAX_PAGES: usize = 8;
const ATLAS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct UiVertex {
    /// Clip space.
    pub position: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    /// A world canvas's depth (Phase 59c): its normalized depth, and 1 to test it against the
    /// scene's or 0 to draw on top, which is what every screen vertex has.
    pub depth: [f32; 2],
    /// How a distance-field glyph is read (Phase 70c): how far its edge moves out, as a share
    /// of the field's range (an outline), how soft the edge is in the same units (a shadow),
    /// and 1 to read the true distance in alpha rather than the channels' median. Zero for
    /// everything else, which the coverage pipeline does not read.
    pub field: [f32; 4],
}

/// A glyph's place in the atlas and its metrics, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glyph {
    /// The atlas page it is on.
    pub page: u32,
    /// Atlas UV rectangle: min u, min v, max u, max v.
    pub uv: [f32; 4],
    pub width: f32,
    pub height: f32,
    pub xmin: f32,
    pub ymin: f32,
    pub advance: f32,
}

/// What a run of vertices samples.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum UiTexture {
    /// A page of the glyph atlas (page 0 also holds the solid block rectangles sample).
    Atlas(u32),
    /// A page of the distance-field atlas (Phase 70c), drawn by the field pipeline.
    Field(u32),
    /// An image, by its path.
    Image(String),
}

/// A page of the glyph atlas: one byte of coverage a texel, packed in shelves.
#[derive(Debug, Clone)]
pub struct AtlasPage {
    pub pixels: Vec<u8>,
    cursor: (u32, u32),
    row_height: u32,
    /// Changed since it was last uploaded.
    pub dirty: bool,
}

impl AtlasPage {
    fn new(first: bool) -> Self {
        let mut pixels = vec![0u8; (ATLAS_SIZE * ATLAS_SIZE) as usize];
        if first {
            // A solid 4x4 block at the origin for rectangles (sampled at its center).
            for y in 0..4 {
                for x in 0..4 {
                    pixels[(y * ATLAS_SIZE + x) as usize] = 255;
                }
            }
        }
        Self {
            pixels,
            cursor: if first { (6, 0) } else { (0, 0) },
            row_height: if first { 4 } else { 0 },
            dirty: true,
        }
    }

    /// Room for a `w` x `h` glyph with a pixel of padding: where, or `None` when full.
    fn place(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if self.cursor.0 + w + 1 > ATLAS_SIZE {
            self.cursor = (0, self.cursor.1 + self.row_height + 1);
            self.row_height = 0;
        }
        if self.cursor.1 + h + 1 > ATLAS_SIZE || w + 1 > ATLAS_SIZE {
            return None;
        }
        let at = self.cursor;
        self.cursor.0 += w + 1;
        self.row_height = self.row_height.max(h);
        Some(at)
    }
}

/// What a glyph in the atlas is: a character's, or a glyph index the shaper chose (Phase 59d).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum GlyphKey {
    Character(char),
    Index(u16),
}

/// The glyph atlas: pages of rasterized glyphs, by face, character or glyph index, and pixel
/// size.
#[derive(Debug, Clone)]
pub struct GlyphAtlas {
    pub pages: Vec<AtlasPage>,
    glyphs: HashMap<(u32, GlyphKey, u32), Option<Glyph>>,
    /// The distance-field atlas (Phase 70c), which only styled text draws from.
    pub fields: FieldAtlas,
}

impl Default for GlyphAtlas {
    fn default() -> Self {
        Self {
            pages: vec![AtlasPage::new(true)],
            glyphs: HashMap::new(),
            fields: FieldAtlas::default(),
        }
    }
}

impl GlyphAtlas {
    /// Starts again from one page if the atlas has grown past [`MAX_PAGES`]. Called between
    /// frames, never during one.
    pub fn trim(&mut self) {
        if self.pages.len() > MAX_PAGES {
            let fields = std::mem::take(&mut self.fields);
            *self = Self::default();
            self.fields = fields;
        }
        if self.fields.pages.len() > MAX_PAGES {
            self.fields = FieldAtlas::default();
        }
    }

    /// The glyph for `character` in face `face` at `px` pixels, rasterized into the atlas the
    /// first time it is asked for.
    pub fn glyph(&mut self, fonts: &UiFonts, face: u32, character: char, px: u32) -> Option<Glyph> {
        self.rasterized(fonts, face, GlyphKey::Character(character), px)
    }

    /// The glyph with index `index` in face `face` at `px` pixels: what the shaper chose.
    pub fn indexed_glyph(
        &mut self,
        fonts: &UiFonts,
        face: u32,
        index: u16,
        px: u32,
    ) -> Option<Glyph> {
        self.rasterized(fonts, face, GlyphKey::Index(index), px)
    }

    fn rasterized(&mut self, fonts: &UiFonts, face: u32, key: GlyphKey, px: u32) -> Option<Glyph> {
        if let Some(glyph) = self.glyphs.get(&(face, key, px)) {
            return *glyph;
        }
        let font = &fonts.face(face)?.font;
        let (metrics, coverage) = match key {
            GlyphKey::Character(character) => font.rasterize(character, px as f32),
            GlyphKey::Index(index) => font.rasterize_indexed(index, px as f32),
        };
        let (w, h) = (metrics.width as u32, metrics.height as u32);
        let mut glyph = Glyph {
            page: 0,
            uv: [0.0; 4],
            width: w as f32,
            height: h as f32,
            xmin: metrics.xmin as f32,
            ymin: metrics.ymin as f32,
            advance: metrics.advance_width,
        };
        if w > 0 && h > 0 {
            if w + 1 > ATLAS_SIZE || h + 1 > ATLAS_SIZE {
                self.glyphs.insert((face, key, px), None);
                return None;
            }
            // Shelf packing on the last page; a full page starts the next one.
            let last = self.pages.len() - 1;
            let (page, (x0, y0)) = match self.pages[last].place(w, h) {
                Some(at) => (last, at),
                None => {
                    self.pages.push(AtlasPage::new(false));
                    let at = self.pages[last + 1]
                        .place(w, h)
                        .expect("an empty page holds any glyph that fits a page");
                    (last + 1, at)
                }
            };
            let pixels = &mut self.pages[page].pixels;
            for row in 0..h {
                let start = ((y0 + row) * ATLAS_SIZE + x0) as usize;
                let src = (row * w) as usize;
                pixels[start..start + w as usize].copy_from_slice(&coverage[src..src + w as usize]);
            }
            let size = ATLAS_SIZE as f32;
            glyph.page = page as u32;
            glyph.uv = [
                x0 as f32 / size,
                y0 as f32 / size,
                (x0 + w) as f32 / size,
                (y0 + h) as f32 / size,
            ];
            self.pages[page].dirty = true;
        }
        self.glyphs.insert((face, key, px), Some(glyph));
        Some(glyph)
    }
}

/// A page of the distance-field atlas: RGBA texels, packed in shelves.
#[derive(Debug, Clone)]
pub struct FieldPage {
    pub rgba: Vec<u8>,
    cursor: (u32, u32),
    row_height: u32,
    /// Changed since it was last uploaded.
    pub dirty: bool,
}

impl Default for FieldPage {
    fn default() -> Self {
        Self {
            rgba: vec![0u8; (ATLAS_SIZE * ATLAS_SIZE * 4) as usize],
            cursor: (0, 0),
            row_height: 0,
            dirty: true,
        }
    }
}

impl FieldPage {
    /// Room for a `w` x `h` field with a texel of padding: where, or `None` when full.
    fn place(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if self.cursor.0 + w + 1 > ATLAS_SIZE {
            self.cursor = (0, self.cursor.1 + self.row_height + 1);
            self.row_height = 0;
        }
        if self.cursor.1 + h + 1 > ATLAS_SIZE || w + 1 > ATLAS_SIZE {
            return None;
        }
        let at = self.cursor;
        self.cursor.0 += w + 1;
        self.row_height = self.row_height.max(h);
        Some(at)
    }
}

/// A glyph's place in the distance-field atlas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FieldGlyph {
    pub page: u32,
    /// Atlas UV rectangle: min u, min v, max u, max v.
    pub uv: [f32; 4],
    /// The field's edges in ems from the pen on the baseline: left, bottom, right, top.
    pub plane: [f32; 4],
}

/// The distance-field atlas (Phase 70c): a glyph's field at [`crate::msdf::FIELD_EM`] texels
/// to the em, whatever size it is drawn at, made the first time it is asked for.
#[derive(Debug, Clone, Default)]
pub struct FieldAtlas {
    pub pages: Vec<FieldPage>,
    glyphs: HashMap<(u32, GlyphKey), Option<FieldGlyph>>,
}

impl FieldAtlas {
    /// The field of a glyph of face `face`, by character or by the shaper's index; `None` for
    /// one with no outline.
    fn glyph(&mut self, fonts: &UiFonts, face: u32, key: GlyphKey) -> Option<FieldGlyph> {
        if let Some(glyph) = self.glyphs.get(&(face, key)) {
            return *glyph;
        }
        let made = fonts.face(face).and_then(|f| {
            let index = match key {
                GlyphKey::Character(character) => f.font.lookup_glyph_index(character),
                GlyphKey::Index(index) => index,
            };
            crate::msdf::glyph_field(&f.bytes, index)
        });
        let placed = made.and_then(|field| {
            let (w, h) = (field.width, field.height);
            if self.pages.is_empty() {
                self.pages.push(FieldPage::default());
            }
            let last = self.pages.len() - 1;
            let (page, (x0, y0)) = match self.pages[last].place(w, h) {
                Some(at) => (last, at),
                None => {
                    self.pages.push(FieldPage::default());
                    (last + 1, self.pages[last + 1].place(w, h)?)
                }
            };
            let rgba = &mut self.pages[page].rgba;
            for row in 0..h {
                let start = (((y0 + row) * ATLAS_SIZE + x0) * 4) as usize;
                let src = (row * w * 4) as usize;
                rgba[start..start + (w * 4) as usize]
                    .copy_from_slice(&field.rgba[src..src + (w * 4) as usize]);
            }
            self.pages[page].dirty = true;
            let size = ATLAS_SIZE as f32;
            Some(FieldGlyph {
                page: page as u32,
                uv: [
                    x0 as f32 / size,
                    y0 as f32 / size,
                    (x0 + w) as f32 / size,
                    (y0 + h) as f32 / size,
                ],
                plane: field.plane,
            })
        });
        self.glyphs.insert((face, key), placed);
        placed
    }
}

/// A frame's UI as vertices and the runs of them that share a texture.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UiMesh {
    pub vertices: Vec<UiVertex>,
    pub batches: Vec<(UiTexture, std::ops::Range<u32>)>,
}

/// Builds a frame's UI vertices on the CPU.
#[derive(Debug)]
pub struct UiBuilder<'a> {
    pub fonts: &'a UiFonts,
    pub atlas: &'a mut GlyphAtlas,
    /// The target's size in pixels.
    pub size: (u32, u32),
}

/// A rectangle in pixels, `[x0, y0, x1, y1]`.
type Bounds = [f32; 4];

impl UiBuilder<'_> {
    /// The vertices of `canvas`, drawing only the images `has_image` says are there.
    pub fn build(&mut self, canvas: &UiCanvas, has_image: impl Fn(&str) -> bool) -> UiMesh {
        let mut mesh = UiMesh::default();
        // World canvases first (Phase 59c), so the screen's UI is drawn over them.
        for draw in &canvas.world {
            self.world_canvas(&mut mesh, draw, &has_image);
        }
        let screen = self.build_inner(canvas, &has_image);
        append(&mut mesh, screen);
        mesh
    }

    /// A world canvas: built in its own UI units as if it were a screen of them, and each
    /// vertex taken from there through its matrix to the screen's clip space. A triangle
    /// with a vertex behind the camera is dropped.
    fn world_canvas(
        &mut self,
        mesh: &mut UiMesh,
        draw: &ackee_scene::ui::WorldDraw,
        has_image: &dyn Fn(&str) -> bool,
    ) {
        let width = draw.units[0].max(1.0).ceil();
        let saved = self.size;
        self.size = (width as u32, UI_HEIGHT as u32);
        let local = self.build_inner(
            &UiCanvas {
                commands: draw.commands.clone(),
                ..Default::default()
            },
            has_image,
        );
        self.size = saved;
        let to_clip = ackee_core::math::Mat4::from_cols_array_2d(&draw.to_clip);
        let mut placed = UiMesh::default();
        for (texture, range) in &local.batches {
            let start = placed.vertices.len() as u32;
            for triangle in local.vertices[range.start as usize..range.end as usize]
                .as_chunks::<3>()
                .0
            {
                let projected: Option<Vec<UiVertex>> = triangle
                    .iter()
                    .map(|v| {
                        // Back from the canvas's own clip space to its UI units, then out.
                        let x = (v.position[0] + 1.0) * 0.5 * width;
                        let y = (1.0 - v.position[1]) * 0.5 * UI_HEIGHT;
                        let p = to_clip * ackee_core::math::Vec4::new(x, y, 0.0, 1.0);
                        (p.w > 1e-4).then(|| UiVertex {
                            position: [p.x / p.w, p.y / p.w],
                            depth: [p.z / p.w, f32::from(u8::from(draw.depth_test))],
                            ..*v
                        })
                    })
                    .collect();
                if let Some(projected) = projected {
                    placed.vertices.extend(projected);
                }
            }
            let end = placed.vertices.len() as u32;
            if end > start {
                placed.batches.push((texture.clone(), start..end));
            }
        }
        append(mesh, placed);
    }

    fn build_inner(&mut self, canvas: &UiCanvas, has_image: &dyn Fn(&str) -> bool) -> UiMesh {
        let (width, height) = self.size;
        let scale = height as f32 / UI_HEIGHT * canvas.scale();
        let (w, h) = (width as f32, height as f32);
        let mut mesh = UiMesh::default();
        let solid = [2.0 / ATLAS_SIZE as f32; 4];
        let mut clip: Option<Bounds> = None;

        for command in &canvas.commands {
            match command {
                UiCommand::Clip(rect) => {
                    clip = rect.map(|[x, y, rw, rh]| {
                        [x * scale, y * scale, (x + rw) * scale, (y + rh) * scale]
                    });
                }
                UiCommand::Rect { rect, color } => {
                    let [x, y, rw, rh] = rect.map(|v| v * scale);
                    push_quad(
                        &mut mesh,
                        (w, h),
                        clip,
                        UiTexture::Atlas(0),
                        [x, y, x + rw, y + rh],
                        solid,
                        *color,
                    );
                }
                UiCommand::Image { rect, color, path } => {
                    if !has_image(path) {
                        continue;
                    }
                    let [x, y, rw, rh] = rect.map(|v| v * scale);
                    push_quad(
                        &mut mesh,
                        (w, h),
                        clip,
                        UiTexture::Image(path.clone()),
                        [x, y, x + rw, y + rh],
                        [0.0, 0.0, 1.0, 1.0],
                        *color,
                    );
                }
                UiCommand::Text {
                    position,
                    size,
                    color,
                    align,
                    text,
                } => self.text(
                    &mut mesh,
                    (w, h),
                    clip,
                    (*position, *size, *color, *align),
                    0,
                    0.0,
                    text,
                    scale,
                    &TextStyle::default(),
                ),
                UiCommand::RichText {
                    position,
                    size,
                    color,
                    align,
                    font,
                    bold_font,
                    text,
                } => {
                    if !ackee_scene::rich_text::has_markup(text) {
                        // Exactly the plain draw.
                        self.text(
                            &mut mesh,
                            (w, h),
                            clip,
                            (*position, *size, *color, *align),
                            *font,
                            0.0,
                            text,
                            scale,
                            &TextStyle::default(),
                        );
                        continue;
                    }
                    self.rich_text(
                        &mut mesh,
                        (w, h),
                        clip,
                        (*position, *size, *color, *align),
                        (*font, *bold_font),
                        text,
                        scale,
                        has_image,
                    );
                }
                UiCommand::NineSlice {
                    rect,
                    color,
                    path,
                    slice,
                    borders,
                } => {
                    if !has_image(path) {
                        continue;
                    }
                    for (quad, uv) in
                        nine_slice(rect.map(|v| v * scale), *slice, borders.map(|v| v * scale))
                    {
                        push_quad(
                            &mut mesh,
                            (w, h),
                            clip,
                            UiTexture::Image(path.clone()),
                            quad,
                            uv,
                            *color,
                        );
                    }
                }
                UiCommand::RoundedRect {
                    rect,
                    radius,
                    color,
                } => {
                    let outline = rounded(rect.map(|v| v * scale), radius * scale);
                    let points = outline
                        .iter()
                        .map(|&p| (p, [solid[0], solid[1]], *color))
                        .collect();
                    push_polygon(&mut mesh, (w, h), clip, UiTexture::Atlas(0), points);
                }
                UiCommand::Border {
                    rect,
                    width,
                    radius,
                    color,
                } => {
                    let [x, y, rw, rh] = rect.map(|v| v * scale);
                    let width = (width * scale).min(rw * 0.5).min(rh * 0.5).max(0.0);
                    let outer = rounded([x, y, rw, rh], radius * scale);
                    let inner = rounded(
                        [x + width, y + width, rw - 2.0 * width, rh - 2.0 * width],
                        (radius * scale - width).max(0.0),
                    );
                    // The ring between the two outlines, a quad a segment; both have the same
                    // number of points, at the same angles.
                    for i in 0..outer.len() {
                        let j = (i + 1) % outer.len();
                        let points = [outer[i], outer[j], inner[j], inner[i]]
                            .iter()
                            .map(|&p| (p, [solid[0], solid[1]], *color))
                            .collect();
                        push_polygon(&mut mesh, (w, h), clip, UiTexture::Atlas(0), points);
                    }
                }
                UiCommand::LinearGradient {
                    rect,
                    angle,
                    from,
                    to,
                } => {
                    let [x, y, rw, rh] = rect.map(|v| v * scale);
                    let (dx, dy) = (angle.cos(), angle.sin());
                    let corners = [[x, y], [x + rw, y], [x + rw, y + rh], [x, y + rh]];
                    // Each corner's colour from where it falls along the direction, the
                    // nearest corner `from` and the farthest `to`: linear across the quad, so
                    // the triangles carry it exactly.
                    let along: Vec<f32> = corners.iter().map(|c| c[0] * dx + c[1] * dy).collect();
                    let (lo, hi) = along
                        .iter()
                        .fold((f32::MAX, f32::MIN), |(lo, hi), &a| (lo.min(a), hi.max(a)));
                    let points = corners
                        .iter()
                        .zip(&along)
                        .map(|(&c, &a)| {
                            let t = if hi > lo { (a - lo) / (hi - lo) } else { 0.0 };
                            (c, [solid[0], solid[1]], mix(*from, *to, t))
                        })
                        .collect();
                    push_polygon(&mut mesh, (w, h), clip, UiTexture::Atlas(0), points);
                }
                UiCommand::RadialGradient { rect, inner, outer } => {
                    let [x, y, rw, rh] = rect.map(|v| v * scale);
                    let center = [x + rw * 0.5, y + rh * 0.5];
                    let ring = ellipse(center, [rw * 0.5, rh * 0.5]);
                    for i in 0..ring.len() {
                        let j = (i + 1) % ring.len();
                        let points = vec![
                            (center, [solid[0], solid[1]], *inner),
                            (ring[i], [solid[0], solid[1]], *outer),
                            (ring[j], [solid[0], solid[1]], *outer),
                        ];
                        push_polygon(&mut mesh, (w, h), clip, UiTexture::Atlas(0), points);
                    }
                }
                UiCommand::Quad {
                    center,
                    size,
                    rotation,
                    color,
                    path,
                    uv_rect,
                } => {
                    let texture = match path {
                        Some(path) if has_image(path) => UiTexture::Image(path.clone()),
                        Some(_) => continue,
                        None => UiTexture::Atlas(0),
                    };
                    let uv = match path {
                        Some(_) => *uv_rect,
                        None => solid,
                    };
                    let (c, sn) = (rotation.cos(), rotation.sin());
                    let (hx, hy) = (size[0] * scale * 0.5, size[1] * scale * 0.5);
                    let [cx, cy] = center.map(|v| v * scale);
                    let points = [
                        (-hx, -hy, uv[0], uv[1]),
                        (hx, -hy, uv[2], uv[1]),
                        (hx, hy, uv[2], uv[3]),
                        (-hx, hy, uv[0], uv[3]),
                    ]
                    .iter()
                    .map(|&(px, py, u, v)| {
                        (
                            [cx + px * c - py * sn, cy + px * sn + py * c],
                            [u, v],
                            *color,
                        )
                    })
                    .collect();
                    push_polygon(&mut mesh, (w, h), clip, texture, points);
                }
                UiCommand::Triangles { points, colors } => {
                    for (corners, tints) in points
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .zip(colors.as_chunks::<3>().0)
                    {
                        let points = corners
                            .iter()
                            .zip(tints)
                            .map(|(p, c)| (p.map(|v| v * scale), [solid[0], solid[1]], *c))
                            .collect();
                        push_polygon(&mut mesh, (w, h), clip, UiTexture::Atlas(0), points);
                    }
                }
                UiCommand::TextBox {
                    position,
                    size,
                    color,
                    align,
                    font,
                    max_width,
                    text,
                } => self.text(
                    &mut mesh,
                    (w, h),
                    clip,
                    (*position, *size, *color, *align),
                    *font,
                    *max_width,
                    text,
                    scale,
                    &TextStyle::default(),
                ),
                UiCommand::StyledText {
                    position,
                    size,
                    color,
                    align,
                    font,
                    max_width,
                    text,
                    style,
                } => self.text(
                    &mut mesh,
                    (w, h),
                    clip,
                    (*position, *size, *color, *align),
                    *font,
                    *max_width,
                    text,
                    scale,
                    style,
                ),
            }
        }
        mesh
    }

    /// Text, laid out in UI units and drawn line by line in pixels.
    ///
    /// A line is drawn exactly as the single line of Hack text always was: its glyphs
    /// rasterized at the rounded pixel size, its width the sum of their pixel advances, the pen
    /// starting at the rounded left edge. Kerning, which Hack does not have, is added between
    /// neighbours from the same face. A shaped line (Phase 59d) draws the shaper's glyphs, in
    /// visual order, at the shaper's advances and offsets scaled to the pixel size. A style
    /// (Phase 70c) spaces the glyphs, lines and justified words, and draws a shadow and an
    /// outline behind the glyphs; with its distance field it draws them from the field atlas
    /// ([`UiBuilder::field_text`]).
    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        mesh: &mut UiMesh,
        target: (f32, f32),
        clip: Option<Bounds>,
        (position, size, color, align): ([f32; 2], f32, [f32; 4], TextAlign),
        font: u32,
        max_width: f32,
        text: &str,
        scale: f32,
        style: &TextStyle,
    ) {
        if style.distance_field {
            self.field_text(
                mesh,
                target,
                clip,
                (position, size, color, align),
                font,
                max_width,
                text,
                scale,
                style,
            );
            return;
        }
        let px = (size * scale).round().max(1.0) as u32;
        let lines = layout_styled(self.fonts, font, size, text, max_width, style);
        let chain = self.fonts.chain(font);
        let line_metrics = self.fonts.face(chain[0]).and_then(|face| {
            face.font
                .horizontal_line_metrics(px as f32)
                .map(|metrics| metrics.ascent)
        });
        let ascent = line_metrics.unwrap_or(px as f32 * 0.8);
        let spacing = style.letter_spacing * scale;
        let line_step = line_advance(size, style);
        // Every glyph's quad, page and texture coordinates, drawn after the shadow and the
        // outline made from them.
        let mut quads: Vec<(u32, Bounds, [f32; 4])> = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            let glyphs: Vec<(Placed, Option<Glyph>)> = line
                .glyphs
                .iter()
                .map(|placed| {
                    let glyph = match placed.shaped {
                        Some(shaped) => self
                            .atlas
                            .indexed_glyph(self.fonts, placed.face, shaped.glyph, px)
                            .map(|glyph| Glyph {
                                advance: shaped.advance * px as f32,
                                ..glyph
                            }),
                        None => self
                            .atlas
                            .glyph(self.fonts, placed.face, placed.character, px),
                    };
                    (*placed, glyph)
                })
                .collect();
            let kerning: Vec<f32> = (0..glyphs.len())
                .map(|i| {
                    if i == 0 {
                        return 0.0;
                    }
                    kern(self.fonts, glyphs[i - 1].0, glyphs[i].0, px as f32).unwrap_or(0.0)
                })
                .collect();
            let has_kerning = kerning.iter().any(|&k| k != 0.0);
            let mut text_width: f32 = glyphs
                .iter()
                .filter_map(|(_, g)| *g)
                .map(|g| g.advance)
                .sum();
            if has_kerning {
                text_width += kerning.iter().sum::<f32>();
            }
            let gaps = glyphs.len().saturating_sub(1) as f32;
            if spacing != 0.0 {
                text_width += spacing * gaps;
            }
            let (word_extra, gap_extra) =
                justified(style, line, &glyphs, max_width * scale - text_width);
            if word_extra != 0.0 || gap_extra != 0.0 {
                text_width = max_width * scale;
            }
            let left = position[0] * scale
                - match align {
                    TextAlign::Left => 0.0,
                    TextAlign::Center => text_width * 0.5,
                    TextAlign::Right => text_width,
                };
            let top = (position[1] + line_step * index as f32) * scale;
            let baseline = (top + ascent).round();
            let mut pen = left.round();
            for (i, (placed, glyph)) in glyphs.into_iter().enumerate() {
                if has_kerning {
                    pen += kerning[i];
                }
                if i > 0 && (spacing != 0.0 || gap_extra != 0.0) {
                    pen += spacing + gap_extra;
                }
                let Some(glyph) = glyph else { continue };
                if glyph.width > 0.0 {
                    let [dx, dy] = placed
                        .shaped
                        .map_or([0.0, 0.0], |shaped| shaped.offset.map(|o| o * px as f32));
                    let x0 = pen + glyph.xmin + dx;
                    let y1 = baseline - glyph.ymin - dy;
                    quads.push((
                        glyph.page,
                        [x0, y1 - glyph.height, x0 + glyph.width, y1],
                        glyph.uv,
                    ));
                }
                pen += glyph.advance;
                if placed.character == ' ' && word_extra != 0.0 {
                    pen += word_extra;
                }
            }
        }
        let moved = |rect: Bounds, [dx, dy]: [f32; 2]| {
            [rect[0] + dx, rect[1] + dy, rect[2] + dx, rect[3] + dy]
        };
        if style.shadow_color[3] > 0.0 {
            let offset = style.shadow_offset.map(|o| o * scale);
            for &(page, rect, uv) in &quads {
                let rect = moved(rect, offset);
                push_quad(
                    mesh,
                    target,
                    clip,
                    UiTexture::Atlas(page),
                    rect,
                    uv,
                    style.shadow_color,
                );
            }
        }
        if style.outline_width > 0.0 {
            // The glyph eight times round its place, the outline's width away.
            let r = style.outline_width * scale;
            for k in 0..8 {
                let angle = k as f32 * std::f32::consts::FRAC_PI_4;
                let offset = [r * angle.cos(), r * angle.sin()];
                for &(page, rect, uv) in &quads {
                    let rect = moved(rect, offset);
                    push_quad(
                        mesh,
                        target,
                        clip,
                        UiTexture::Atlas(page),
                        rect,
                        uv,
                        style.outline_color,
                    );
                }
            }
        }
        for (page, rect, uv) in quads {
            push_quad(mesh, target, clip, UiTexture::Atlas(page), rect, uv, color);
        }
    }

    /// Styled text drawn from the distance-field atlas (Phase 70c): laid out as
    /// [`UiBuilder::text`] lays it out, but placed at the exact (unrounded) pixel size, since
    /// a field draws as well at any size; the shadow and outline read the field at a wider
    /// edge.
    #[allow(clippy::too_many_arguments)]
    fn field_text(
        &mut self,
        mesh: &mut UiMesh,
        target: (f32, f32),
        clip: Option<Bounds>,
        (position, size, color, align): ([f32; 2], f32, [f32; 4], TextAlign),
        font: u32,
        max_width: f32,
        text: &str,
        scale: f32,
        style: &TextStyle,
    ) {
        let px = (size * scale).max(1.0);
        let lines = layout_styled(self.fonts, font, size, text, max_width, style);
        let chain = self.fonts.chain(font);
        let ascent = self
            .fonts
            .face(chain[0])
            .and_then(|face| face.font.horizontal_line_metrics(px))
            .map_or(px * 0.8, |metrics| metrics.ascent);
        let spacing = style.letter_spacing * scale;
        let line_step = line_advance(size, style);
        let mut quads: Vec<(u32, Bounds, [f32; 4])> = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            // Each glyph's field and its advance in pixels.
            let glyphs: Vec<(Placed, Option<FieldGlyph>, f32)> = line
                .glyphs
                .iter()
                .map(|placed| {
                    let (key, advance) = match placed.shaped {
                        Some(shaped) => (GlyphKey::Index(shaped.glyph), shaped.advance * px),
                        None => (
                            GlyphKey::Character(placed.character),
                            self.fonts.face(placed.face).map_or(0.0, |f| {
                                f.font.metrics(placed.character, px).advance_width
                            }),
                        ),
                    };
                    let field = self.atlas.fields.glyph(self.fonts, placed.face, key);
                    (*placed, field, advance)
                })
                .collect();
            let kerning: Vec<f32> = (0..glyphs.len())
                .map(|i| {
                    if i == 0 {
                        return 0.0;
                    }
                    kern(self.fonts, glyphs[i - 1].0, glyphs[i].0, px).unwrap_or(0.0)
                })
                .collect();
            let gaps = glyphs.len().saturating_sub(1) as f32;
            let mut text_width: f32 = glyphs.iter().map(|g| g.2).sum::<f32>()
                + kerning.iter().sum::<f32>()
                + spacing * gaps;
            let plain: Vec<(Placed, Option<Glyph>)> = glyphs.iter().map(|g| (g.0, None)).collect();
            let (word_extra, gap_extra) =
                justified(style, line, &plain, max_width * scale - text_width);
            if word_extra != 0.0 || gap_extra != 0.0 {
                text_width = max_width * scale;
            }
            let left = position[0] * scale
                - match align {
                    TextAlign::Left => 0.0,
                    TextAlign::Center => text_width * 0.5,
                    TextAlign::Right => text_width,
                };
            let baseline = (position[1] + line_step * index as f32) * scale + ascent;
            let mut pen = left;
            for (i, (placed, field, advance)) in glyphs.into_iter().enumerate() {
                pen += kerning[i];
                if i > 0 {
                    pen += spacing + gap_extra;
                }
                if let Some(field) = field {
                    let [dx, dy] = placed
                        .shaped
                        .map_or([0.0, 0.0], |shaped| shaped.offset.map(|o| o * px));
                    let [l, b, r, t] = field.plane;
                    let x = pen + dx;
                    let y = baseline - dy;
                    quads.push((
                        field.page,
                        [x + l * px, y - t * px, x + r * px, y - b * px],
                        field.uv,
                    ));
                }
                pen += advance;
                if placed.character == ' ' {
                    pen += word_extra;
                }
            }
        }
        // The field's range in UI pixels at this size, which outline and shadow widths are
        // turned into shares of.
        let range_px = crate::msdf::FIELD_RANGE * px / crate::msdf::FIELD_EM;
        let range = crate::msdf::FIELD_RANGE;
        let moved = |rect: Bounds, [dx, dy]: [f32; 2]| {
            [rect[0] + dx, rect[1] + dy, rect[2] + dx, rect[3] + dy]
        };
        // An outline can be at most most of the field's half range wide, and a soft edge only
        // as soft as what is left: the field ends at the quad's margin.
        let grow = (style.outline_width * scale / range_px).clamp(0.0, 0.45);
        if style.shadow_color[3] > 0.0 {
            let offset = style.shadow_offset.map(|o| o * scale);
            let soft = (style.shadow_softness * scale / range_px).clamp(0.0, 0.5 - grow);
            for &(page, rect, uv) in &quads {
                push_field_quad(
                    mesh,
                    target,
                    clip,
                    UiTexture::Field(page),
                    moved(rect, offset),
                    uv,
                    style.shadow_color,
                    [range, grow, soft, 1.0],
                );
            }
        }
        if style.outline_width > 0.0 {
            for &(page, rect, uv) in &quads {
                push_field_quad(
                    mesh,
                    target,
                    clip,
                    UiTexture::Field(page),
                    rect,
                    uv,
                    style.outline_color,
                    // The true distance: away from the edge the channels' median is no
                    // distance at all, and an outline read from it grows stray arcs.
                    [range, grow, 0.0, 1.0],
                );
            }
        }
        for (page, rect, uv) in quads {
            push_field_quad(
                mesh,
                target,
                clip,
                UiTexture::Field(page),
                rect,
                uv,
                color,
                [range, 0.0, 0.0, 0.0],
            );
        }
    }
}

/// How much wider a justified line's spaces are (or, with none, the gaps between its
/// characters), in pixels: `extra` shared out over a line that is wrapped and does not end its
/// paragraph, nothing otherwise.
fn justified(
    style: &TextStyle,
    line: &crate::text::Line,
    glyphs: &[(Placed, Option<Glyph>)],
    extra: f32,
) -> (f32, f32) {
    if !style.justify || line.ends_paragraph || extra <= 0.0 || !extra.is_finite() {
        return (0.0, 0.0);
    }
    let spaces = glyphs.iter().filter(|(p, _)| p.character == ' ').count();
    if spaces > 0 {
        (extra / spaces as f32, 0.0)
    } else if glyphs.len() > 1 {
        (0.0, extra / (glyphs.len() - 1) as f32)
    } else {
        (0.0, 0.0)
    }
}

impl UiBuilder<'_> {
    /// Rich text (Phase 59b): each line's spans measured, the line aligned as a whole, and
    /// each span drawn at its place with the tops of differently sized spans set so their
    /// baselines meet. An image span is a square as tall as its text; one that isn't there
    /// draws its label in brackets.
    #[allow(clippy::too_many_arguments)]
    fn rich_text(
        &mut self,
        mesh: &mut UiMesh,
        target: (f32, f32),
        clip: Option<Bounds>,
        (position, size, color, align): ([f32; 2], f32, [f32; 4], TextAlign),
        (font, bold_font): (u32, u32),
        text: &str,
        scale: f32,
        has_image: &dyn Fn(&str) -> bool,
    ) {
        let mut top = position[1];
        for line in text.split('\n') {
            let spans: Vec<ackee_scene::rich_text::Span> = ackee_scene::rich_text::parse(line)
                .into_iter()
                .map(|mut span| {
                    if let Some((path, label)) = &span.image
                        && !has_image(path)
                    {
                        span.text = format!("[{label}]");
                        span.image = None;
                    }
                    span
                })
                .collect();
            let tallest = spans
                .iter()
                .map(|s| s.size.unwrap_or(size))
                .fold(size, f32::max);
            let width = |span: &ackee_scene::rich_text::Span| {
                let span_size = span.size.unwrap_or(size);
                match &span.image {
                    Some(_) => span_size,
                    None => {
                        let face = if span.bold { bold_font } else { font };
                        crate::text::measure(self.fonts, face, span_size, &span.text, 0.0)[0]
                    }
                }
            };
            let widths: Vec<f32> = spans.iter().map(width).collect();
            let total: f32 = widths.iter().sum();
            let mut x = position[0]
                - match align {
                    TextAlign::Left => 0.0,
                    TextAlign::Center => total * 0.5,
                    TextAlign::Right => total,
                };
            for (span, span_width) in spans.iter().zip(widths) {
                let span_size = span.size.unwrap_or(size);
                // Baselines meet: a smaller span starts lower by the difference in ascent.
                let y = top + (tallest - span_size) * 0.8;
                let span_color = span.color.unwrap_or(color);
                match &span.image {
                    Some((path, _)) => {
                        let rect = [
                            x * scale,
                            y * scale,
                            (x + span_size) * scale,
                            (y + span_size) * scale,
                        ];
                        push_quad(
                            mesh,
                            target,
                            clip,
                            UiTexture::Image(path.clone()),
                            rect,
                            [0.0, 0.0, 1.0, 1.0],
                            span_color,
                        );
                    }
                    None => {
                        let face = if span.bold { bold_font } else { font };
                        self.text(
                            mesh,
                            target,
                            clip,
                            ([x, y], span_size, span_color, TextAlign::Left),
                            face,
                            0.0,
                            &span.text,
                            scale,
                            &TextStyle::default(),
                        );
                    }
                }
                x += span_width;
            }
            top += tallest;
        }
    }
}

/// `more` after `mesh`, batches merged where they meet on one texture.
fn append(mesh: &mut UiMesh, more: UiMesh) {
    let offset = mesh.vertices.len() as u32;
    mesh.vertices.extend(more.vertices);
    for (texture, range) in more.batches {
        let range = range.start + offset..range.end + offset;
        match mesh.batches.last_mut() {
            Some((last, r)) if *last == texture && r.end == range.start => r.end = range.end,
            _ => mesh.batches.push((texture, range)),
        }
    }
}

/// Adds a quad over `rect` (pixels) sampling `uv`, cut to `clip`, to the batch for `texture`.
fn push_quad(
    mesh: &mut UiMesh,
    target: (f32, f32),
    clip: Option<Bounds>,
    texture: UiTexture,
    rect: Bounds,
    uv: [f32; 4],
    color: [f32; 4],
) {
    push_field_quad(mesh, target, clip, texture, rect, uv, color, [0.0; 4]);
}

/// [`push_quad`] with how a distance-field glyph is read ([`UiVertex::field`]).
#[allow(clippy::too_many_arguments)]
fn push_field_quad(
    mesh: &mut UiMesh,
    (w, h): (f32, f32),
    clip: Option<Bounds>,
    texture: UiTexture,
    rect: Bounds,
    uv: [f32; 4],
    color: [f32; 4],
    field: [f32; 4],
) {
    let (mut rect, mut uv) = (rect, uv);
    if let Some(clip) = clip {
        let Some((cut, cut_uv)) = clip_quad(rect, uv, clip) else {
            return;
        };
        rect = cut;
        uv = cut_uv;
    }
    let start = mesh.vertices.len() as u32;
    let clip_space = |x: f32, y: f32| [x / w * 2.0 - 1.0, 1.0 - y / h * 2.0];
    let [x0, y0, x1, y1] = rect;
    let corners = [
        (x0, y0, uv[0], uv[1]),
        (x1, y0, uv[2], uv[1]),
        (x1, y1, uv[2], uv[3]),
        (x0, y1, uv[0], uv[3]),
    ];
    for i in [0, 1, 2, 0, 2, 3] {
        let (x, y, u, v) = corners[i];
        mesh.vertices.push(UiVertex {
            position: clip_space(x, y),
            uv: [u, v],
            color,
            depth: [0.0, 0.0],
            field,
        });
    }
    let end = mesh.vertices.len() as u32;
    match mesh.batches.last_mut() {
        Some((last, range)) if *last == texture && range.end == start => range.end = end,
        _ => mesh.batches.push((texture, start..end)),
    }
}

/// Segments a quarter circle is drawn with.
const ARC_SEGMENTS: usize = 8;

fn mix(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// The outline of a rectangle `[x, y, width, height]` with corners rounded to `radius`
/// (clamped to half its shorter side), clockwise on screen from the top-left corner's arc:
/// always `4 * (ARC_SEGMENTS + 1)` points, so two outlines pair up point for point.
pub(crate) fn rounded([x, y, w, h]: [f32; 4], radius: f32) -> Vec<[f32; 2]> {
    let r = radius.max(0.0).min(w.max(0.0) * 0.5).min(h.max(0.0) * 0.5);
    let corners = [
        ([x + r, y + r], std::f32::consts::PI),
        ([x + w - r, y + r], std::f32::consts::PI * 1.5),
        ([x + w - r, y + h - r], 0.0),
        ([x + r, y + h - r], std::f32::consts::FRAC_PI_2),
    ];
    let mut points = Vec::with_capacity(4 * (ARC_SEGMENTS + 1));
    for (center, start) in corners {
        for i in 0..=ARC_SEGMENTS {
            let a = start + std::f32::consts::FRAC_PI_2 * i as f32 / ARC_SEGMENTS as f32;
            points.push([center[0] + r * a.cos(), center[1] + r * a.sin()]);
        }
    }
    points
}

/// Points around an ellipse, clockwise on screen.
fn ellipse(center: [f32; 2], radii: [f32; 2]) -> Vec<[f32; 2]> {
    let n = 4 * ARC_SEGMENTS;
    (0..n)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / n as f32;
            [
                center[0] + radii[0] * a.cos(),
                center[1] + radii[1] * a.sin(),
            ]
        })
        .collect()
}

/// The nine quads of a nine-slice in pixels, with their texture coordinates: `slice` the
/// image's borders as fractions, `borders` the drawn borders in pixels (shrunk in proportion
/// where they would overlap).
pub(crate) fn nine_slice(
    rect: [f32; 4],
    slice: [f32; 4],
    borders: [f32; 4],
) -> Vec<(Bounds, [f32; 4])> {
    let [x, y, w, h] = rect;
    let [l, t, r, b] = borders.map(|v| v.max(0.0));
    let sx = if l + r > w && l + r > 0.0 {
        w / (l + r)
    } else {
        1.0
    };
    let sy = if t + b > h && t + b > 0.0 {
        h / (t + b)
    } else {
        1.0
    };
    let xs = [x, x + l * sx, x + w - r * sx, x + w];
    let ys = [y, y + t * sy, y + h - b * sy, y + h];
    let us = [0.0, slice[0], 1.0 - slice[2], 1.0];
    let vs = [0.0, slice[1], 1.0 - slice[3], 1.0];
    let mut quads = Vec::with_capacity(9);
    for row in 0..3 {
        for column in 0..3 {
            let quad = [xs[column], ys[row], xs[column + 1], ys[row + 1]];
            if quad[2] > quad[0] && quad[3] > quad[1] {
                quads.push((quad, [us[column], vs[row], us[column + 1], vs[row + 1]]));
            }
        }
    }
    quads
}

/// A convex polygon of `(pixel, uv, colour)` points, clipped to `clip` (every attribute
/// following the cut) and drawn as a fan.
fn push_polygon(
    mesh: &mut UiMesh,
    (w, h): (f32, f32),
    clip: Option<Bounds>,
    texture: UiTexture,
    points: Vec<([f32; 2], [f32; 2], [f32; 4])>,
) {
    let mut points = points;
    if let Some([x0, y0, x1, y1]) = clip {
        // Sutherland–Hodgman against the four edges, interpolating uv and colour.
        let edges: [(usize, f32, bool); 4] =
            [(0, x0, true), (0, x1, false), (1, y0, true), (1, y1, false)];
        for (axis, at, keep_above) in edges {
            let inside = |p: &([f32; 2], [f32; 2], [f32; 4])| {
                if keep_above {
                    p.0[axis] >= at
                } else {
                    p.0[axis] <= at
                }
            };
            let mut out = Vec::with_capacity(points.len() + 2);
            for i in 0..points.len() {
                let (a, b) = (points[i], points[(i + 1) % points.len()]);
                let (ia, ib) = (inside(&a), inside(&b));
                if ia {
                    out.push(a);
                }
                if ia != ib {
                    let t = (at - a.0[axis]) / (b.0[axis] - a.0[axis]);
                    let lerp2 = |p: [f32; 2], q: [f32; 2]| {
                        [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]
                    };
                    out.push((lerp2(a.0, b.0), lerp2(a.1, b.1), mix(a.2, b.2, t)));
                }
            }
            points = out;
            if points.len() < 3 {
                return;
            }
        }
    }
    if points.len() < 3 {
        return;
    }
    let start = mesh.vertices.len() as u32;
    let clip_space = |x: f32, y: f32| [x / w * 2.0 - 1.0, 1.0 - y / h * 2.0];
    for i in 1..points.len() - 1 {
        for p in [points[0], points[i], points[i + 1]] {
            mesh.vertices.push(UiVertex {
                position: clip_space(p.0[0], p.0[1]),
                uv: p.1,
                color: p.2,
                depth: [0.0, 0.0],
                field: [0.0; 4],
            });
        }
    }
    let end = mesh.vertices.len() as u32;
    match mesh.batches.last_mut() {
        Some((last, range)) if *last == texture && range.end == start => range.end = end,
        _ => mesh.batches.push((texture, start..end)),
    }
}

/// `rect` and `uv` cut to `clip`, with the texture coordinates following the cut; `None` when
/// nothing is left. A quad wholly inside is returned unchanged, to the bit.
fn clip_quad(rect: Bounds, uv: [f32; 4], clip: Bounds) -> Option<(Bounds, [f32; 4])> {
    let [x0, y0, x1, y1] = rect;
    let cut = [
        x0.max(clip[0]),
        y0.max(clip[1]),
        x1.min(clip[2]),
        y1.min(clip[3]),
    ];
    if cut[0] >= cut[2] || cut[1] >= cut[3] {
        return None;
    }
    if cut == rect {
        return Some((rect, uv));
    }
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let along = |v: f32, lo: f32, hi: f32| if hi > lo { (v - lo) / (hi - lo) } else { 0.0 };
    let cut_uv = [
        lerp(uv[0], uv[2], along(cut[0], x0, x1)),
        lerp(uv[1], uv[3], along(cut[1], y0, y1)),
        lerp(uv[0], uv[2], along(cut[2], x0, x1)),
        lerp(uv[1], uv[3], along(cut[3], y0, y1)),
    ];
    Some((cut, cut_uv))
}

/// Uploaded textures for [`UiCommand::Image`] paths. The engine fills this resource before
/// rendering; images whose path is missing are skipped.
#[derive(Debug, Clone, Default)]
pub struct UiTextures(pub HashMap<String, Handle<GpuTexture>>);

/// A page of the atlas on the GPU.
struct GpuPage {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

pub(crate) struct UiRenderer {
    pipeline: wgpu::RenderPipeline,
    /// Draws distance-field glyphs (Phase 70c): the same vertices, read by `fs_ui_field`.
    field_pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    /// The scene's depth and how to read it, for depth-tested world canvases (Phase 59c).
    depth_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    atlas: GlyphAtlas,
    pages: Vec<GpuPage>,
    /// The distance-field atlas's pages on the GPU.
    field_pages: Vec<GpuPage>,
    vertex_buffer: wgpu::Buffer,
    vertex_capacity: usize,
    /// A 1 x 1 depth texture at the far plane, read when the frame has no scene depth.
    far: (wgpu::Texture, wgpu::TextureView),
    far_cleared: bool,
    /// The scale from the target's pixels to the depth texture's.
    depth_params: wgpu::Buffer,
}

impl UiRenderer {
    pub(crate) fn new(
        device: &wgpu::Device,
        output_format: wgpu::TextureFormat,
        shader_source: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee ui shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(shader_source)),
        });
        let layout = texture_layout(device, "ackee ui texture layout");
        let depth_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee ui depth layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    // The depth buffer as an unfilterable float texture, as the flare pass
                    // binds it: wgpu's GL backend cannot load from a depth texture, and the
                    // UI pipeline would not be made at all on the Downlevel GL tier.
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee ui layout"),
            bind_group_layouts: &[Some(&layout), Some(&depth_layout)],
            immediate_size: 0,
        });
        let make = |label, vertex_entry, fragment_entry, attributes: &[wgpu::VertexAttribute]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vertex_entry),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<UiVertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes,
                    })],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment_entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: output_format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache,
            })
        };
        let pipeline = make(
            "ackee ui pipeline",
            "vs_ui",
            "fs_ui",
            &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x2],
        );
        let field_pipeline = make(
            "ackee ui field pipeline",
            "vs_ui_field",
            "fs_ui_field",
            &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x2, 4 => Float32x4],
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee ui sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let vertex_capacity = 1024;
        // What the world canvases are tested against when there is no scene depth to read:
        // the far plane everywhere, which hides nothing.
        let far = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee ui far depth"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::renderer::DEPTH_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let far_view = far.create_view(&Default::default());
        let depth_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee ui depth params"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            vertex_buffer: vertex_buffer(device, vertex_capacity),
            vertex_capacity,
            pipeline,
            field_pipeline,
            layout,
            depth_layout,
            sampler,
            atlas: GlyphAtlas::default(),
            pages: Vec::new(),
            field_pages: Vec::new(),
            far: (far, far_view),
            far_cleared: false,
            depth_params,
        }
    }

    /// A GPU texture for each atlas page, with the changed pages uploaded.
    fn upload_pages(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.pages.len() > self.atlas.pages.len() {
            self.pages.truncate(self.atlas.pages.len());
        }
        while self.pages.len() < self.atlas.pages.len() {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee glyph atlas"),
                size: wgpu::Extent3d {
                    width: ATLAS_SIZE,
                    height: ATLAS_SIZE,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: ATLAS_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let bind_group = bind_texture(
                device,
                &self.layout,
                &texture.create_view(&Default::default()),
                &self.sampler,
            );
            self.pages.push(GpuPage {
                texture,
                bind_group,
            });
            if let Some(page) = self.atlas.pages.get_mut(self.pages.len() - 1) {
                page.dirty = true;
            }
        }
        for (page, gpu) in self.atlas.pages.iter_mut().zip(&self.pages) {
            if !page.dirty {
                continue;
            }
            let rgba: Vec<u8> = page
                .pixels
                .iter()
                .flat_map(|&a| [255, 255, 255, a])
                .collect();
            queue.write_texture(
                gpu.texture.as_image_copy(),
                &rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * ATLAS_SIZE),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: ATLAS_SIZE,
                    height: ATLAS_SIZE,
                    depth_or_array_layers: 1,
                },
            );
            page.dirty = false;
        }
        // The distance-field pages (Phase 70c), uploaded as they are.
        let fields = &mut self.atlas.fields.pages;
        self.field_pages.truncate(fields.len());
        while self.field_pages.len() < fields.len() {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee glyph field atlas"),
                size: wgpu::Extent3d {
                    width: ATLAS_SIZE,
                    height: ATLAS_SIZE,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: ATLAS_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let bind_group = bind_texture(
                device,
                &self.layout,
                &texture.create_view(&Default::default()),
                &self.sampler,
            );
            self.field_pages.push(GpuPage {
                texture,
                bind_group,
            });
            fields[self.field_pages.len() - 1].dirty = true;
        }
        for (page, gpu) in fields.iter_mut().zip(&self.field_pages) {
            if !page.dirty {
                continue;
            }
            queue.write_texture(
                gpu.texture.as_image_copy(),
                &page.rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * ATLAS_SIZE),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: ATLAS_SIZE,
                    height: ATLAS_SIZE,
                    depth_or_array_layers: 1,
                },
            );
            page.dirty = false;
        }
    }

    /// Builds this frame's vertices for a target of `width` x `height` pixels and draws them.
    /// `depth` is the scene's depth buffer and its size, which depth-tested world canvases are
    /// hidden behind (Phase 59c); without it they draw on top, as other canvases do.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        canvas: &UiCanvas,
        fonts: &UiFonts,
        textures: &HashMap<String, wgpu::TextureView>,
        (width, height): (u32, u32),
        depth: Option<(&wgpu::TextureView, (u32, u32))>,
    ) {
        if canvas.commands.is_empty() && canvas.world.is_empty() {
            return;
        }
        if !self.far_cleared {
            // The far plane, once: a depth texture starts undefined.
            encoder.begin_pass(&wgpu::RenderPassDescriptor {
                label: Some("ackee ui far depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.far.1,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.far_cleared = true;
        }
        let (depth_view, depth_size) = depth.unwrap_or((&self.far.1, (1, 1)));
        let scale = [
            depth_size.0 as f32 / width.max(1) as f32,
            depth_size.1 as f32 / height.max(1) as f32,
            0.0,
            0.0,
        ];
        queue.write_buffer(&self.depth_params, 0, bytemuck::cast_slice(&scale));
        let depth_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee ui depth"),
            layout: &self.depth_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.depth_params.as_entire_binding(),
                },
            ],
        });
        // Only between frames: a glyph drawn earlier in this frame keeps its place.
        self.atlas.trim();
        let mesh = UiBuilder {
            fonts,
            atlas: &mut self.atlas,
            size: (width, height),
        }
        .build(canvas, |path| textures.contains_key(path));
        if mesh.vertices.is_empty() {
            return;
        }
        self.upload_pages(device, queue);
        if mesh.vertices.len() > self.vertex_capacity {
            self.vertex_capacity = mesh.vertices.len().next_power_of_two();
            self.vertex_buffer = vertex_buffer(device, self.vertex_capacity);
        }
        queue.write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(&mesh.vertices));

        let image_groups: HashMap<String, wgpu::BindGroup> = mesh
            .batches
            .iter()
            .filter_map(|(texture, _)| match texture {
                UiTexture::Image(path) => Some(path),
                UiTexture::Atlas(_) | UiTexture::Field(_) => None,
            })
            .filter_map(|path| {
                let view = textures.get(path)?;
                Some((
                    path.to_owned(),
                    bind_texture(device, &self.layout, view, &self.sampler),
                ))
            })
            .collect();
        let mut pass = encoder.begin_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee ui pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(1, &depth_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        let mut drawing_fields = false;
        for (texture, range) in mesh.batches {
            let group = match &texture {
                UiTexture::Image(path) => match image_groups.get(path.as_str()) {
                    Some(group) => group,
                    None => continue,
                },
                UiTexture::Atlas(page) => match self.pages.get(*page as usize) {
                    Some(page) => &page.bind_group,
                    None => continue,
                },
                UiTexture::Field(page) => match self.field_pages.get(*page as usize) {
                    Some(page) => &page.bind_group,
                    None => continue,
                },
            };
            // The field pipeline for distance-field glyphs, the other for everything else.
            let fields = matches!(texture, UiTexture::Field(_));
            if fields != drawing_fields {
                pass.set_pipeline(if fields {
                    &self.field_pipeline
                } else {
                    &self.pipeline
                });
                drawing_fields = fields;
            }
            pass.set_bind_group(0, group, &[]);
            pass.draw(range, 0..1);
        }
    }
}

pub(crate) fn texture_layout(device: &wgpu::Device, label: &str) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

pub(crate) fn bind_texture(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ackee texture bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

fn vertex_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee ui vertices"),
        size: (capacity * size_of::<UiVertex>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::Face;

    fn build(canvas: &UiCanvas, fonts: &UiFonts, atlas: &mut GlyphAtlas) -> UiMesh {
        UiBuilder {
            fonts,
            atlas,
            size: (1280, 720),
        }
        .build(canvas, |_| true)
    }

    /// Pixels a clip-space position is at, on a 1280 x 720 target.
    fn pixels(v: &UiVertex) -> [f32; 2] {
        [
            (v.position[0] + 1.0) * 0.5 * 1280.0,
            (1.0 - v.position[1]) * 0.5 * 720.0,
        ]
    }

    #[test]
    fn a_clipped_list_draws_nothing_outside_its_rectangle() {
        let fonts = UiFonts::default();
        let mut atlas = GlyphAtlas::default();
        let mut canvas = UiCanvas::default();
        let clip = [100.0, 100.0, 300.0, 120.0];
        canvas.set_clip(Some(clip));
        // A scrolled list: rows above, inside and below the rectangle.
        for row in 0..12 {
            let y = 40.0 + row as f32 * 24.0;
            canvas.rect([90.0, y, 320.0, 20.0], [0.2, 0.2, 0.2, 1.0]);
            canvas.text(
                [104.0, y],
                18.0,
                [1.0; 4],
                TextAlign::Left,
                format!("Row {row} of the list"),
            );
            canvas.image([420.0, y, 18.0, 18.0], [1.0; 4], "icon.png");
        }
        canvas.set_clip(None);
        canvas.rect([0.0, 0.0, 10.0, 10.0], [1.0; 4]);
        let mesh = build(&canvas, &fonts, &mut atlas);
        let (clipped, after) = mesh.vertices.split_at(mesh.vertices.len() - 6);
        assert!(!clipped.is_empty());
        for vertex in clipped {
            let [x, y] = pixels(vertex);
            assert!(
                (99.99..=400.01).contains(&x) && (99.99..=220.01).contains(&y),
                "{x} {y} is outside the clip"
            );
        }
        // The rectangle after the clip ended is drawn whole, and nothing of the images (at
        // x 420, right of the clip) survives.
        assert_eq!(pixels(&after[0]), [0.0, 0.0]);
        assert!(
            mesh.batches
                .iter()
                .all(|(texture, _)| *texture == UiTexture::Atlas(0)),
            "{:?}",
            mesh.batches
        );
    }

    /// The text drawing before Phase 31, line for line (`git show 5daef0df:crates/ackee_render/
    /// src/ui.rs`): one atlas, Hack alone, one line. Kept here to prove the new builder draws
    /// Hack text to the same vertices, bit for bit, which is what keeps every sample's
    /// screenshots unchanged.
    fn old_text_vertices(
        commands: &[(f32, f32, f32, TextAlign, &str)],
        (width, height): (u32, u32),
    ) -> Vec<UiVertex> {
        let font = fontdue::Font::from_bytes(
            crate::text::DEFAULT_FONT_BYTES,
            fontdue::FontSettings::default(),
        )
        .unwrap();
        let mut glyphs: HashMap<(char, u32), Option<Glyph>> = HashMap::new();
        let (mut cursor, mut row_height) = ((6u32, 0u32), 4u32);
        let mut glyph = |character: char, px: u32| -> Option<Glyph> {
            if let Some(glyph) = glyphs.get(&(character, px)) {
                return *glyph;
            }
            let (metrics, _) = font.rasterize(character, px as f32);
            let (w, h) = (metrics.width as u32, metrics.height as u32);
            let mut glyph = Glyph {
                page: 0,
                uv: [0.0; 4],
                width: w as f32,
                height: h as f32,
                xmin: metrics.xmin as f32,
                ymin: metrics.ymin as f32,
                advance: metrics.advance_width,
            };
            if w > 0 && h > 0 {
                if cursor.0 + w + 1 > ATLAS_SIZE {
                    cursor = (0, cursor.1 + row_height + 1);
                    row_height = 0;
                }
                assert!(
                    cursor.1 + h < ATLAS_SIZE,
                    "the old atlas would have cleared"
                );
                let (x0, y0) = cursor;
                let size = ATLAS_SIZE as f32;
                glyph.uv = [
                    x0 as f32 / size,
                    y0 as f32 / size,
                    (x0 + w) as f32 / size,
                    (y0 + h) as f32 / size,
                ];
                cursor.0 += w + 1;
                row_height = row_height.max(h);
            }
            glyphs.insert((character, px), Some(glyph));
            Some(glyph)
        };
        let scale = height as f32 / UI_HEIGHT;
        let (w, h) = (width as f32, height as f32);
        let clip = |x: f32, y: f32| [x / w * 2.0 - 1.0, 1.0 - y / h * 2.0];
        let mut vertices = Vec::new();
        for &(x, y, size, align, text) in commands {
            let px = (size * scale).round().max(1.0) as u32;
            let line = font.horizontal_line_metrics(px as f32);
            let ascent = line.map_or(px as f32 * 0.8, |m| m.ascent);
            let drawn: Vec<Option<Glyph>> = text.chars().map(|c| glyph(c, px)).collect();
            let text_width: f32 = drawn.iter().flatten().map(|g| g.advance).sum();
            let left = x * scale
                - match align {
                    TextAlign::Left => 0.0,
                    TextAlign::Center => text_width * 0.5,
                    TextAlign::Right => text_width,
                };
            let baseline = (y * scale + ascent).round();
            let mut pen = left.round();
            for glyph in drawn.into_iter().flatten() {
                if glyph.width > 0.0 {
                    let x0 = pen + glyph.xmin;
                    let y1 = baseline - glyph.ymin;
                    let [x0, y0, x1, y1] = [x0, y1 - glyph.height, x0 + glyph.width, y1];
                    let uv = glyph.uv;
                    let corners = [
                        (x0, y0, uv[0], uv[1]),
                        (x1, y0, uv[2], uv[1]),
                        (x1, y1, uv[2], uv[3]),
                        (x0, y1, uv[0], uv[3]),
                    ];
                    for i in [0, 1, 2, 0, 2, 3] {
                        let (x, y, u, v) = corners[i];
                        vertices.push(UiVertex {
                            position: clip(x, y),
                            uv: [u, v],
                            color: [1.0; 4],
                            depth: [0.0, 0.0],
                            field: [0.0; 4],
                        });
                    }
                }
                pen += glyph.advance;
            }
        }
        vertices
    }

    #[test]
    fn styled_text_with_the_default_style_is_a_text_box() {
        let text = "Default style: the same vertices as a text box, wrapped too.";
        let mut plain = UiCanvas::default();
        plain.text_box(
            [40.0, 50.0],
            24.0,
            [1.0; 4],
            TextAlign::Center,
            0,
            300.0,
            text,
        );
        let mut styled = UiCanvas::default();
        styled.styled_text(
            [40.0, 50.0],
            24.0,
            [1.0; 4],
            TextAlign::Center,
            0,
            300.0,
            text,
            TextStyle::default(),
        );
        let fonts = UiFonts::default();
        let a = build(&plain, &fonts, &mut GlyphAtlas::default());
        let b = build(&styled, &fonts, &mut GlyphAtlas::default());
        assert_eq!(a, b);
    }

    #[test]
    fn a_style_spaces_outlines_shadows_and_justifies() {
        let fonts = UiFonts::default();
        let draw = |style: TextStyle, width: f32, text: &str| {
            let mut canvas = UiCanvas::default();
            canvas.styled_text(
                [0.0, 0.0],
                20.0,
                [1.0; 4],
                TextAlign::Left,
                0,
                width,
                text,
                style,
            );
            build(&canvas, &fonts, &mut GlyphAtlas::default())
        };
        let right = |mesh: &UiMesh| {
            mesh.vertices
                .iter()
                .map(|v| pixels(v)[0])
                .fold(f32::MIN, f32::max)
        };
        let plain = draw(TextStyle::default(), 0.0, "ABCD");
        assert_eq!(plain.vertices.len(), 4 * 6);
        // Spacing: three gaps of 10 units more.
        let spaced = draw(
            TextStyle {
                letter_spacing: 10.0,
                ..Default::default()
            },
            0.0,
            "ABCD",
        );
        assert!(
            (right(&spaced) - right(&plain) - 30.0).abs() < 1.01,
            "{} {}",
            right(&spaced),
            right(&plain)
        );
        // An outline is the glyphs eight times more, a shadow once more, both before them.
        let outlined = draw(
            TextStyle {
                outline_width: 2.0,
                outline_color: [0.0, 0.0, 1.0, 1.0],
                shadow_offset: [3.0, 3.0],
                shadow_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
            0.0,
            "ABCD",
        );
        assert_eq!(outlined.vertices.len(), 4 * 6 * 10);
        assert_eq!(
            outlined.vertices[0].color,
            [0.0, 0.0, 0.0, 1.0],
            "the shadow first"
        );
        assert_eq!(
            outlined.vertices.last().unwrap().color,
            [1.0; 4],
            "the glyphs last"
        );
        // Justified: every wrapped line but the last reaches the width.
        let text = "aa bb cc dd ee ff gg hh ii jj";
        let justified = draw(
            TextStyle {
                justify: true,
                ..Default::default()
            },
            100.0,
            text,
        );
        let lines = crate::text::layout(&fonts, 0, 20.0, text, 100.0);
        assert!(lines.len() > 2);
        // Each line's quads: the first lines' last glyph ends near 100 units (the glyph's right
        // edge sits a little inside its advance).
        let mut ends: std::collections::BTreeMap<i32, f32> = Default::default();
        for v in &justified.vertices {
            let [x, y] = pixels(v);
            let row = (y / 20.0) as i32;
            let end = ends.entry(row).or_insert(f32::MIN);
            *end = end.max(x);
        }
        let ends: Vec<f32> = ends.into_values().collect();
        for end in &ends[..ends.len() - 1] {
            assert!(*end > 92.0 && *end <= 100.5, "{ends:?}");
        }
        assert!(
            ends[ends.len() - 1] < 92.0,
            "the last line is left as it is: {ends:?}"
        );
    }

    #[test]
    fn distance_field_text_draws_from_the_field_atlas_at_any_size() {
        let fonts = UiFonts::default();
        let mut atlas = GlyphAtlas::default();
        let mut canvas = UiCanvas::default();
        let style = TextStyle {
            distance_field: true,
            outline_width: 3.0,
            ..Default::default()
        };
        canvas.styled_text(
            [0.0, 0.0],
            30.0,
            [1.0; 4],
            TextAlign::Left,
            0,
            0.0,
            "Ab",
            style,
        );
        canvas.styled_text(
            [0.0, 100.0],
            300.0,
            [1.0; 4],
            TextAlign::Left,
            0,
            0.0,
            "Ab",
            style,
        );
        let mesh = build(&canvas, &fonts, &mut atlas);
        assert!(
            mesh.batches
                .iter()
                .all(|(texture, _)| matches!(texture, UiTexture::Field(0)))
        );
        // Two glyphs' fields, made once for both sizes, and nothing in the coverage atlas.
        assert_eq!(atlas.fields.glyphs.len(), 2);
        assert_eq!(atlas.glyphs.len(), 0);
        // Outline then glyph, for two glyphs at two sizes; the outline's edge moves out.
        assert_eq!(mesh.vertices.len(), 2 * 2 * 2 * 6);
        assert!(mesh.vertices[0].field[1] > 0.0);
        assert_eq!(mesh.vertices.last().unwrap().field[1], 0.0);
        // Ten times the size, ten times the quad.
        let height = |range: std::ops::Range<usize>| {
            let ys: Vec<f32> = mesh.vertices[range].iter().map(|v| pixels(v)[1]).collect();
            ys.iter().copied().fold(f32::MIN, f32::max)
                - ys.iter().copied().fold(f32::MAX, f32::min)
        };
        let small = height(12..18);
        let large = height(36..42);
        assert!((large / small - 10.0).abs() < 0.01, "{small} {large}");
    }

    #[test]
    fn hack_text_draws_the_vertices_it_always_did() {
        // HUD lines like the samples': scores, timers, prompts, every alignment, odd sizes.
        let lines: [(f32, f32, f32, TextAlign, &str); 8] = [
            (28.0, 20.0, 36.0, TextAlign::Left, "SCORE 01200"),
            (640.0, 380.0, 30.0, TextAlign::Center, "Final score 4350"),
            (
                640.0,
                430.0,
                26.0,
                TextAlign::Center,
                "Press R to play again",
            ),
            (1260.0, 16.0, 18.0, TextAlign::Right, "FPS 59.9 | 16.70 ms"),
            (
                20.0,
                690.0,
                15.0,
                TextAlign::Left,
                "Lives: 3   Wave 7/12   [E] Interact",
            ),
            (
                300.5,
                211.25,
                21.7,
                TextAlign::Left,
                "Mixed Case, punctuation!? (0-9) #&*@",
            ),
            (640.0, 100.0, 48.0, TextAlign::Center, "PAUSED"),
            (900.0, 600.0, 12.0, TextAlign::Right, "v0.1.0 ~ ackee"),
        ];
        for size in [(1280, 720), (1920, 1080), (2560, 1440), (853, 480)] {
            let mut canvas = UiCanvas::default();
            for &(x, y, text_size, align, text) in &lines {
                canvas.text([x, y], text_size, [1.0; 4], align, text);
            }
            let fonts = UiFonts::default();
            let mut atlas = GlyphAtlas::default();
            let mesh = UiBuilder {
                fonts: &fonts,
                atlas: &mut atlas,
                size,
            }
            .build(&canvas, |_| true);
            let old = old_text_vertices(&lines, size);
            let bits = |vertices: &[UiVertex]| -> Vec<u32> {
                bytemuck::cast_slice::<UiVertex, u32>(vertices).to_vec()
            };
            assert_eq!(bits(&mesh.vertices), bits(&old), "at {size:?}");
            assert_eq!(atlas.pages.len(), 1);
        }
    }

    #[test]
    fn a_cut_quad_keeps_its_texture_where_it_was() {
        let (rect, uv) = clip_quad(
            [0.0, 0.0, 100.0, 100.0],
            [0.0, 0.0, 1.0, 1.0],
            [50.0, 25.0, 200.0, 200.0],
        )
        .unwrap();
        assert_eq!(rect, [50.0, 25.0, 100.0, 100.0]);
        assert_eq!(uv, [0.5, 0.25, 1.0, 1.0]);
        assert!(clip_quad([0.0; 4], [0.0; 4], [1.0, 1.0, 2.0, 2.0]).is_none());
    }

    #[test]
    fn ten_thousand_glyphs_at_six_sizes_draw_correctly_in_one_frame() {
        let fonts = UiFonts::default();
        let mut atlas = GlyphAtlas::default();
        let hack = &fonts.face(0).unwrap().font;
        // Every character Hack has (about 1,400), twice at each of six sizes, in one frame: far
        // more than a page holds.
        let characters: Vec<char> = (0x21u32..0x10000)
            .filter_map(char::from_u32)
            .filter(|&c| hack.lookup_glyph_index(c) != 0)
            .collect();
        let sizes = [12.0, 18.0, 24.0, 36.0, 48.0, 72.0];
        let mut canvas = UiCanvas::default();
        let mut drawn = 0;
        for size in sizes {
            for y in [0.0, 400.0] {
                for chunk in characters.chunks(64) {
                    let text: String = chunk.iter().collect();
                    drawn += chunk.len();
                    canvas.text([0.0, y], size, [1.0; 4], TextAlign::Left, text);
                }
            }
        }
        assert!(drawn >= 10_000, "{drawn} glyphs");
        let mesh = build(&canvas, &fonts, &mut atlas);
        assert!(atlas.pages.len() > 1, "the atlas grew by pages");
        // Every glyph's texels are still its own after the whole frame: nothing was cleared
        // or packed over.
        let mut checked = 0;
        for size in sizes {
            let px = size as u32;
            for &c in &characters {
                let Some(Some(glyph)) = atlas.glyphs.get(&(0, GlyphKey::Character(c), px)).copied()
                else {
                    continue;
                };
                if glyph.width == 0.0 {
                    continue;
                }
                let (_, coverage) = hack.rasterize(c, px as f32);
                let page = &atlas.pages[glyph.page as usize];
                let x0 = (glyph.uv[0] * ATLAS_SIZE as f32).round() as usize;
                let y0 = (glyph.uv[1] * ATLAS_SIZE as f32).round() as usize;
                let w = glyph.width as usize;
                for row in 0..glyph.height as usize {
                    let start = (y0 + row) * ATLAS_SIZE as usize + x0;
                    assert_eq!(
                        &page.pixels[start..start + w],
                        &coverage[row * w..row * w + w],
                        "{c:?} at {px}px, row {row}"
                    );
                }
                checked += 1;
            }
        }
        assert!(checked >= 6 * 1_000, "{checked} glyphs checked");
        // And every quad samples a page that exists.
        for (texture, _) in &mesh.batches {
            let UiTexture::Atlas(page) = texture else {
                panic!("no images here")
            };
            assert!((*page as usize) < atlas.pages.len());
        }
    }

    #[test]
    fn a_cjk_string_draws_through_a_fallback_font() {
        let mut fonts = UiFonts::default();
        let cjk = fonts.add(
            "fonts/NotoSansSC.otf",
            Face::from_bytes(
                "fonts/NotoSansSC.otf",
                include_bytes!("../tests/fonts/NotoSansSC-subset.otf"),
            )
            .unwrap(),
        );
        let mut canvas = UiCanvas::default();
        canvas.text([0.0, 0.0], 32.0, [1.0; 4], TextAlign::Left, "你好");
        // Without the fallback, Hack is asked for both.
        let mut atlas = GlyphAtlas::default();
        let alone = build(&canvas, &fonts, &mut atlas);
        assert!(atlas.glyphs.keys().all(|(face, ..)| *face == 0));
        fonts.set_fallback_ids(&[cjk]);
        let mut atlas = GlyphAtlas::default();
        let with = build(&canvas, &fonts, &mut atlas);
        assert_eq!(with.vertices.len(), 12, "two glyphs, both drawn");
        let drawn_by_fallback = atlas
            .glyphs
            .iter()
            .filter(|((face, ..), glyph)| *face == cjk && glyph.is_some_and(|g| g.width > 0.0))
            .count();
        assert_eq!(drawn_by_fallback, 2);
        assert_ne!(alone, with);
    }
    /// Twice the signed area of the mesh's triangles, in pixels (clockwise on screen is
    /// positive, as the fans are wound).
    fn area(mesh: &UiMesh) -> f32 {
        mesh.vertices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let [a, b, c] = [pixels(&t[0]), pixels(&t[1]), pixels(&t[2])];
                ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() * 0.5
            })
            .sum()
    }

    #[test]
    fn a_rounded_rectangle_covers_its_area_less_its_corners() {
        let fonts = UiFonts::default();
        let mut atlas = GlyphAtlas::default();
        let mut canvas = UiCanvas::default();
        // 200 x 100 UI units with 20-unit corners: 200 * 100 - (4 - pi) * 20^2.
        canvas.rounded_rect([100.0, 100.0, 200.0, 100.0], 20.0, [1.0; 4]);
        let mesh = build(&canvas, &fonts, &mut atlas);
        let expected = 200.0 * 100.0 - (4.0 - std::f32::consts::PI) * 400.0;
        assert!(
            (area(&mesh) - expected).abs() / expected < 0.005,
            "{} against {expected}",
            area(&mesh)
        );
        // A radius larger than the shape makes a capsule, not a mess.
        let mut canvas = UiCanvas::default();
        canvas.rounded_rect([0.0, 0.0, 100.0, 40.0], 500.0, [1.0; 4]);
        let mesh = build(&canvas, &fonts, &mut atlas);
        let capsule = 60.0 * 40.0 + std::f32::consts::PI * 400.0;
        assert!((area(&mesh) - capsule).abs() / capsule < 0.01);
    }

    #[test]
    fn a_border_is_a_ring_inside_its_rectangle() {
        let fonts = UiFonts::default();
        let mut atlas = GlyphAtlas::default();
        let mut canvas = UiCanvas::default();
        canvas.border([100.0, 100.0, 200.0, 100.0], 4.0, 0.0, [1.0; 4]);
        let mesh = build(&canvas, &fonts, &mut atlas);
        let expected = 200.0 * 100.0 - 192.0 * 92.0;
        assert!((area(&mesh) - expected).abs() < 1.0, "{}", area(&mesh));
        for v in &mesh.vertices {
            let [x, y] = pixels(v);
            assert!((99.99..=300.01).contains(&x) && (99.99..=200.01).contains(&y));
        }
    }

    #[test]
    fn gradients_reach_their_colours_at_the_ends() {
        let fonts = UiFonts::default();
        let mut atlas = GlyphAtlas::default();
        let mut canvas = UiCanvas::default();
        let (red, blue) = ([1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]);
        canvas.linear_gradient([0.0, 0.0, 100.0, 50.0], 0.0, red, blue);
        let mesh = build(&canvas, &fonts, &mut atlas);
        for v in &mesh.vertices {
            let [x, _] = pixels(v);
            let t = x / 100.0;
            assert!(
                (v.color[0] - (1.0 - t)).abs() < 1e-4 && (v.color[2] - t).abs() < 1e-4,
                "{v:?}"
            );
        }
        let mut canvas = UiCanvas::default();
        canvas.radial_gradient([0.0, 0.0, 100.0, 100.0], red, blue);
        let mesh = build(&canvas, &fonts, &mut atlas);
        for v in &mesh.vertices {
            let [x, y] = pixels(v);
            let at_centre = (x - 50.0).abs() < 1e-3 && (y - 50.0).abs() < 1e-3;
            assert_eq!(v.color, if at_centre { red } else { blue });
        }
        let disc = std::f32::consts::PI * 2500.0;
        assert!((area(&mesh) - disc).abs() / disc < 0.02);
    }

    #[test]
    fn a_nine_slice_keeps_its_corners_as_it_stretches() {
        let quads = nine_slice([0.0, 0.0, 300.0, 60.0], [0.25; 4], [16.0; 4]);
        assert_eq!(quads.len(), 9);
        assert_eq!(
            quads[0],
            ([0.0, 0.0, 16.0, 16.0], [0.0, 0.0, 0.25, 0.25]),
            "a corner"
        );
        assert_eq!(
            quads[4].0,
            [16.0, 16.0, 284.0, 44.0],
            "the middle stretches"
        );
        assert_eq!(quads[8].1, [0.75, 0.75, 1.0, 1.0]);
        // Borders wider than the rectangle shrink to meet.
        let thin = nine_slice([0.0, 0.0, 20.0, 60.0], [0.25; 4], [16.0; 4]);
        assert_eq!(thin.len(), 6, "no middle column");
        assert_eq!(thin[0].0, [0.0, 0.0, 10.0, 16.0]);
    }

    #[test]
    fn a_turned_quad_and_a_clip_cut_cleanly() {
        let fonts = UiFonts::default();
        let mut atlas = GlyphAtlas::default();
        let mut canvas = UiCanvas::default();
        canvas.quad(
            [200.0, 200.0],
            [100.0, 100.0],
            std::f32::consts::FRAC_PI_4,
            [1.0; 4],
            None,
        );
        let mesh = build(&canvas, &fonts, &mut atlas);
        assert!(
            (area(&mesh) - 10_000.0).abs() < 1.0,
            "turning keeps the area"
        );
        let reach = mesh
            .vertices
            .iter()
            .map(|v| (pixels(v)[0] - 200.0).abs())
            .fold(0.0f32, f32::max);
        assert!(
            (reach - 50.0 * std::f32::consts::SQRT_2).abs() < 0.01,
            "a corner points out: {reach}"
        );
        // Every new draw is cut by a clip rectangle, colours and texture coordinates following.
        let mut canvas = UiCanvas::default();
        canvas.set_clip(Some([0.0, 0.0, 200.0, 200.0]));
        canvas.quad(
            [200.0, 200.0],
            [100.0, 100.0],
            0.0,
            [1.0; 4],
            Some(("i.png".into(), [0.0, 0.0, 1.0, 1.0])),
        );
        canvas.rounded_rect([150.0, 150.0, 100.0, 100.0], 10.0, [1.0; 4]);
        canvas.linear_gradient([150.0, 0.0, 100.0, 10.0], 0.0, [0.0; 4], [1.0; 4]);
        let mesh = build(&canvas, &fonts, &mut atlas);
        for v in &mesh.vertices {
            let [x, y] = pixels(v);
            assert!(x <= 200.01 && y <= 200.01, "outside the clip: {x}, {y}");
        }
        assert!(
            (area(&mesh)
                - (2500.0 + (2500.0 - (1.0 - std::f32::consts::FRAC_PI_4) * 100.0) + 500.0))
                .abs()
                < 2.0,
            "{}",
            area(&mesh)
        );
        let image = mesh
            .vertices
            .iter()
            .take(6)
            .map(|v| v.uv[0])
            .fold(0.0f32, f32::max);
        assert!(
            (image - 0.5).abs() < 1e-4,
            "the image's right half is cut away"
        );
        // A gradient cut half way ends half way between its colours.
        let cut = mesh
            .vertices
            .iter()
            .rev()
            .take(6)
            .map(|v| v.color[0])
            .fold(0.0f32, f32::max);
        assert!((cut - 0.5).abs() < 1e-4);
    }

    #[test]
    fn triangles_cover_their_area_are_cut_by_a_clip_and_carry_their_colours() {
        let fonts = UiFonts::default();
        let mut atlas = GlyphAtlas::default();
        let (red, green, blue) = (
            [1.0, 0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0, 1.0],
            [0.0, 0.0, 1.0, 1.0],
        );
        // Two triangles, one wound each way: 100 x 100 / 2 and 50 x 40 / 2.
        let mut canvas = UiCanvas::default();
        canvas.triangles(
            &[
                [100.0, 100.0],
                [200.0, 100.0],
                [100.0, 200.0],
                [300.0, 300.0],
                [300.0, 340.0],
                [350.0, 300.0],
            ],
            &[red, green, blue, blue, blue, blue],
        );
        let mesh = build(&canvas, &fonts, &mut atlas);
        assert_eq!(mesh.vertices.len(), 6);
        assert!(
            (area(&mesh) - (5000.0 + 1000.0)).abs() < 0.5,
            "{}",
            area(&mesh)
        );
        assert_eq!(mesh.batches, vec![(UiTexture::Atlas(0), 0..6)], "one batch");
        // Each colour reaches its own vertex.
        let near = |v: &UiVertex, [x, y]: [f32; 2]| {
            let [px, py] = pixels(v);
            (px - x).abs() < 1e-3 && (py - y).abs() < 1e-3
        };
        assert!(near(&mesh.vertices[0], [100.0, 100.0]));
        assert_eq!(mesh.vertices[0].color, red);
        assert!(near(&mesh.vertices[1], [200.0, 100.0]));
        assert_eq!(mesh.vertices[1].color, green);
        assert_eq!(mesh.vertices[2].color, blue);
        // A clip down the middle of the first keeps its left part, the colours following the
        // cut: the right edge's points are half red and half green, or half green and blue.
        let mut canvas = UiCanvas::default();
        canvas.set_clip(Some([0.0, 0.0, 150.0, 720.0]));
        canvas.triangles(
            &[[100.0, 100.0], [200.0, 100.0], [100.0, 200.0]],
            &[red, green, blue],
        );
        let mesh = build(&canvas, &fonts, &mut atlas);
        let expected = 5000.0 - 50.0 * 50.0 / 2.0;
        assert!((area(&mesh) - expected).abs() < 0.5, "{}", area(&mesh));
        for v in &mesh.vertices {
            let [x, _] = pixels(v);
            assert!(x <= 150.01, "outside the clip: {x}");
            if (x - 150.0).abs() < 1e-3 {
                let mixed = [[0.5, 0.5, 0.0, 1.0], [0.0, 0.5, 0.5, 1.0]];
                assert!(
                    mixed
                        .iter()
                        .any(|m| m.iter().zip(&v.color).all(|(a, b)| (a - b).abs() < 1e-4)),
                    "{:?}",
                    v.color
                );
            }
        }
        // The UI scale scales them as it does every draw.
        let mut canvas = UiCanvas {
            ui_scale: 2.0,
            ..Default::default()
        };
        canvas.triangles(&[[10.0, 10.0], [60.0, 10.0], [10.0, 60.0]], &[red; 3]);
        let mesh = build(&canvas, &fonts, &mut atlas);
        assert!(near(&mesh.vertices[1], [120.0, 20.0]));
        assert!((area(&mesh) - 5000.0).abs() < 0.5);
    }

    #[test]
    fn rich_text_without_markup_is_plain_text_and_spans_keep_their_style() {
        let fonts = UiFonts::default();
        let mut atlas = GlyphAtlas::default();
        let mut plain = UiCanvas::default();
        plain.text_box(
            [100.0, 100.0],
            24.0,
            [1.0; 4],
            TextAlign::Center,
            0,
            0.0,
            "Press start",
        );
        let mut rich = UiCanvas::default();
        rich.rich_text(
            [100.0, 100.0],
            24.0,
            [1.0; 4],
            TextAlign::Center,
            0,
            0,
            "Press start",
        );
        assert_eq!(
            build(&plain, &fonts, &mut atlas).vertices,
            build(&rich, &fonts, &mut atlas).vertices
        );

        let mut canvas = UiCanvas::default();
        canvas.rich_text(
            [0.0, 0.0],
            24.0,
            [1.0; 4],
            TextAlign::Left,
            0,
            0,
            "a[color=#ff0000]b[/color]c[img=ui/coin.png]",
        );
        let mesh = UiBuilder {
            fonts: &fonts,
            atlas: &mut atlas,
            size: (1280, 720),
        }
        .build(&canvas, |p| p == "ui/coin.png");
        let red = mesh
            .vertices
            .iter()
            .filter(|v| v.color == [1.0, 0.0, 0.0, 1.0])
            .count();
        assert_eq!(red, 6, "one red glyph");
        assert!(
            mesh.batches
                .iter()
                .any(|(t, _)| *t == UiTexture::Image("ui/coin.png".into()))
        );
        // Spans follow each other left to right.
        let xs: Vec<f32> = mesh
            .vertices
            .as_chunks::<6>()
            .0
            .iter()
            .map(|q| pixels(&q[0])[0])
            .collect();
        assert!(xs.windows(2).all(|w| w[1] > w[0]), "{xs:?}");
        // An icon whose image the game doesn't have is drawn as its label.
        let mut canvas = UiCanvas::default();
        canvas.rich_text(
            [0.0, 0.0],
            24.0,
            [1.0; 4],
            TextAlign::Left,
            0,
            0,
            "[img=ui/glyphs/Space.png|Space]",
        );
        let mesh = UiBuilder {
            fonts: &fonts,
            atlas: &mut atlas,
            size: (1280, 720),
        }
        .build(&canvas, |_| false);
        assert_eq!(mesh.vertices.len(), 6 * "[Space]".len());
    }

    #[test]
    fn distance_field_text_on_a_world_canvas_keeps_its_field() {
        use ackee_core::math::Mat4;
        let fonts = UiFonts::default();
        let mut atlas = GlyphAtlas::default();
        let view_proj = {
            #[allow(deprecated)]
            let p = Mat4::orthographic_rh(-4.0, 4.0, -2.25, 2.25, -10.0, 10.0);
            p
        };
        let to_clip = view_proj * ackee_scene::ui::canvas_to_local([4.0, 2.0], [400.0, 200.0]);
        let mut canvas = UiCanvas::default();
        canvas.world.push(ackee_scene::ui::WorldDraw {
            to_clip: to_clip.to_cols_array_2d(),
            units: [400.0, 200.0],
            depth_test: true,
            commands: vec![UiCommand::StyledText {
                position: [20.0, 20.0],
                size: 120.0,
                color: [1.0; 4],
                align: TextAlign::Left,
                font: 0,
                max_width: 0.0,
                text: "Hi".into(),
                style: TextStyle {
                    distance_field: true,
                    ..Default::default()
                },
            }],
        });
        let mesh = build(&canvas, &fonts, &mut atlas);
        // A nameplate's text: field quads, placed in the world and depth tested, read with
        // the field's range.
        assert_eq!(mesh.vertices.len(), 2 * 6);
        assert!(
            mesh.batches
                .iter()
                .all(|(texture, _)| matches!(texture, UiTexture::Field(_)))
        );
        for v in &mesh.vertices {
            assert_eq!(v.field[0], crate::msdf::FIELD_RANGE);
            assert_eq!(v.depth[1], 1.0, "depth tested");
            let [x, y] = pixels(v);
            assert!(
                (320.0..=960.0).contains(&x) && (200.0..=520.0).contains(&y),
                "{x} {y}"
            );
        }
    }

    #[test]
    fn a_world_canvas_lands_where_its_quad_is_on_screen() {
        use ackee_core::math::{Mat4, Vec3};
        let fonts = UiFonts::default();
        let mut atlas = GlyphAtlas::default();
        // A 4 x 2 world-unit canvas of 400 x 200 units, at the origin, seen by an
        // orthographic camera showing -4..4 across and -2.25..2.25 up.
        let view_proj = {
            #[allow(deprecated)]
            let p = Mat4::orthographic_rh(-4.0, 4.0, -2.25, 2.25, -10.0, 10.0);
            p
        };
        let to_clip = view_proj * ackee_scene::ui::canvas_to_local([4.0, 2.0], [400.0, 200.0]);
        let mut canvas = UiCanvas::default();
        canvas.world.push(ackee_scene::ui::WorldDraw {
            to_clip: to_clip.to_cols_array_2d(),
            units: [400.0, 200.0],
            depth_test: false,
            commands: vec![UiCommand::Rect {
                rect: [0.0, 0.0, 400.0, 200.0],
                color: [1.0; 4],
            }],
        });
        canvas.rect([0.0, 0.0, 10.0, 10.0], [0.5; 4]);
        let mesh = build(&canvas, &fonts, &mut atlas);
        // The canvas fills half the screen's width and 2 / 4.5 of its height, centred.
        let xs: Vec<f32> = mesh.vertices[..6].iter().map(|v| pixels(v)[0]).collect();
        let ys: Vec<f32> = mesh.vertices[..6].iter().map(|v| pixels(v)[1]).collect();
        let (min_x, max_x) = (
            xs.iter().cloned().fold(f32::MAX, f32::min),
            xs.iter().cloned().fold(f32::MIN, f32::max),
        );
        let (min_y, max_y) = (
            ys.iter().cloned().fold(f32::MAX, f32::min),
            ys.iter().cloned().fold(f32::MIN, f32::max),
        );
        assert!(
            (min_x - 320.0).abs() < 0.01 && (max_x - 960.0).abs() < 0.01,
            "{min_x}..{max_x}"
        );
        assert!(
            (min_y - 200.0).abs() < 0.01 && (max_y - 520.0).abs() < 0.01,
            "{min_y}..{max_y}"
        );
        // The screen's own UI comes after, on top.
        assert_eq!(mesh.vertices.len(), 12);
        assert_eq!(mesh.vertices[6].color, [0.5; 4]);
        // A canvas behind a perspective camera is not drawn at all.
        #[allow(deprecated)]
        let behind = Mat4::perspective_rh(1.0, 16.0 / 9.0, 0.1, 100.0)
            * Mat4::from_translation(Vec3::new(0.0, 0.0, 5.0))
            * ackee_scene::ui::canvas_to_local([4.0, 2.0], [400.0, 200.0]);
        let mut canvas = UiCanvas::default();
        canvas.world.push(ackee_scene::ui::WorldDraw {
            to_clip: behind.to_cols_array_2d(),
            units: [400.0, 200.0],
            depth_test: false,
            commands: vec![UiCommand::Rect {
                rect: [0.0, 0.0, 400.0, 200.0],
                color: [1.0; 4],
            }],
        });
        assert!(build(&canvas, &fonts, &mut atlas).vertices.is_empty());
    }
}
