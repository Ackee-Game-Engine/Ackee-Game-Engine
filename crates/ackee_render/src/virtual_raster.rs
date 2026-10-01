//! Drawing the frame's cut of the cluster DAGs: the visibility buffer, and the pass that shades
//! it.
//!
//! `virtual_raster.wgsl` is the two stages; this is the pipelines, the target and the order they
//! run in. The order is what makes the whole thing fit the frame the renderer already draws:
//!
//! 1. **`virtual raster`** clears the depth buffer and draws every selected cluster into an
//!    `Rg32Uint` target — the cluster and triangle in one channel, the instance in the other —
//!    with the depth test doing what it always does. Nothing is shaded.
//! 2. **`virtual resolve`** clears the colour target and shades those pixels, one pass per
//!    material, each pixel exactly once.
//! 3. The **forward pass** then loads both instead of clearing them, and draws everything on
//!    the vertex path over the top with its ordinary depth test. Geometry in front of a statue
//!    covers it; geometry behind it fails the test.
//!
//! Which is why there is no depth comparison anywhere in here, and no second depth target: the
//! two paths share one depth buffer and the hardware sorts them out. The clears move rather
//! than being repeated, so a frame without virtual geometry is byte for byte the frame it was
//! before this phase.

use bytemuck::{Pod, Zeroable};

use crate::renderer::Material;
use crate::shared_pool::PoolSnapshot;
use ackee_core::Handle;
use ackee_core::math::Mat4;

/// The visibility buffer's format: the packed cluster and triangle, and the instance.
pub(crate) const VISIBILITY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Uint;

/// Bins the traversal splits a cut into: large clusters and small ones.
const BINS: u32 = 2;

/// Triangles a draw covers per cluster. Must match `MAX_CLUSTER_TRIANGLES` in
/// `ackee_geometry::dag`, which is also a meshlet's limit.
const MAX_TRIANGLES: u32 = 124;

/// What one raster or resolve pass is told. Must match `VirtualRaster` in
/// `virtual_raster.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct RasterUniform {
    /// x: the bin's first entry, y: entries it holds, z: the material bucket this pass shades,
    /// w: 1 when there is only one and the test is skipped.
    bin: [u32; 4],
    /// The screen in pixels, and one over it.
    screen: [f32; 4],
    /// What a shadow view draws with; the identity for the camera's own entries, which use the
    /// frame uniform's matrix instead.
    view_proj: [[f32; 4]; 4],
    /// The camera's matrices, for the motion pass, which binds no frame uniform: what the
    /// visibility buffer was drawn with, and this frame's and last frame's without the jitter.
    jittered: [[f32; 4]; 4],
    current: [[f32; 4]; 4],
    previous: [[f32; 4]; 4],
}

/// The camera's three matrices the motion pass needs.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MotionMatrices {
    /// What the frame was drawn with, jitter included.
    pub jittered: Mat4,
    /// This frame's and last frame's, without it.
    pub current: Mat4,
    pub previous: Mat4,
}

impl Default for MotionMatrices {
    fn default() -> Self {
        Self {
            jittered: Mat4::IDENTITY,
            current: Mat4::IDENTITY,
            previous: Mat4::IDENTITY,
        }
    }
}

/// A frame's virtual geometry draws, handed from the preparation to the recording.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct RasterFrame {
    /// Material buckets to shade, which is one resolve pass each.
    pub buckets: u32,
    /// Views drawn: the camera, then the shadow cascades.
    pub views: u32,
    /// Whether anything is drawn at all.
    pub draws: bool,
}

impl RasterFrame {
    pub fn is_empty(&self) -> bool {
        !self.draws
    }
}

/// The visibility target, remade when the screen resizes.
#[derive(Debug)]
struct Visibility {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
}

