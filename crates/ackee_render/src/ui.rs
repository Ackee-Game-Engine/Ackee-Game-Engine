//! In-game UI rendering: rectangles, text and images from the [`UiCanvas`], drawn over
//! the final image. Text uses the bundled Hack font (see `fonts/Hack-LICENSE.txt`),
//! rasterized on demand into a glyph atlas at the exact pixel size it is drawn.

use std::borrow::Cow;
use std::collections::HashMap;

use ackee_core::Handle;
use ackee_scene::ui::{TextAlign, UI_HEIGHT, UiCanvas, UiCommand};
use bytemuck::{Pod, Zeroable};

use crate::renderer::GpuTexture;

const FONT: &[u8] = include_bytes!("../fonts/Hack-Regular.ttf");
const ATLAS_SIZE: u32 = 1024;
const ATLAS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct UiVertex {
    position: [f32; 2],
    uv: [f32; 2],
    color: [f32; 4],
}

#[derive(Debug, Clone, Copy)]
struct Glyph {
    /// Atlas UV rectangle: min u, min v, max u, max v.
    uv: [f32; 4],
    width: f32,
    height: f32,
    xmin: f32,
    ymin: f32,
    advance: f32,
}

/// Uploaded textures for [`UiCommand::Image`] paths. The engine fills this resource before
/// rendering; images whose path is missing are skipped.
#[derive(Debug, Clone, Default)]
pub struct UiTextures(pub HashMap<String, Handle<GpuTexture>>);

