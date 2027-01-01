//! Debug lines: world-space line segments drawn over the finished frame (after
//! post-processing, before the UI), either hidden behind scene geometry or on top of it.
//!
//! Queue them with [`crate::Renderer::draw_debug_lines`] before rendering a frame; the queue
//! is cleared once the frame is drawn. Both tiers draw them the same way.

use std::borrow::Cow;

use ackee_core::math::{Mat4, Vec3};
use bytemuck::{Pod, Zeroable};

/// A line segment for one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DebugLine {
    pub from: Vec3,
    pub to: Vec3,
    /// Linear RGBA; alpha blends.
    pub color: [f32; 4],
    /// Drawn over scene geometry instead of hidden behind it.
    pub on_top: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LineVertex {
    position: [f32; 3],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LineView {
    view_proj: [[f32; 4]; 4],
}

pub(crate) struct DebugLinesGpu {
    /// `[depth tested, on top]`.
    pipelines: [wgpu::RenderPipeline; 2],
    layout: wgpu::BindGroupLayout,
    view_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    vertex_buffer: wgpu::Buffer,
    vertex_capacity: usize,
    /// Vertex ranges for the depth-tested and on-top lines of the prepared frame.
    ranges: [std::ops::Range<u32>; 2],
}

impl DebugLinesGpu {
    pub(crate) fn new(
        device: &wgpu::Device,
        output_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        shader_source: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee debug lines view layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let view_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee debug lines view"),
            size: size_of::<LineView>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee debug lines view"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: view_buffer.as_entire_binding(),
            }],
        });
        let pipelines = Self::pipelines(
            device,
            &layout,
            output_format,
            depth_format,
            shader_source,
            cache,
        );
        let vertex_capacity = 1024;
        Self {
            pipelines,
            layout,
            view_buffer,
            bind_group,
            vertex_buffer: vertex_buffer(device, vertex_capacity),
            vertex_capacity,
            ranges: [0..0, 0..0],
        }
    }

    fn pipelines(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        output_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        shader_source: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) -> [wgpu::RenderPipeline; 2] {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee debug lines shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(shader_source)),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee debug lines layout"),
            bind_group_layouts: &[Some(layout)],
            immediate_size: 0,
        });
        let pipeline = |label, compare| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_line"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<LineVertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4],
                    })],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::LineList,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(compare),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_line"),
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
        [
            pipeline("ackee debug lines", wgpu::CompareFunction::LessEqual),
            pipeline("ackee debug lines on top", wgpu::CompareFunction::Always),
        ]
    }

    pub(crate) fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        output_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        shader_source: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        self.pipelines = Self::pipelines(
            device,
            &self.layout,
            output_format,
            depth_format,
            shader_source,
            cache,
        );
    }

    /// Uploads a frame's lines (depth-tested ones first). Returns how many were uploaded.
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view_proj: Mat4,
        lines: &[DebugLine],
    ) -> usize {
        let mut vertices = Vec::with_capacity(lines.len() * 2);
        for on_top in [false, true] {
            for line in lines.iter().filter(|l| l.on_top == on_top) {
                vertices.push(LineVertex {
                    position: line.from.to_array(),
                    color: line.color,
                });
                vertices.push(LineVertex {
                    position: line.to.to_array(),
                    color: line.color,
                });
            }
        }
        let tested = 2 * lines.iter().filter(|l| !l.on_top).count() as u32;
        self.ranges = [0..tested, tested..vertices.len() as u32];
        if vertices.is_empty() {
            return 0;
        }
        if vertices.len() > self.vertex_capacity {
            self.vertex_capacity = vertices.len().next_power_of_two();
            self.vertex_buffer = vertex_buffer(device, self.vertex_capacity);
        }
        queue.write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(&vertices));
        queue.write_buffer(
            &self.view_buffer,
            0,
            bytemuck::bytes_of(&LineView {
                view_proj: view_proj.to_cols_array_2d(),
            }),
        );
        lines.len()
    }

    /// Whether the prepared frame has lines to draw.
    pub(crate) fn has_lines(&self) -> bool {
        self.ranges.iter().any(|r| !r.is_empty())
    }

    /// Draws the prepared lines onto `target`, testing against the scene's `depth`.
    pub(crate) fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee debug lines"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: None,
                stencil_ops: None,
            }),
            timestamp_writes: crate::gpu_timing::stamp().render(),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        for (pipeline, range) in self.pipelines.iter().zip(&self.ranges) {
            if !range.is_empty() {
                pass.set_pipeline(pipeline);
                pass.draw(range.clone(), 0..1);
            }
        }
    }
}

fn vertex_buffer(device: &wgpu::Device, vertices: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee debug line vertices"),
        size: (vertices * size_of::<LineVertex>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}