/// Everything the rasterizer owns between frames.
#[derive(Debug)]
pub(crate) struct VirtualRasterer {
    /// Two layouts over the same bindings, differing only in which stage sees what.
    ///
    /// A shader stage is promised eight storage buffers, and the frame's own group already
    /// spends some of them: declaring all six of these visible to the fragment stage as well
    /// as the vertex one is over the limit, and a limit the *layout* counts rather than the
    /// shader. So the raster's says "vertex" — it fetches geometry and shades nothing — and the
    /// resolve's says "fragment", and leaves out the one list it does not read.
    raster_layout: wgpu::BindGroupLayout,
    resolve_layout: wgpu::BindGroupLayout,
    /// The resolve's bindings again, with last frame's model matrices on the end.
    motion_layout: wgpu::BindGroupLayout,
    raster: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    motion: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
    /// The raster and shadow pipelines again with a fragment stage that discards by an
    /// appearance override's dither ([`crate::Appearance`]), for a frame that has a virtual
    /// model under one. A discard costs every model in the pass its early depth test, so the
    /// frames without one keep the pipelines that have none.
    raster_dithered: wgpu::RenderPipeline,
    shadow_dithered: wgpu::RenderPipeline,
    /// Whether this frame draws with them ([`VirtualRasterer::set_dithered`]).
    dithered: bool,
    /// One entry per material bucket, bound with a dynamic offset. Entry 0 is the raster's,
    /// which shades nothing and only needs the bin.
    uniform: wgpu::Buffer,
    uniform_stride: u64,
    uniform_capacity: u32,
    /// The arguments the two bins' draws are issued with; their instance counts are copied in
    /// from the traversal's counters.
    draw_args: wgpu::Buffer,
    draw_capacity: u32,
    /// Views the uniform entries were laid out for.
    views: u32,
    visibility: Option<Visibility>,
    /// A 1x1 stand-in, so the raster's bind group has the same shape as the resolve's without
    /// binding the target it is drawing into.
    empty: wgpu::TextureView,
    /// The group the raster binds, and the one the resolve binds.
    raster_group: Option<wgpu::BindGroup>,
    resolve_group: Option<wgpu::BindGroup>,
    motion_group: Option<wgpu::BindGroup>,
    built_for: BuiltFor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct BuiltFor {
    resident: u64,
    culler: u64,
    visibility: (u32, u32),
    uniform: u32,
    previous: u64,
}

/// The shader modules and formats the pipelines are built from.
pub(crate) struct RasterShaders<'a> {
    pub module: &'a wgpu::ShaderModule,
    pub frame_layout: &'a wgpu::BindGroupLayout,
    pub material_layout: &'a wgpu::BindGroupLayout,
    pub hdr_format: wgpu::TextureFormat,
    pub depth_format: wgpu::TextureFormat,
    pub shadow_format: wgpu::TextureFormat,
    /// The depth and motion pre-pass's four colour targets, in the order it attaches them.
    pub motion_formats: [wgpu::TextureFormat; 4],
    /// The pre-pass's own depth buffer.
    pub motion_depth_format: wgpu::TextureFormat,
}