pub(crate) struct UiRenderer {
    font: fontdue::Font,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    atlas: Vec<u8>,
    atlas_texture: wgpu::Texture,
    atlas_bind_group: wgpu::BindGroup,
    atlas_dirty: bool,
    glyphs: HashMap<(char, u32), Option<Glyph>>,
    cursor: (u32, u32),
    row_height: u32,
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
        let font = fontdue::Font::from_bytes(FONT, fontdue::FontSettings::default())
            .expect("the bundled font is valid");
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
        let atlas_texture = device.create_texture(&wgpu::TextureDescriptor {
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
        let atlas_bind_group = bind_texture(
            device,
            &layout,
            &atlas_texture.create_view(&Default::default()),
            &sampler,
        );
        let mut atlas = vec![0u8; (ATLAS_SIZE * ATLAS_SIZE) as usize];
        // A solid 4x4 block at the origin for rectangles (sampled at its center).
        for y in 0..4 {
            for x in 0..4 {
                atlas[(y * ATLAS_SIZE + x) as usize] = 255;
            }
        }
        let vertex_capacity = 1024;
        Self {
            vertex_buffer: vertex_buffer(device, vertex_capacity),
            vertex_capacity,
            font,
            pipeline,
            layout,
            sampler,
            atlas,
            atlas_texture,
            atlas_bind_group,
            atlas_dirty: true,
            glyphs: HashMap::new(),
            cursor: (6, 0),
            row_height: 4,
        }
    }

    fn glyph(&mut self, character: char, px: u32) -> Option<Glyph> {
        if let Some(glyph) = self.glyphs.get(&(character, px)) {
            return *glyph;
        }
        let (metrics, coverage) = self.font.rasterize(character, px as f32);
        let (w, h) = (metrics.width as u32, metrics.height as u32);
        let mut glyph = Glyph {
            uv: [0.0; 4],
            width: w as f32,
            height: h as f32,
            xmin: metrics.xmin as f32,
            ymin: metrics.ymin as f32,
            advance: metrics.advance_width,
        };
        if w > 0 && h > 0 {
            // Shelf packing with a pixel of padding; when full, start over (glyphs are
            // re-rasterized as needed).
            if self.cursor.0 + w + 1 > ATLAS_SIZE {
                self.cursor = (0, self.cursor.1 + self.row_height + 1);
                self.row_height = 0;
            }
            if self.cursor.1 + h + 1 > ATLAS_SIZE || w + 1 > ATLAS_SIZE {
                self.glyphs.clear();
                self.atlas[(4 * ATLAS_SIZE) as usize..].fill(0);
                self.cursor = (0, 5);
                self.row_height = 0;
                if h + 6 > ATLAS_SIZE || w + 1 > ATLAS_SIZE {
                    self.glyphs.insert((character, px), None);
                    return None;
                }
            }
            let (x0, y0) = self.cursor;
            for row in 0..h {
                let start = ((y0 + row) * ATLAS_SIZE + x0) as usize;
                let src = (row * w) as usize;
                self.atlas[start..start + w as usize]
                    .copy_from_slice(&coverage[src..src + w as usize]);
            }
            let size = ATLAS_SIZE as f32;
            glyph.uv = [
                x0 as f32 / size,
                y0 as f32 / size,
                (x0 + w) as f32 / size,
                (y0 + h) as f32 / size,
            ];
            self.cursor.0 += w + 1;
            self.row_height = self.row_height.max(h);
            self.atlas_dirty = true;
        }
        self.glyphs.insert((character, px), Some(glyph));
        Some(glyph)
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
        textures: &HashMap<String, wgpu::TextureView>,
        (width, height): (u32, u32),
    ) {
        if canvas.commands.is_empty() {
            return;
        }
        let scale = height as f32 / UI_HEIGHT;
        let (w, h) = (width as f32, height as f32);
        // Pixels (y down) to clip space.
        let clip = |x: f32, y: f32| [x / w * 2.0 - 1.0, 1.0 - y / h * 2.0];
        let mut vertices: Vec<UiVertex> = Vec::new();
        let mut batches: Vec<(Option<String>, std::ops::Range<u32>)> = Vec::new();
        let quad = |vertices: &mut Vec<UiVertex>, rect: [f32; 4], uv: [f32; 4], color: [f32; 4]| {
            let [x0, y0, x1, y1] = rect;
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
                    color,
                });
            }
        };
        let push_batch = |batches: &mut Vec<(Option<String>, std::ops::Range<u32>)>,
                          texture: Option<&str>,
                          start: u32,
                          end: u32| {
            if start == end {
                return;
            }
            match batches.last_mut() {
                Some((last, range)) if last.as_deref() == texture && range.end == start => {
                    range.end = end
                }
                _ => batches.push((texture.map(str::to_owned), start..end)),
            }
        };
        let solid = [2.0 / ATLAS_SIZE as f32; 4];

        for command in &canvas.commands {
            let start = vertices.len() as u32;
            match command {
                UiCommand::Rect { rect, color } => {
                    let [x, y, rw, rh] = rect.map(|v| v * scale);
                    quad(&mut vertices, [x, y, x + rw, y + rh], solid, *color);
                    push_batch(&mut batches, None, start, vertices.len() as u32);
                }
                UiCommand::Image { rect, color, path } => {
                    if !textures.contains_key(path) {
                        continue;
                    }
                    let [x, y, rw, rh] = rect.map(|v| v * scale);
                    quad(
                        &mut vertices,
                        [x, y, x + rw, y + rh],
                        [0.0, 0.0, 1.0, 1.0],
                        *color,
                    );
                    push_batch(&mut batches, Some(path), start, vertices.len() as u32);
                }
                UiCommand::Text {
                    position,
                    size,
                    color,
                    align,
                    text,
                } => {
                    let px = (size * scale).round().max(1.0) as u32;
                    let line = self.font.horizontal_line_metrics(px as f32);
                    let ascent = line.map_or(px as f32 * 0.8, |m| m.ascent);
                    let glyphs: Vec<Option<Glyph>> =
                        text.chars().map(|c| self.glyph(c, px)).collect();
                    let text_width: f32 = glyphs.iter().flatten().map(|g| g.advance).sum();
                    let left = position[0] * scale
                        - match align {
                            TextAlign::Left => 0.0,
                            TextAlign::Center => text_width * 0.5,
                            TextAlign::Right => text_width,
                        };
                    let baseline = (position[1] * scale + ascent).round();
                    let mut pen = left.round();
                    for glyph in glyphs.into_iter().flatten() {
                        if glyph.width > 0.0 {
                            let x0 = pen + glyph.xmin;
                            let y1 = baseline - glyph.ymin;
                            quad(
                                &mut vertices,
                                [x0, y1 - glyph.height, x0 + glyph.width, y1],
                                glyph.uv,
                                *color,
                            );
                        }
                        pen += glyph.advance;
                    }
                    push_batch(&mut batches, None, start, vertices.len() as u32);
                }
            }
        }
        if vertices.is_empty() {
            return;
        }

        if self.atlas_dirty {
            let rgba: Vec<u8> = self
                .atlas
                .iter()
                .flat_map(|&a| [255, 255, 255, a])
                .collect();
            queue.write_texture(
                self.atlas_texture.as_image_copy(),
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
            self.atlas_dirty = false;
        }
        if vertices.len() > self.vertex_capacity {
            self.vertex_capacity = vertices.len().next_power_of_two();
            self.vertex_buffer = vertex_buffer(device, self.vertex_capacity);
        }
        queue.write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(&vertices));

        let image_groups: HashMap<String, wgpu::BindGroup> = batches
            .iter()
            .filter_map(|(path, _)| path.as_deref())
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
        for (path, range) in batches {
            let group = match &path {
                Some(path) => match image_groups.get(path.as_str()) {
                    Some(group) => group,
                    None => continue,
                },
                None => &self.atlas_bind_group,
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
