//! Data overlays: a grid of values that tints the world by where it is, for a game's maps of
//! anything it counts ([ADR 0162](../../../docs/adr/0162-large-editable-worlds.md)).
//!
//! One pass over the frame finds where each pixel's surface is from the pre-pass's depth, the
//! cell of the grid over it, and the colour of that cell's value, and lays it over the lit scene.
//! So ground, buildings and everything else opaque take it alike, in the forward and the deferred
//! pipeline, and no material knows of it. Nothing of it is in the frame graph while no overlay is
//! shown. It is drawn after what blends, so water over the ground takes the ground's colour too.

use std::borrow::Cow;
use std::sync::Arc;

use ackee_core::math::Mat4;
use bytemuck::{Pod, Zeroable};

/// How many colours the scale has in the shader.
const SCALE: usize = 64;

/// A grid of values laid over the world ([`crate::Renderer::set_world_overlay`]).
#[derive(Debug, Clone, PartialEq)]
pub struct WorldOverlay {
    /// Cells along X and Z.
    pub columns: u32,
    pub rows: u32,
    /// The corner with the least X and Z.
    pub origin: [f32; 2],
    /// Metres along a cell's side.
    pub cell: f32,
    /// Values are blended between the middles of cells.
    pub smooth: bool,
    /// The heights it tints between; all of them for `None`.
    pub heights: Option<(f32, f32)>,
    pub opacity: f32,
    /// Where each cell is on the scale, 0 to 1, along X and then Z; negative for one left as it
    /// is.
    pub values: Arc<Vec<f32>>,
    /// The scale, linear RGBA, evenly spaced; at least one.
    pub colors: Vec<[f32; 4]>,
}

impl WorldOverlay {
    /// Whether there is anything of it to draw.
    pub(crate) fn is_sound(&self) -> bool {
        self.opacity > 0.0
            && self.cell > 0.0
            && self.columns > 0
            && self.rows > 0
            && !self.colors.is_empty()
            && self.values.len() == self.columns as usize * self.rows as usize
    }

    /// The scale's colour at `t`, 0 to 1.
    fn color(&self, t: f32) -> [f32; 4] {
        let at = t.clamp(0.0, 1.0) * (self.colors.len() - 1) as f32;
        let i = (at as usize).min(self.colors.len() - 1);
        let (a, b) = (
            self.colors[i],
            self.colors[(i + 1).min(self.colors.len() - 1)],
        );
        std::array::from_fn(|c| a[c] + (b[c] - a[c]) * (at - i as f32))
    }
}

/// The pass's uniform. Must match `OverlayParams` in `world_overlay.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct WorldOverlayUniform {
    inverse_view_projection: [[f32; 4]; 4],
    /// xy: the grid's corner, z: a cell's side, w: the opacity
    grid: [f32; 4],
    /// x: the lowest height tinted, y: the highest, z: 1 when values are blended, w: 1 when the
    /// exposure is metered
    range: [f32; 4],
    /// x: the exposure where it is not metered, yz: the frame's size in pixels
    frame: [f32; 4],
    colors: [[f32; 4]; SCALE],
}

impl WorldOverlayUniform {
    /// `inked` turns a colour into the one that comes out as it once the frame is tonemapped.
    pub(crate) fn new(
        overlay: &WorldOverlay,
        view_proj: Mat4,
        inked: impl Fn([f32; 3]) -> [f32; 3],
        metered: bool,
        exposure: f32,
        size: (u32, u32),
    ) -> Self {
        let (low, high) = overlay.heights.unwrap_or((-1e9, 1e9));
        let flag = |on: bool| f32::from(u8::from(on));
        Self {
            inverse_view_projection: view_proj.inverse().to_cols_array_2d(),
            grid: [
                overlay.origin[0],
                overlay.origin[1],
                overlay.cell,
                overlay.opacity.clamp(0.0, 1.0),
            ],
            range: [low, high, flag(overlay.smooth), flag(metered)],
            frame: [exposure.max(1e-6), size.0 as f32, size.1 as f32, 0.0],
            colors: std::array::from_fn(|i| {
                let [r, g, b, a] = overlay.color(i as f32 / (SCALE - 1) as f32);
                let [r, g, b] = inked([r, g, b]);
                [r, g, b, a]
            }),
        }
    }
}

/// The values a grid's texture was made from, its size, and the texture.
type Grid = (Arc<Vec<f32>>, (u32, u32), wgpu::TextureView);

/// The pass's pipeline, its uniform, the grid as a texture and the bind group over the pre-pass.
pub(crate) struct WorldOverlayGpu {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    grid: Option<Grid>,
    /// The bind group, and the pre-pass generation it was made over.
    group: Option<(u64, wgpu::BindGroup)>,
}

impl WorldOverlayGpu {
    pub(crate) fn new(
        device: &wgpu::Device,
        source: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee world overlay shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
        });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee world overlay layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture(1),
                texture(2),
                texture(3),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee world overlay pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee world overlay"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_overlay"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_overlay"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::post::HDR_FORMAT,
                    // Over the scene by its opacity; the scene's own alpha is kept.
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::SrcAlpha,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee world overlay uniform"),
            size: size_of::<WorldOverlayUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            layout,
            pipeline,
            uniform,
            grid: None,
            group: None,
        }
    }

    /// Writes this frame's uniform, uploads the grid when it is another than the last, and makes
    /// the bind group over the pre-pass `generation` drew into.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        overlay: &WorldOverlay,
        uniform: &WorldOverlayUniform,
        generation: u64,
        depth: &wgpu::TextureView,
        exposure: &wgpu::TextureView,
    ) {
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(uniform));
        let size = (overlay.columns, overlay.rows);
        let same = (self.grid.as_ref())
            .is_some_and(|(held, was, _)| Arc::ptr_eq(held, &overlay.values) && *was == size);
        if !same {
            use wgpu::util::DeviceExt as _;
            let texture = device.create_texture_with_data(
                queue,
                &wgpu::TextureDescriptor {
                    label: Some("ackee world overlay grid"),
                    size: wgpu::Extent3d {
                        width: size.0,
                        height: size.1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::R32Float,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                bytemuck::cast_slice(&overlay.values),
            );
            let view = texture.create_view(&Default::default());
            self.grid = Some((overlay.values.clone(), size, view));
            self.group = None;
        }
        if (self.group.as_ref()).is_some_and(|(made, _)| *made == generation) {
            return;
        }
        let Some((_, _, grid)) = &self.grid else {
            return;
        };
        let view = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee world overlay"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                view(1, depth),
                view(2, grid),
                view(3, exposure),
            ],
        });
        self.group = Some((generation, group));
    }

    /// Lays the overlay over `hdr`.
    pub(crate) fn record(&self, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::TextureView) {
        let Some((_, group)) = &self.group else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee world overlay"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: hdr,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: crate::gpu_timing::stamp().render(),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scale_is_even_from_its_first_colour_to_its_last() {
        let overlay = WorldOverlay {
            columns: 1,
            rows: 1,
            origin: [0.0; 2],
            cell: 1.0,
            smooth: false,
            heights: None,
            opacity: 1.0,
            values: Arc::new(vec![0.5]),
            colors: vec![[0.0; 4], [1.0; 4], [0.0, 0.0, 1.0, 1.0]],
        };
        assert!(overlay.is_sound());
        assert_eq!(overlay.color(0.0), [0.0; 4]);
        assert_eq!(overlay.color(0.25), [0.5; 4]);
        assert_eq!(overlay.color(1.0), [0.0, 0.0, 1.0, 1.0]);
        assert!(!WorldOverlay { rows: 2, ..overlay }.is_sound());
    }
}