impl VirtualRasterer {
    pub fn new(
        device: &wgpu::Device,
        shaders: &RasterShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let raster_layout = bindings(
            device,
            wgpu::ShaderStages::VERTEX,
            "ackee virtual raster",
            false,
        );
        let resolve_layout = bindings(
            device,
            wgpu::ShaderStages::FRAGMENT,
            "ackee virtual resolve",
            false,
        );
        let motion_layout = bindings(
            device,
            wgpu::ShaderStages::FRAGMENT,
            "ackee virtual motion",
            true,
        );
        let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let uniform_stride = (size_of::<RasterUniform>() as u64).div_ceil(alignment) * alignment;
        // The raster has no material bound: it shades nothing, which is the point of it.
        let raster_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee virtual raster"),
                bind_group_layouts: &[Some(shaders.frame_layout), None, None, Some(&raster_layout)],
                immediate_size: 0,
            });
        let resolve_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee virtual resolve"),
                bind_group_layouts: &[
                    Some(shaders.frame_layout),
                    Some(shaders.material_layout),
                    None,
                    Some(&resolve_layout),
                ],
                immediate_size: 0,
            });
        let raster_with = |fragment: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ackee virtual raster"),
                layout: Some(&raster_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: shaders.module,
                    entry_point: Some("vs_vg_raster"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState {
                    // Back faces are dropped, as the forward path drops them: a pixel at the very
                    // edge of a silhouette is covered by the back of the surface as well as the
                    // front, and drawing it would put a rim around everything that the vertex path
                    // does not have. A two-sided material wants them, and will need a pipeline of
                    // its own for that, as the forward path has.
                    cull_mode: Some(wgpu::Face::Back),
                    ..Default::default()
                },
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
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: VISIBILITY_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache,
            })
        };
        let raster = raster_with("fs_vg_raster");
        let raster_dithered = raster_with("fs_vg_raster_dithered");
        let resolve = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee virtual resolve"),
            layout: Some(&resolve_pipeline_layout),
            vertex: wgpu::VertexState {
                module: shaders.module,
                entry_point: Some("vs_vg_resolve"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: shaders.module,
                entry_point: Some("fs_vg_resolve"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: shaders.hdr_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache,
        });
        // No frame uniform: see `fs_vg_motion`. What it needs of one is in `RasterUniform`.
        let motion = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee virtual motion"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("ackee virtual motion"),
                    bind_group_layouts: &[
                        None,
                        Some(shaders.material_layout),
                        None,
                        Some(&motion_layout),
                    ],
                    immediate_size: 0,
                }),
            ),
            vertex: wgpu::VertexState {
                module: shaders.module,
                entry_point: Some("vs_vg_resolve"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: shaders.motion_depth_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: shaders.module,
                entry_point: Some("fs_vg_motion"),
                compilation_options: Default::default(),
                targets: &shaders.motion_formats.map(|format| {
                    Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })
                }),
            }),
            multiview_mask: None,
            cache,
        });
        let shadow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee virtual shadow"),
            bind_group_layouts: &[None, None, None, Some(&raster_layout)],
            immediate_size: 0,
        });
        let shadow_with = |dithered: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ackee virtual shadow"),
                layout: Some(&shadow_layout),
                vertex: wgpu::VertexState {
                    module: shaders.module,
                    entry_point: Some(match dithered {
                        true => "vs_vg_shadow_dithered",
                        false => "vs_vg_shadow",
                    }),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                // A caster is drawn from both sides: the far side of an object is what writes the
                // depth that keeps light out of it.
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: shaders.shadow_format,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: dithered.then(|| wgpu::FragmentState {
                    module: shaders.module,
                    entry_point: Some("fs_vg_shadow_dithered"),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                multiview_mask: None,
                cache,
            })
        };
        let shadow = shadow_with(false);
        let shadow_dithered = shadow_with(true);
        let empty = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("ackee empty visibility"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: VISIBILITY_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Self {
            uniform: uniform_buffer(device, uniform_stride * 8),
            uniform_stride,
            uniform_capacity: 8,
            draw_args: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee virtual draw"),
                size: 16 * 8,
                usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            draw_capacity: 8,
            views: 0,
            visibility: None,
            empty,
            raster_layout,
            resolve_layout,
            motion_layout,
            raster,
            resolve,
            motion,
            shadow,
            raster_dithered,
            shadow_dithered,
            dithered: false,
            raster_group: None,
            resolve_group: None,
            motion_group: None,
            built_for: BuiltFor::default(),
        }
    }

    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: &RasterShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        let dithered = self.dithered;
        *self = Self::new(device, shaders, cache);
        self.dithered = dithered;
    }

    /// Whether this frame has a virtual model under an appearance override's opacity, which
    /// the raster and shadow passes then draw with the pipelines that dither.
    pub fn set_dithered(&mut self, dithered: bool) {
        self.dithered = dithered;
    }

    /// Whether the frame draws with the dithering pipelines.
    pub fn dithered(&self) -> bool {
        self.dithered
    }

    fn raster_pipeline(&self) -> &wgpu::RenderPipeline {
        match self.dithered {
            true => &self.raster_dithered,
            false => &self.raster,
        }
    }

    /// The visibility target, for the debug views that read it.
    pub fn visibility(&self) -> Option<&wgpu::TextureView> {
        self.visibility.as_ref().map(|target| &target.view)
    }

    /// Lays out the frame: the target, the per-bucket parameters, and the draw's arguments.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: (u32, u32),
        buckets: u32,
        bins: &[(u32, u32)],
        // What each view draws with. The camera's is never read — the frame uniform carries
        // its matrix — and the cascades' are their own.
        view_projs: &[Mat4],
        // The camera's three, which the motion pass reads out of the same uniform.
        motion: &MotionMatrices,
        draws: bool,
    ) -> RasterFrame {
        if !draws || buckets == 0 || bins.is_empty() {
            return RasterFrame::default();
        }
        self.resize(device, screen);
        if buckets > self.uniform_capacity {
            self.uniform_capacity = buckets.next_power_of_two();
            self.uniform = uniform_buffer(
                device,
                self.uniform_stride * u64::from(self.uniform_capacity),
            );
            self.raster_group = None;
            self.resolve_group = None;
            self.motion_group = None;
        }
        // A pair of entries per view — the two bins it drew into — and then one per material
        // bucket for the resolve.
        let views = bins.len() as u32;
        let entries = views * BINS + buckets;
        if entries > self.uniform_capacity {
            self.uniform_capacity = entries.next_power_of_two();
            self.uniform = uniform_buffer(
                device,
                self.uniform_stride * u64::from(self.uniform_capacity),
            );
            self.raster_group = None;
            self.resolve_group = None;
            self.motion_group = None;
        }
        let mut bytes = vec![0u8; entries as usize * self.uniform_stride as usize];
        for entry in 0..entries {
            let (base, capacity) = match entry < views * BINS {
                true => {
                    let (view, bin) = (entry / BINS, entry % BINS);
                    (
                        bins[view as usize].0 + bin * bins[view as usize].1,
                        bins[view as usize].1,
                    )
                }
                false => (0, 0),
            };
            let uniform = RasterUniform {
                bin: [
                    base,
                    capacity,
                    entry.saturating_sub(views * BINS),
                    u32::from(buckets == 1),
                ],
                screen: [
                    screen.0 as f32,
                    screen.1 as f32,
                    1.0 / screen.0.max(1) as f32,
                    1.0 / screen.1.max(1) as f32,
                ],
                view_proj: view_projs
                    .get((entry / BINS) as usize)
                    .copied()
                    .unwrap_or(Mat4::IDENTITY)
                    .to_cols_array_2d(),
                jittered: motion.jittered.to_cols_array_2d(),
                current: motion.current.to_cols_array_2d(),
                previous: motion.previous.to_cols_array_2d(),
            };
            let at = entry as usize * self.uniform_stride as usize;
            bytes[at..at + size_of::<RasterUniform>()]
                .copy_from_slice(bytemuck::bytes_of(&uniform));
        }
        queue.write_buffer(&self.uniform, 0, &bytes);
        self.views = views;
        // Every cluster is drawn as this many triangles, and the ones it has not got fold away.
        // The instance counts are the traversal's, copied in when the passes are recorded.
        let draws_needed = views * BINS;
        if draws_needed > self.draw_capacity {
            self.draw_capacity = draws_needed.next_power_of_two();
            self.draw_args = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee virtual draw"),
                size: u64::from(self.draw_capacity) * 16,
                usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        let args: Vec<u32> = (0..draws_needed)
            .flat_map(|_| [MAX_TRIANGLES * 3, 0, 0, 0])
            .collect();
        queue.write_buffer(&self.draw_args, 0, bytemuck::cast_slice(&args));
        RasterFrame {
            buckets,
            views,
            draws,
        }
    }

    /// The bind groups, rebuilt when the buffers or the target move.
    #[allow(clippy::too_many_arguments)]
    pub fn ensure_groups(
        &mut self,
        device: &wgpu::Device,
        resident: crate::virtual_geometry::VirtualBuffers<'_>,
        resident_generation: u64,
        instances: &wgpu::Buffer,
        lists: &wgpu::Buffer,
        objects: &wgpu::Buffer,
        // Last frame's model matrices, which only the motion pass reads, and the object
        // generation they were built for.
        previous: (&wgpu::Buffer, u64),
        culler_generation: u64,
    ) {
        let Some(visibility) = self.visibility.as_ref() else {
            return;
        };
        let wanted = BuiltFor {
            resident: resident_generation,
            culler: culler_generation,
            visibility: visibility.size,
            uniform: self.uniform_capacity,
            previous: previous.1,
        };
        if self.resolve_group.is_some() && self.built_for == wanted {
            return;
        }
        self.built_for = wanted;
        fn entire(buffer: &wgpu::Buffer) -> wgpu::BindingResource<'_> {
            buffer.as_entire_binding()
        }
        let group = |seen: &wgpu::TextureView, layout, label, with_previous: bool| {
            let mut entries = vec![
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.uniform,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<RasterUniform>() as u64),
                    }),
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
                    resource: entire(lists),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(seen),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: entire(objects),
                },
            ];
            if with_previous {
                entries.push(wgpu::BindGroupEntry {
                    binding: 8,
                    resource: entire(previous.0),
                });
            }
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout,
                entries: &entries,
            })
        };
        self.raster_group = Some(group(
            &self.empty,
            &self.raster_layout,
            "ackee virtual raster",
            false,
        ));
        self.resolve_group = Some(group(
            &visibility.view,
            &self.resolve_layout,
            "ackee virtual resolve",
            false,
        ));
        self.motion_group = Some(group(
            &visibility.view,
            &self.motion_layout,
            "ackee virtual motion",
            true,
        ));
    }

    /// Draws every selected cluster into the visibility buffer, clearing the depth the rest of
    /// the frame goes on using.
    ///
    /// `bins` is how many of the traversal's two bins this pipeline draws. One, and the small
    /// clusters are left to the compute rasterizer, which merges its pixels in afterwards; two,
    /// and they are simply a second indirect draw. Which is what keeps the two comparable
    /// rather than alternatives: the same clusters either way, and a test that says so.
    pub fn record_raster(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        frame_group: &wgpu::BindGroup,
        bins: u32,
    ) {
        let (Some(visibility), Some(group)) =
            (self.visibility.as_ref(), self.raster_group.as_ref())
        else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee virtual raster"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &visibility.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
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
        pass.set_pipeline(self.raster_pipeline());
        pass.set_bind_group(0, frame_group, &[]);
        for bin in 0..bins.min(BINS) {
            pass.set_bind_group(3, group, &[self.uniform_offset(bin)]);
            pass.draw_indirect(&self.draw_args, u64::from(bin) * 16);
        }
    }

    /// Shades the visibility buffer, one full-screen pass per material.
    pub fn record_resolve(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame: &RasterFrame,
        frame_group: &wgpu::BindGroup,
        buckets: &[Handle<Material>],
        materials: &PoolSnapshot<Material>,
    ) {
        let Some(group) = self.resolve_group.as_ref() else {
            return;
        };
        pass.set_pipeline(&self.resolve);
        pass.set_bind_group(0, frame_group, &[]);
        for (bucket, handle) in buckets.iter().enumerate().take(frame.buckets as usize) {
            let Some(material) = materials.get(*handle) else {
                continue;
            };
            pass.set_bind_group(1, material.bind_group(), &[]);
            pass.set_bind_group(
                3,
                group,
                &[self.uniform_offset(bucket as u32 + self.views * BINS)],
            );
            pass.draw(0..3, 0..1);
        }
    }

    /// Writes the pre-pass's depth, velocity and normals for the pixels the visibility buffer
    /// holds, one full-screen pass per material.
    ///
    /// Recorded into the pre-pass's own render pass, beside everything else that draws into it,
    /// and after the resolve — which is not an ordering constraint but a fact: the graph runs
    /// its passes in the order they were added, and the visibility buffer this reads was filled
    /// at the top of the frame.
    pub fn record_motion(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame: &RasterFrame,
        buckets: &[Handle<Material>],
        materials: &PoolSnapshot<Material>,
    ) {
        let Some(group) = self.motion_group.as_ref() else {
            return;
        };
        pass.set_pipeline(&self.motion);
        for (bucket, handle) in buckets.iter().enumerate().take(frame.buckets as usize) {
            let Some(material) = materials.get(*handle) else {
                continue;
            };
            pass.set_bind_group(1, material.bind_group(), &[]);
            pass.set_bind_group(
                3,
                group,
                &[self.uniform_offset(bucket as u32 + self.views * BINS)],
            );
            pass.draw(0..3, 0..1);
        }
    }

    /// Copies every view's bin counts into its draws' instance counts.
    ///
    /// Recorded once, before any of the passes that issue them and outside the frame graph: a
    /// buffer a pass writes cannot also be what it draws from, and the shadow cascades and the
    /// raster both draw from this one.
    pub fn record_counts(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        control: &wgpu::Buffer,
        counters: &[(u64, u64)],
    ) {
        for (view, &(hardware, software)) in counters.iter().enumerate() {
            let base = view as u64 * u64::from(BINS) * 16;
            encoder.copy_buffer_to_buffer(control, hardware, &self.draw_args, base + 4, 4);
            encoder.copy_buffer_to_buffer(control, software, &self.draw_args, base + 20, 4);
        }
    }

    /// Draws a shadow view's clusters into the cascade already bound on `pass`.
    pub fn record_shadow(&self, pass: &mut wgpu::RenderPass<'_>, view: u32) {
        let Some(group) = self.raster_group.as_ref() else {
            return;
        };
        if view >= self.views {
            return;
        }
        pass.set_pipeline(match self.dithered {
            true => &self.shadow_dithered,
            false => &self.shadow,
        });
        for bin in 0..BINS {
            let entry = view * BINS + bin;
            pass.set_bind_group(3, group, &[self.uniform_offset(entry)]);
            pass.draw_indirect(&self.draw_args, u64::from(entry) * 16);
        }
    }

    fn uniform_offset(&self, bucket: u32) -> u32 {
        (u64::from(bucket) * self.uniform_stride) as u32
    }

    fn resize(&mut self, device: &wgpu::Device, screen: (u32, u32)) {
        let size = (screen.0.max(1), screen.1.max(1));
        if self.visibility.as_ref().is_some_and(|v| v.size == size) {
            return;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee visibility buffer"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: VISIBILITY_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        self.visibility = Some(Visibility {
            view: texture.create_view(&Default::default()),
            _texture: texture,
            size,
        });
        self.raster_group = None;
        self.resolve_group = None;
        self.motion_group = None;
    }
}

fn uniform_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee virtual raster"),
        size: size.max(256),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// The bindings both pipelines take, visible to `stage`. See [`VirtualRasterer::raster_layout`]
/// for why the stage is a parameter.
fn bindings(
    device: &wgpu::Device,
    stage: wgpu::ShaderStages,
    label: &'static str,
    previous: bool,
) -> wgpu::BindGroupLayout {
    let storage = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: stage,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let mut entries = vec![
        wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: stage,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: None,
            },
            count: None,
        },
        storage(1),
        storage(2),
        storage(3),
        storage(4),
        wgpu::BindGroupLayoutEntry {
            binding: 5,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 6,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Uint,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
        // The object matrices, in this group rather than the one the vertex path binds:
        // the resolve needs a model matrix in the fragment stage, and that group is
        // visible to the vertex stage alone.
        storage(7),
    ];
    // Last frame's model matrices, for the motion pass alone.
    if previous {
        entries.push(storage(8));
    }
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gpu_structs_are_the_size_the_shaders_read() {
        assert_eq!(size_of::<RasterUniform>(), 288);
        assert_eq!(
            MAX_TRIANGLES as usize,
            ackee_geometry::dag::MAX_CLUSTER_TRIANGLES
        );
    }
}
