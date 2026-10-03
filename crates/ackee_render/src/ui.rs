//! In-game UI rendering: rectangles, text and images from the [`UiCanvas`], drawn over
//! the final image. Text is laid out by [`crate::text`] in the fonts of the world's
//! [`UiFonts`](crate::text::UiFonts) (Hack by default, see `fonts/Hack-LICENSE.txt`) and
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

use std::borrow::Cow;
use std::collections::HashMap;

use ackee_core::Handle;
use ackee_scene::ui::{TextAlign, UI_HEIGHT, UiCanvas, UiCommand};
use bytemuck::{Pod, Zeroable};

use crate::renderer::GpuTexture;
use crate::text::{Placed, UiFonts, kern, layout};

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

/// The glyph atlas: pages of rasterized glyphs, by face, character and pixel size.
#[derive(Debug, Clone)]
pub struct GlyphAtlas {
    pub pages: Vec<AtlasPage>,
    glyphs: HashMap<(u32, char, u32), Option<Glyph>>,
}

impl Default for GlyphAtlas {
    fn default() -> Self {
        Self {
            pages: vec![AtlasPage::new(true)],
            glyphs: HashMap::new(),
        }
    }
}

impl GlyphAtlas {
    /// Starts again from one page if the atlas has grown past [`MAX_PAGES`]. Called between
    /// frames, never during one.
    pub fn trim(&mut self) {
        if self.pages.len() > MAX_PAGES {
            *self = Self::default();
        }
    }

    /// The glyph for `character` in face `face` at `px` pixels, rasterized into the atlas the
    /// first time it is asked for.
    pub fn glyph(&mut self, fonts: &UiFonts, face: u32, character: char, px: u32) -> Option<Glyph> {
        if let Some(glyph) = self.glyphs.get(&(face, character, px)) {
            return *glyph;
        }
        let font = &fonts.face(face)?.font;
        let (metrics, coverage) = font.rasterize(character, px as f32);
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
                self.glyphs.insert((face, character, px), None);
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
        self.glyphs.insert((face, character, px), Some(glyph));
        Some(glyph)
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
        let (width, height) = self.size;
        let scale = height as f32 / UI_HEIGHT;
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
                ),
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
    /// neighbours from the same face.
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
    ) {
        let scale = target.1 / UI_HEIGHT;
        let px = (size * scale).round().max(1.0) as u32;
        let lines = layout(self.fonts, font, size, text, max_width);
        let chain = self.fonts.chain(font);
        let line_metrics = self.fonts.face(chain[0]).and_then(|face| {
            face.font
                .horizontal_line_metrics(px as f32)
                .map(|metrics| metrics.ascent)
        });
        let ascent = line_metrics.unwrap_or(px as f32 * 0.8);
        for (index, line) in lines.iter().enumerate() {
            let glyphs: Vec<(Placed, Option<Glyph>)> = line
                .glyphs
                .iter()
                .map(|placed| {
                    (
                        *placed,
                        self.atlas
                            .glyph(self.fonts, placed.face, placed.character, px),
                    )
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
            let left = position[0] * scale
                - match align {
                    TextAlign::Left => 0.0,
                    TextAlign::Center => text_width * 0.5,
                    TextAlign::Right => text_width,
                };
            let top = (position[1] + size * index as f32) * scale;
            let baseline = (top + ascent).round();
            let mut pen = left.round();
            for (i, (_, glyph)) in glyphs.into_iter().enumerate() {
                if has_kerning {
                    pen += kerning[i];
                }
                let Some(glyph) = glyph else { continue };
                if glyph.width > 0.0 {
                    let x0 = pen + glyph.xmin;
                    let y1 = baseline - glyph.ymin;
                    push_quad(
                        mesh,
                        target,
                        clip,
                        UiTexture::Atlas(glyph.page),
                        [x0, y1 - glyph.height, x0 + glyph.width, y1],
                        glyph.uv,
                        color,
                    );
                }
                pen += glyph.advance;
            }
        }
    }
}

/// Adds a quad over `rect` (pixels) sampling `uv`, cut to `clip`, to the batch for `texture`.
fn push_quad(
    mesh: &mut UiMesh,
    (w, h): (f32, f32),
    clip: Option<Bounds>,
    texture: UiTexture,
    rect: Bounds,
    uv: [f32; 4],
    color: [f32; 4],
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
        });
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
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    atlas: GlyphAtlas,
    pages: Vec<GpuPage>,
    vertex_buffer: wgpu::Buffer,
    vertex_capacity: usize,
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
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee ui layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee ui pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_ui"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<UiVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4],
                })],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_ui"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: output_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee ui sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let vertex_capacity = 1024;
        Self {
            vertex_buffer: vertex_buffer(device, vertex_capacity),
            vertex_capacity,
            pipeline,
            layout,
            sampler,
            atlas: GlyphAtlas::default(),
            pages: Vec::new(),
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
    }

    /// Builds this frame's vertices for a target of `width` x `height` pixels and draws them.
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
    ) {
        if canvas.commands.is_empty() {
            return;
        }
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
                UiTexture::Atlas(_) => None,
            })
            .filter_map(|path| {
                let view = textures.get(path)?;
                Some((
                    path.to_owned(),
                    bind_texture(device, &self.layout, view, &self.sampler),
                ))
            })
            .collect();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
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
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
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
            };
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
                        });
                    }
                }
                pen += glyph.advance;
            }
        }
        vertices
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
                let Some(Some(glyph)) = atlas.glyphs.get(&(0, c, px)).copied() else {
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
}
