//! The compute rasterizer for the traversal's small-cluster bin: its pipelines, its one buffer,
//! and the pass that merges what it drew into the visibility buffer.
//!
//! `virtual_software.wgsl` is the rasterizer; this is the plumbing. Four passes a frame, all of
//! them indirect or screen-sized:
//!
//! 1. **clear** — the depths go to the furthest and the ids to none.
//! 2. **depth** — one workgroup per cluster, `atomicMin` per pixel.
//! 3. **id** — the same walk, writing an id only where the depth it computes is the one that won.
//! 4. **merge** — a full-screen pass that writes those pixels into the visibility buffer with
//!    `frag_depth`, so the depth test decides between them and what the hardware bin drew.
//!
//! Where the device has a 64-bit atomic ([`crate::RenderCaps::wide_atomics`], Phase 86e) the
//! depth and the id go into one word and the clear, depth and id passes are one copy-engine
//! clear and one walk ([`SoftwareAtomics`]); the merge reads the word.
//!
//! Off by default, and a setting rather than a capability: the traversal fills the small bin
//! either way, and with the rasterizer off the hardware pipeline draws it as a second indirect
//! draw. That is what makes the two comparable — the same clusters, the same frame, two ways of
//! turning them into pixels — and what `virtual_geometry.rs`'s test compares.

use bytemuck::{Pod, Zeroable};

use ackee_core::math::Mat4;

/// Threads per workgroup. Must match `VS_WORKGROUP` in `virtual_software.wgsl`.
const SOFTWARE_WORKGROUP: u32 = 64;

/// What a software raster pass is told. Must match `VirtualSoftware` in
/// `virtual_software.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SoftwareUniform {
    view_proj: [[f32; 4]; 4],
    /// x: the bin's first entry, y: entries in it, z and w: the screen in pixels.
    bin: [u32; 4],
    /// x: where the id words start, which is one word a pixel past the depths. y: pixels on
    /// the screen. Called `blocks` and not `layout` because `layout` is reserved in WGSL.
    blocks: [u32; 4],
    /// The frame's wind, and x: this frame's sway time, y: `SWAY_AMPLITUDE` (Phase 86b).
    wind: [f32; 4],
    wind_time: [f32; 4],
}

/// Which atomics the compute rasterizer writes a pixel with (Phase 86e).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SoftwareAtomics {
    /// One 64-bit `atomicMax` a pixel where the device has it, two 32-bit passes elsewhere.
    #[default]
    Auto,
    /// The two 32-bit passes whatever the device has: the depth, then the id where the depth
    /// won.
    Narrow,
}

/// What one frame's software raster came to.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct SoftwareFrame {
    /// Pixels on the screen, which is how many threads the clear takes.
    pixels: u32,
    /// Whether anything is drawn this way at all.
    draws: bool,
}

impl SoftwareFrame {
    pub fn is_empty(&self) -> bool {
        !self.draws
    }
}

/// Everything the compute rasterizer owns between frames.
#[derive(Debug)]
pub(crate) struct VirtualSoftware {
    compute_layout: wgpu::BindGroupLayout,
    merge_layout: wgpu::BindGroupLayout,
    clear: wgpu::ComputePipeline,
    depth: wgpu::ComputePipeline,
    ids: wgpu::ComputePipeline,
    merge: wgpu::RenderPipeline,
    /// The one-pass raster and its merge, where the device has 64-bit atomics.
    wide: Option<(wgpu::ComputePipeline, wgpu::RenderPipeline)>,
    /// Which the frame draws with.
    atomics: SoftwareAtomics,
    uniform: wgpu::Buffer,
    /// The depths, then the ids: two words a pixel in one buffer.
    pixels: wgpu::Buffer,
    pixel_capacity: u32,
    /// The arguments the two raster dispatches are issued with, copied in from the traversal's
    /// counter: one workgroup per cluster.
    dispatch: wgpu::Buffer,
    compute_group: Option<wgpu::BindGroup>,
    merge_group: Option<wgpu::BindGroup>,
    built_for: BuiltFor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct BuiltFor {
    resident: u64,
    culler: u64,
    pixels: u32,
}

/// What the pipelines are built from.
pub(crate) struct SoftwareShaders<'a> {
    pub module: &'a wgpu::ShaderModule,
    /// `virtual_software.wgsl` built with `SOFTWARE_WIDE`, where the device has 64-bit
    /// atomics.
    pub wide_module: Option<&'a wgpu::ShaderModule>,
    pub visibility_format: wgpu::TextureFormat,
    pub depth_format: wgpu::TextureFormat,
}

impl VirtualSoftware {
    pub fn new(
        device: &wgpu::Device,
        shaders: &SoftwareShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let compute_layout = compute_layout(device);
        let merge_layout = merge_layout(device);
        let compute_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee virtual software"),
                bind_group_layouts: &[Some(&compute_layout)],
                immediate_size: 0,
            });
        let pipeline = |entry: &str, label: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&compute_pipeline_layout),
                module: shaders.module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache,
            })
        };
        let merge_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee virtual software merge"),
                bind_group_layouts: &[None, Some(&merge_layout)],
                immediate_size: 0,
            });
        let merge_with = |module: &wgpu::ShaderModule| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ackee virtual software merge"),
                layout: Some(&merge_pipeline_layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vs_vg_merge"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: shaders.depth_format,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some("fs_vg_merge"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: shaders.visibility_format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache,
            })
        };
        let wide = shaders.wide_module.map(|module| {
            (
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some("ackee virtual software wide"),
                    layout: Some(&compute_pipeline_layout),
                    module,
                    entry_point: Some("cs_vg_soft_wide"),
                    compilation_options: Default::default(),
                    cache,
                }),
                merge_with(module),
            )
        });
        let merge = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee virtual software merge"),
            layout: Some(&merge_pipeline_layout),
            vertex: wgpu::VertexState {
                module: shaders.module,
                entry_point: Some("vs_vg_merge"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: shaders.depth_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: shaders.module,
                entry_point: Some("fs_vg_merge"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: shaders.visibility_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        });
        Self {
            clear: pipeline("cs_vg_soft_clear", "ackee virtual software clear"),
            depth: pipeline("cs_vg_soft_depth", "ackee virtual software depth"),
            ids: pipeline("cs_vg_soft_id", "ackee virtual software ids"),
            merge,
            wide,
            atomics: SoftwareAtomics::Auto,
            uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee virtual software"),
                size: size_of::<SoftwareUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            pixels: storage(device, 1024),
            pixel_capacity: 512,
            dispatch: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee virtual software dispatch"),
                size: 12,
                usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            compute_layout,
            merge_layout,
            compute_group: None,
            merge_group: None,
            built_for: BuiltFor::default(),
        }
    }

    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: &SoftwareShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        let atomics = self.atomics;
        *self = Self::new(device, shaders, cache);
        self.atomics = atomics;
    }

    /// Which atomics the rasterizer writes with from the next frame on.
    pub fn set_atomics(&mut self, atomics: SoftwareAtomics) {
        self.atomics = atomics;
    }

    /// The one-pass pipelines, when the frame draws with them.
    fn wide(&self) -> Option<&(wgpu::ComputePipeline, wgpu::RenderPipeline)> {
        self.wide
            .as_ref()
            .filter(|_| self.atomics == SoftwareAtomics::Auto)
    }

    /// Whether the frame's raster is the one-pass, 64-bit one.
    pub fn is_wide(&self) -> bool {
        self.wide().is_some()
    }

    /// Lays out the frame: the buffer, the bin it draws and the matrix it draws with.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: (u32, u32),
        bin: (u32, u32),
        view_proj: &Mat4,
        wind: &crate::virtual_cull::VirtualWind,
        draws: bool,
    ) -> SoftwareFrame {
        if !draws {
            return SoftwareFrame::default();
        }
        let pixels = screen.0.max(1) * screen.1.max(1);
        if pixels > self.pixel_capacity {
            self.pixel_capacity = pixels.next_power_of_two();
            self.pixels = storage(device, self.pixel_capacity * 2);
            self.compute_group = None;
            self.merge_group = None;
        }
        queue.write_buffer(
            &self.uniform,
            0,
            bytemuck::bytes_of(&SoftwareUniform {
                view_proj: view_proj.to_cols_array_2d(),
                bin: [bin.0, bin.1, screen.0.max(1), screen.1.max(1)],
                blocks: [self.pixel_capacity, pixels, 0, 0],
                wind: wind.wind,
                wind_time: [wind.seconds, wind.amplitude, 0.0, 0.0],
            }),
        );
        // One workgroup per cluster; the count is the traversal's, copied in when the passes
        // are recorded.
        queue.write_buffer(&self.dispatch, 0, bytemuck::cast_slice(&[0u32, 1, 1]));
        SoftwareFrame { pixels, draws }
    }

    /// The bind groups, rebuilt when the buffers move.
    #[allow(clippy::too_many_arguments)]
    pub fn ensure_groups(
        &mut self,
        device: &wgpu::Device,
        resident: crate::virtual_geometry::VirtualBuffers<'_>,
        resident_generation: u64,
        instances: &wgpu::Buffer,
        lists: &wgpu::Buffer,
        objects: &wgpu::Buffer,
        culler_generation: u64,
    ) {
        let wanted = BuiltFor {
            resident: resident_generation,
            culler: culler_generation,
            pixels: self.pixel_capacity,
        };
        if self.compute_group.is_some() && self.built_for == wanted {
            return;
        }
        self.built_for = wanted;
        fn entire(buffer: &wgpu::Buffer) -> wgpu::BindingResource<'_> {
            buffer.as_entire_binding()
        }
        self.compute_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee virtual software"),
            layout: &self.compute_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: entire(&self.uniform),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: entire(resident.clusters),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: entire(resident.pages),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: entire(resident.page_table),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: entire(instances),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: entire(objects),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: entire(lists),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: entire(&self.pixels),
                },
            ],
        }));
        self.merge_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee virtual software merge"),
            layout: &self.merge_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: entire(&self.uniform),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: entire(&self.pixels),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: entire(lists),
                },
            ],
        }));
    }

    /// Clears the pixels and rasterizes the bin into them.
    pub fn record_raster(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &SoftwareFrame,
        control: &wgpu::Buffer,
        counter: u64,
    ) {
        let Some(group) = self.compute_group.as_ref() else {
            return;
        };
        if frame.is_empty() {
            return;
        }
        // One workgroup per cluster. A buffer a pass writes cannot be what it dispatches from,
        // so the traversal's counter is copied into the indirect arguments first.
        encoder.copy_buffer_to_buffer(control, counter, &self.dispatch, 0, 4);
        if let Some((raster, _)) = self.wide() {
            // A word a pixel, zero for nothing: a clear and one walk.
            encoder.clear_buffer(&self.pixels, 0, Some(u64::from(frame.pixels) * 8));
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee virtual software wide"),
                timestamp_writes: crate::gpu_timing::stamp().compute(),
            });
            pass.set_pipeline(raster);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups_indirect(&self.dispatch, 0);
            return;
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee virtual software clear"),
                timestamp_writes: crate::gpu_timing::stamp().compute(),
            });
            pass.set_pipeline(&self.clear);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(frame.pixels.div_ceil(SOFTWARE_WORKGROUP), 1, 1);
        }
        for (pipeline, label) in [
            (&self.depth, "ackee virtual software depth"),
            (&self.ids, "ackee virtual software ids"),
        ] {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(label),
                timestamp_writes: crate::gpu_timing::stamp().compute(),
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups_indirect(&self.dispatch, 0);
        }
    }

    /// Writes what it drew into the visibility buffer, over what the hardware bin drew.
    ///
    /// Its own render pass, loading both targets rather than sharing the raster's, so the
    /// compute passes have somewhere to sit between the two and the merge shows up in the frame
    /// timings under its own name. The depth test does the deciding: a software pixel behind a
    /// hardware one fails it and never reaches the visibility buffer.
    pub fn record_merge(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        visibility: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        frame: &SoftwareFrame,
    ) {
        let Some(group) = self.merge_group.as_ref() else {
            return;
        };
        if frame.is_empty() {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee virtual software merge"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: visibility,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: crate::gpu_timing::stamp().render(),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(self.wide().map_or(&self.merge, |(_, merge)| merge));
        pass.set_bind_group(1, group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn storage(device: &wgpu::Device, words: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee virtual software pixels"),
        size: u64::from(words).max(4) * 4,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn compute_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee virtual software"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            storage(1, true),
            storage(2, true),
            storage(3, true),
            storage(4, true),
            storage(5, true),
            storage(6, true),
            storage(7, false),
        ],
    })
}

fn merge_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let storage = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee virtual software merge"),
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
            storage(1),
            storage(2),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gpu_struct_is_the_size_the_shader_reads() {
        assert_eq!(size_of::<SoftwareUniform>(), 128);
        assert_eq!(size_of::<SoftwareUniform>() % 16, 0);
    }
}
