//! GPU-driven rendering of static meshes: the frame's draws are culled per meshlet on the GPU,
//! which then writes the arguments of the draws that remain.
//!
//! The CPU's job each frame is to say what *could* be drawn — one [`MeshletInstance`] per static
//! opaque or masked mesh, whatever its size — and to group those into **buckets**, one per
//! pipeline and material. Everything after that happens on the GPU (`meshlet_cull.wgsl`):
//!
//! 1. `instance cull` tests each draw's bounds against the view frustum.
//! 2. `meshlet cull` tests each surviving draw's meshlets one by one — frustum, normal cone,
//!    and the depth pyramid where there is one — and appends the survivors to their bucket's
//!    block of the visible list, counting them into that bucket's indirect draw.
//! 3. One `draw_indirect` per bucket then draws them, the vertex shader finding each vertex
//!    through the geometry arena ([`crate::geometry`], `meshlet_draw.wgsl`).
//!
//! Two things fall out of this that the vertex path cannot do. Culling is per cluster rather
//! than per object, so half a warehouse aisle is dropped while the other half draws. And a
//! bucket is one draw however many *meshes* are in it — geometry comes from the arena, not from
//! a bound vertex buffer — so a thousand different props sharing a material become one call.
//!
//! What stays on the vertex path: skinned meshes (their vertices are posed, not fetched),
//! transparent materials (which must be drawn back to front, and the GPU appends in whatever
//! order its lanes finish), sprites, particles, terrain and foliage, which have culling of
//! their own.

use ackee_core::math::{Mat4, Vec3};
use bytemuck::{Pod, Zeroable};

use crate::geometry::GeometryArena;
use crate::gpu_scene::{Aabb, Frustum};

/// Threads per workgroup in every culling pass. Must match `@workgroup_size` in
/// `meshlet_cull.wgsl`.
const CULL_WORKGROUP: u32 = 64;

/// Triangles a draw covers per meshlet. Must match `MESHLET_MAX_TRIANGLES` in
/// `common/meshlet.wgsl` and [`ackee_asset::meshlets::MESHLET_MAX_TRIANGLES`].
const MAX_TRIANGLES: u32 = 124;

/// Words of the control buffer; see the constants in `meshlet_cull.wgsl`.
const CONTROL_WORDS: u64 = 9;
/// Where the control buffer's counters start: the two indirect dispatches come first.
const CONTROL_VISIBLE: usize = 7;
const CONTROL_OCCLUDED: usize = 8;

/// Bytes an indirect draw's arguments take here. wgpu reads four words; the fifth is the
/// bucket's block start, which the cull needs and the draw call does not, so the array is
/// strided past what the driver reads.
const DRAW_ARGS_BYTES: u64 = 32;

/// A meshlet as the GPU reads it. Must match `Meshlet` in `common/meshlet.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct MeshletGpu {
    pub center: [f32; 3],
    pub radius: f32,
    pub cone_axis: [f32; 3],
    pub cone_cutoff: f32,
    /// Into the arena's meshlet vertex table.
    pub vertex_offset: u32,
    /// Into the arena's meshlet triangle table, counted in bytes.
    pub triangle_offset: u32,
    pub vertex_count: u32,
    pub triangle_count: u32,
}

/// One static draw the GPU may cull. Must match `MeshletInstance` in `common/meshlet.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct InstanceGpu {
    /// xyz: the mesh's local bounds; w unused.
    bounds_min: [f32; 4],
    bounds_max: [f32; 4],
    /// x: the object index, y: the mesh's first arena vertex, z: its first meshlet, w: how
    /// many meshlets it has.
    data: [u32; 4],
    /// x: the bucket, y: flags, zw: unused.
    extra: [u32; 4],
}

/// A material that is alpha tested or drawn from both sides has triangles facing the viewer
/// whatever its normals say. Must match `MESHLET_NO_CONE_CULL` in `common/meshlet.wgsl`.
const NO_CONE_CULL: u32 = 1;

/// What a culling pass is told about the view. Must match `MeshletCull` in `meshlet_cull.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CullUniform {
    planes: [[f32; 4]; 6],
    camera: [f32; 4],
    /// x: draws offered, y: 1 when the cone test runs, z: where the deferred list starts in
    /// the scratch buffer, w: 1 when a depth pyramid is bound.
    counts: [u32; 4],
    /// x and y: the pyramid's top level in texels, z: its level count, w: unused.
    pyramid: [f32; 4],
    /// x: the bucket offset appends go through, y: 1 to draw what the pyramid culled instead
    /// of what it kept (the Occlusion debug view), zw: unused.
    flags: [u32; 4],
    pyramid_view_proj: [[f32; 4]; 4],
}

/// One bucket's indirect draw arguments and the block of the visible list it fills. Must match
/// `MeshletDraw` in `meshlet_cull.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct DrawArgs {
    vertex_count: u32,
    instance_count: u32,
    first_vertex: u32,
    first_instance: u32,
    first_visible: u32,
    pad: [u32; 3],
}

/// Which bucket a draw is drawing, bound with a dynamic offset. Must match `MeshletDrawInfo`
/// in `meshlet_draw.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct DrawInfo {
    base: [u32; 4],
}

/// A mesh's place in the arena, as the frame's builder is handed it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MeshletMesh {
    /// The mesh's first arena vertex, which the meshlet vertex table's entries are relative to.
    pub vertex_offset: u32,
    /// Its first meshlet in the arena, and how many.
    pub first_meshlet: u32,
    pub meshlet_count: u32,
    pub bounds: Aabb,
}

/// One draw the frame offers the GPU.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MeshletDraw {
    /// The object whose model matrix places it, in the frame's object buffer.
    pub object: u32,
    pub mesh: MeshletMesh,
    /// The bucket, an index into the frame's bucket list.
    pub bucket: u32,
    /// Whether the normal cone may cull it: a masked or double-sided material shows triangles
    /// whose normals face away, so its clusters are never cone culled.
    pub cone_cullable: bool,
}

/// What one frame's meshlet path came to, handed from the extraction to the draw.
#[derive(Debug, Default)]
pub(crate) struct MeshletFrame {
    /// Buckets, in draw order. Each is drawn twice — once for what the first cull pass found
    /// and once for what the deferred pass found — through the two entries in `draws`.
    pub buckets: u32,
    /// Meshlets the frame offered, over every draw.
    pub meshlets: u32,
    /// Draws offered.
    pub instances: u32,
    /// Workgroups the instance cull dispatches.
    instance_groups: u32,
}

impl MeshletFrame {
    pub fn is_empty(&self) -> bool {
        self.buckets == 0 || self.instances == 0
    }
}

/// Counts the GPU wrote, read back a frame or two late.
///
/// Reading them back in the frame that wrote them would mean waiting for the GPU, which is the
/// one thing a renderer must not do. So the control buffer is copied into a staging buffer at
/// the end of each frame and mapped without blocking; whatever has arrived by the next frame is
/// what [`crate::RenderStats`] reports. The numbers are therefore a frame or two old, which is
/// what a counter displayed at sixty hertz is anyway.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct MeshletCounts {
    pub visible: u32,
    pub occluded: u32,
}

/// Everything the meshlet path owns between frames.
#[derive(Debug)]
pub(crate) struct MeshletRenderer {
    cull_layout: wgpu::BindGroupLayout,
    draw_layout: wgpu::BindGroupLayout,
    instance_cull: wgpu::ComputePipeline,
    meshlet_cull: wgpu::ComputePipeline,
    deferred_cull: wgpu::ComputePipeline,

    /// This frame's draws.
    instances: wgpu::Buffer,
    instance_capacity: u32,
    /// The (draw, meshlet) pairs the cull appends, two blocks per bucket.
    visible: wgpu::Buffer,
    visible_capacity: u32,
    /// Indirect arguments, two entries per bucket.
    draws: wgpu::Buffer,
    draw_capacity: u32,
    /// Surviving draws, then the deferred meshlets.
    scratch: wgpu::Buffer,
    scratch_capacity: u32,
    /// The dispatch arguments and the counters.
    control: wgpu::Buffer,
    /// A copy of the counters, mapped without blocking.
    readback: wgpu::Buffer,
    /// Whether a copy is in flight, and whether it arrived.
    readback_state: ReadbackState,
    readback_ready: std::sync::Arc<std::sync::atomic::AtomicBool>,
    counts: MeshletCounts,

    /// Two entries — one per cull pass — bound with a dynamic offset.
    cull_uniform: wgpu::Buffer,
    cull_stride: u64,
    /// One entry per bucket and phase, bound with a dynamic offset.
    draw_info: wgpu::Buffer,
    draw_info_stride: u64,
    draw_info_capacity: u32,

    /// A 1x1 texture to bind where there is no depth pyramid yet, so the layout is the same
    /// whether occlusion culling is running or not.
    empty_pyramid: wgpu::TextureView,
    /// The bind group for a cull pass, rebuilt when the arena or a buffer moves.
    cull_group: Option<wgpu::BindGroup>,
    draw_group: Option<wgpu::BindGroup>,
    /// What the groups above were built for.
    built_for: BuiltFor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct BuiltFor {
    arena_generation: u64,
    objects_generation: u64,
    buffers: u64,
    pyramid: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadbackState {
    /// Nothing in flight: the next frame copies the counters and asks for a map.
    Idle,
    /// A copy has been asked for and the map has not landed yet.
    Mapping,
}

/// The shader modules the meshlet path is built from.
pub(crate) struct MeshletShaders<'a> {
    pub cull: &'a wgpu::ShaderModule,
}

impl MeshletRenderer {
    pub fn new(
        device: &wgpu::Device,
        shaders: &MeshletShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let cull_layout = cull_layout(device);
        let draw_layout = draw_layout(device);
        let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let cull_stride = (size_of::<CullUniform>() as u64).div_ceil(alignment) * alignment;
        let draw_info_stride = (size_of::<DrawInfo>() as u64).div_ceil(alignment) * alignment;
        let empty = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee empty depth pyramid"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let pipeline = |entry: &str, label: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(
                    &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some(label),
                        bind_group_layouts: &[Some(&cull_layout)],
                        immediate_size: 0,
                    }),
                ),
                module: shaders.cull,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache,
            })
        };
        Self {
            instance_cull: pipeline("cs_instance_cull", "ackee instance cull"),
            meshlet_cull: pipeline("cs_meshlet_cull", "ackee meshlet cull"),
            deferred_cull: pipeline("cs_meshlet_deferred", "ackee deferred meshlet cull"),
            instances: storage_buffer(device, "ackee meshlet instances", 64 * 64),
            instance_capacity: 64,
            visible: storage_buffer(device, "ackee visible meshlets", 1024 * 8),
            visible_capacity: 1024,
            draws: indirect_buffer(device, 16),
            draw_capacity: 16,
            scratch: storage_buffer(device, "ackee meshlet scratch", 1024 * 8),
            scratch_capacity: 1024,
            control: control_buffer(device),
            readback: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee meshlet counters"),
                size: CONTROL_WORDS * 4,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            readback_state: ReadbackState::Idle,
            readback_ready: std::sync::Arc::default(),
            counts: MeshletCounts::default(),
            cull_uniform: uniform_buffer(device, "ackee meshlet cull", cull_stride * 2),
            cull_stride,
            draw_info: uniform_buffer(device, "ackee meshlet draws", draw_info_stride * 32),
            draw_info_stride,
            draw_info_capacity: 32,
            empty_pyramid: empty.create_view(&Default::default()),
            cull_layout,
            draw_layout,
            cull_group: None,
            draw_group: None,
            built_for: BuiltFor::default(),
        }
    }

    /// Rebuilds the culling pipelines from new shader sources (hot reload, a tier change).
    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: &MeshletShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        *self = Self {
            counts: self.counts,
            ..Self::new(device, shaders, cache)
        };
    }

    /// The layout the meshlet draw pipelines bind as group 3.
    pub fn draw_layout(&self) -> &wgpu::BindGroupLayout {
        &self.draw_layout
    }

    /// The counts the GPU last reported.
    pub fn counts(&self) -> MeshletCounts {
        self.counts
    }

    /// Lays out the frame: uploads the draws, sizes the buffers, and writes the bucket blocks
    /// and the cull parameters.
    ///
    /// `draws` must already be sorted by bucket — the renderer sorts its draw list for
    /// batching anyway — so a bucket's draws are a run and its block is a prefix sum.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        draws: &[MeshletDraw],
        buckets: u32,
        view: &MeshletView<'_>,
    ) -> MeshletFrame {
        self.poll_counts(device);
        if draws.is_empty() || buckets == 0 {
            return MeshletFrame::default();
        }
        // Each bucket's block holds every meshlet its draws could contribute, so a cull can
        // never run a bucket past its end however much it keeps.
        let mut per_bucket = vec![0u32; buckets as usize];
        let instances: Vec<InstanceGpu> = draws
            .iter()
            .map(|draw| {
                per_bucket[draw.bucket as usize] += draw.mesh.meshlet_count;
                InstanceGpu {
                    bounds_min: [
                        draw.mesh.bounds.min.x,
                        draw.mesh.bounds.min.y,
                        draw.mesh.bounds.min.z,
                        0.0,
                    ],
                    bounds_max: [
                        draw.mesh.bounds.max.x,
                        draw.mesh.bounds.max.y,
                        draw.mesh.bounds.max.z,
                        0.0,
                    ],
                    data: [
                        draw.object,
                        draw.mesh.vertex_offset,
                        draw.mesh.first_meshlet,
                        draw.mesh.meshlet_count,
                    ],
                    extra: [
                        draw.bucket,
                        u32::from(!draw.cone_cullable) * NO_CONE_CULL,
                        0,
                        0,
                    ],
                }
            })
            .collect();
        let meshlets: u32 = per_bucket.iter().sum();

        // Two entries per bucket: the first cull pass fills one and the deferred pass the
        // other, each into a block of its own, so the two draws never have to know how much
        // the other kept.
        let entries = buckets * 2;
        self.grow(device, instances.len() as u32, meshlets * 2, entries);

        let mut args = Vec::with_capacity(entries as usize);
        let mut info = vec![0u8; entries as usize * self.draw_info_stride as usize];
        let mut first_visible = 0;
        for phase in 0..2 {
            for bucket in 0..buckets as usize {
                let at = (phase * buckets as usize + bucket) * self.draw_info_stride as usize;
                info[at..at + size_of::<DrawInfo>()].copy_from_slice(bytemuck::bytes_of(
                    &DrawInfo {
                        base: [first_visible, 0, 0, 0],
                    },
                ));
                args.push(DrawArgs {
                    vertex_count: MAX_TRIANGLES * 3,
                    instance_count: 0,
                    first_vertex: 0,
                    first_instance: 0,
                    first_visible,
                    pad: [0; 3],
                });
                first_visible += per_bucket[bucket];
            }
        }
        queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&instances));
        queue.write_buffer(&self.draws, 0, bytemuck::cast_slice(&args));
        queue.write_buffer(&self.draw_info, 0, &info);
        // The dispatch arguments start at nothing and one workgroup deep; the counters start
        // at nothing. `y` and `z` of each dispatch never move.
        let control: [u32; CONTROL_WORDS as usize] = [0, 1, 1, 0, 1, 1, 0, 0, 0];
        queue.write_buffer(&self.control, 0, bytemuck::cast_slice(&control));

        let instance_count = instances.len() as u32;
        let (pyramid_size, pyramid_levels) = view
            .pyramid
            .map_or(([0.0, 0.0], 0.0), |p| (p.size, p.levels as f32));
        let uniform = |bucket_offset: u32, pyramid_view_proj: &Mat4| CullUniform {
            planes: view.frustum.planes().map(|p| p.to_array()),
            camera: [view.camera.x, view.camera.y, view.camera.z, 0.0],
            counts: [
                instance_count,
                u32::from(view.cone_culling),
                instance_count,
                u32::from(view.pyramid.is_some()),
            ],
            pyramid: [pyramid_size[0], pyramid_size[1], pyramid_levels, 0.0],
            flags: [bucket_offset, u32::from(view.show_occluded), 0, 0],
            pyramid_view_proj: pyramid_view_proj.to_cols_array_2d(),
        };
        let previous = view.pyramid.map_or(view.view_proj, |p| p.view_proj);
        queue.write_buffer(
            &self.cull_uniform,
            0,
            bytemuck::bytes_of(&uniform(0, &previous)),
        );
        queue.write_buffer(
            &self.cull_uniform,
            self.cull_stride,
            bytemuck::bytes_of(&uniform(buckets, &view.view_proj)),
        );
        MeshletFrame {
            buckets,
            meshlets,
            instances: instance_count,
            instance_groups: instance_count.div_ceil(CULL_WORKGROUP),
        }
    }

    /// Grows the frame's buffers, which invalidates the bind groups over them.
    fn grow(&mut self, device: &wgpu::Device, instances: u32, visible: u32, draws: u32) {
        let mut moved = false;
        if instances > self.instance_capacity {
            self.instance_capacity = instances.next_power_of_two();
            self.instances = storage_buffer(
                device,
                "ackee meshlet instances",
                u64::from(self.instance_capacity) * size_of::<InstanceGpu>() as u64,
            );
            moved = true;
        }
        if visible > self.visible_capacity {
            self.visible_capacity = visible.next_power_of_two();
            self.visible = storage_buffer(
                device,
                "ackee visible meshlets",
                u64::from(self.visible_capacity) * 8,
            );
            moved = true;
        }
        // The scratch buffer holds the surviving draws and then the deferred meshlets: at
        // worst every draw and every meshlet.
        let scratch = instances + visible / 2;
        if scratch > self.scratch_capacity {
            self.scratch_capacity = scratch.next_power_of_two();
            self.scratch = storage_buffer(
                device,
                "ackee meshlet scratch",
                u64::from(self.scratch_capacity) * 8,
            );
            moved = true;
        }
        if draws > self.draw_capacity {
            self.draw_capacity = draws.next_power_of_two();
            self.draws = indirect_buffer(device, self.draw_capacity);
            moved = true;
        }
        if draws > self.draw_info_capacity {
            self.draw_info_capacity = draws.next_power_of_two();
            self.draw_info = uniform_buffer(
                device,
                "ackee meshlet draws",
                self.draw_info_stride * u64::from(self.draw_info_capacity),
            );
            moved = true;
        }
        if moved {
            self.built_for.buffers = self.built_for.buffers.wrapping_add(1);
            self.cull_group = None;
            self.draw_group = None;
        }
    }

    /// Makes the bind groups, if what they were made for has moved.
    pub fn ensure_groups(
        &mut self,
        device: &wgpu::Device,
        arena: &GeometryArena,
        objects: &crate::gpu_scene::ObjectBuffers,
        pyramid: Option<&wgpu::TextureView>,
        pyramid_generation: u64,
    ) {
        let wanted = BuiltFor {
            arena_generation: arena.generation(),
            objects_generation: objects.generation(),
            buffers: self.built_for.buffers,
            pyramid: pyramid_generation,
        };
        if self.cull_group.is_some() && self.built_for == wanted {
            return;
        }
        self.built_for = wanted;
        fn entire(buffer: &wgpu::Buffer) -> wgpu::BindingResource<'_> {
            buffer.as_entire_binding()
        }
        self.cull_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee meshlet cull"),
            layout: &self.cull_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.cull_uniform,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<CullUniform>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: entire(&self.instances),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: entire(objects.buffer()),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: entire(arena.meshlet_buffer()),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: entire(&self.visible),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: entire(&self.draws),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: entire(&self.scratch),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: entire(&self.control),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(
                        pyramid.unwrap_or(&self.empty_pyramid),
                    ),
                },
            ],
        }));
        self.draw_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee meshlet draw"),
            layout: &self.draw_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.draw_info,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<DrawInfo>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: entire(&self.visible),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: entire(&self.instances),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: entire(arena.meshlet_buffer()),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: entire(arena.meshlet_vertex_buffer()),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: entire(arena.meshlet_triangle_buffer()),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: entire(arena.vertex_buffer()),
                },
            ],
        }));
    }

    /// Records the frustum and cone culling: the instance pass, then the meshlet pass over
    /// whatever it left, dispatched from the count the GPU itself wrote.
    pub fn record_cull(&self, encoder: &mut wgpu::CommandEncoder, frame: &MeshletFrame) {
        let Some(group) = self.cull_group.as_ref().filter(|_| !frame.is_empty()) else {
            return;
        };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee meshlet cull"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.instance_cull);
        pass.set_bind_group(0, group, &[0]);
        pass.dispatch_workgroups(frame.instance_groups, 1, 1);
        pass.set_pipeline(&self.meshlet_cull);
        pass.dispatch_workgroups_indirect(&self.control, 0);
    }

    /// Records the deferred pass: the meshlets the depth pyramid rejected, tested again now
    /// that it holds this frame's own depth.
    pub fn record_deferred(&self, encoder: &mut wgpu::CommandEncoder, frame: &MeshletFrame) {
        let Some(group) = self.cull_group.as_ref().filter(|_| !frame.is_empty()) else {
            return;
        };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee deferred meshlet cull"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.deferred_cull);
        pass.set_bind_group(
            0,
            group,
            &[u32::try_from(self.cull_stride).expect("the uniform is small")],
        );
        // Word 3 is where the meshlet pass counted the workgroups this one needs.
        pass.dispatch_workgroups_indirect(&self.control, 12);
    }

    /// Draws one bucket in one phase. The caller has already bound the frame and the bucket's
    /// material, and set the pipeline.
    pub fn draw_bucket(&self, pass: &mut wgpu::RenderPass<'_>, entry: u32) {
        let Some(group) = self.draw_group.as_ref() else {
            return;
        };
        let offset = u32::try_from(u64::from(entry) * self.draw_info_stride)
            .expect("the draw info buffer is small");
        pass.set_bind_group(3, group, &[offset]);
        pass.draw_indirect(&self.draws, u64::from(entry) * DRAW_ARGS_BYTES);
    }

    /// Copies the counters into the staging buffer, at the end of a frame.
    pub fn record_readback(&self, encoder: &mut wgpu::CommandEncoder) {
        if self.readback_state == ReadbackState::Idle {
            encoder.copy_buffer_to_buffer(&self.control, 0, &self.readback, 0, CONTROL_WORDS * 4);
        }
    }

    /// Asks for the copy to be mapped, once the frame that made it has been submitted.
    pub fn start_readback(&mut self) {
        if self.readback_state != ReadbackState::Idle {
            return;
        }
        self.readback_state = ReadbackState::Mapping;
        let ready = self.readback_ready.clone();
        ready.store(false, std::sync::atomic::Ordering::Release);
        self.readback
            .map_async(wgpu::MapMode::Read, .., move |result| {
                ready.store(result.is_ok(), std::sync::atomic::Ordering::Release);
            });
    }

    /// Takes whatever the last copy holds, without waiting for one that hasn't arrived.
    fn poll_counts(&mut self, device: &wgpu::Device) {
        if self.readback_state != ReadbackState::Mapping {
            return;
        }
        let _ = device.poll(wgpu::PollType::Poll);
        if !self
            .readback_ready
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return;
        }
        {
            let Ok(view) = self.readback.get_mapped_range(..) else {
                return;
            };
            let words: &[u32] = bytemuck::cast_slice(&view);
            self.counts = MeshletCounts {
                visible: words[CONTROL_VISIBLE],
                occluded: words[CONTROL_OCCLUDED],
            };
        }
        self.readback.unmap();
        self.readback_state = ReadbackState::Idle;
    }
}

/// What a culling pass is told about the view it is culling for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MeshletView<'a> {
    pub frustum: Frustum,
    pub view_proj: Mat4,
    pub camera: Vec3,
    /// Off for a shadow view, whose "camera" is a direction rather than a point.
    pub cone_culling: bool,
    /// The depth pyramid to test against, and what it was rendered with.
    pub pyramid: Option<&'a MeshletPyramid>,
    /// Draw what the pyramid culled instead of what it kept (the Occlusion debug view).
    pub show_occluded: bool,
}

/// A depth pyramid a cull tests against.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MeshletPyramid {
    pub size: [f32; 2],
    pub levels: u32,
    pub view_proj: Mat4,
}

fn storage_buffer(device: &wgpu::Device, label: &'static str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(16),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn uniform_buffer(device: &wgpu::Device, label: &'static str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(16),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn indirect_buffer(device: &wgpu::Device, entries: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee meshlet indirect draws"),
        size: (u64::from(entries) * DRAW_ARGS_BYTES).max(DRAW_ARGS_BYTES),
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::INDIRECT
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn control_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee meshlet control"),
        size: CONTROL_WORDS * 4,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::INDIRECT
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

fn cull_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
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
        label: Some("ackee meshlet cull"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: None,
                },
                count: None,
            },
            storage(1, true),
            storage(2, true),
            storage(3, true),
            storage(4, false),
            storage(5, false),
            storage(6, false),
            storage(7, false),
            wgpu::BindGroupLayoutEntry {
                binding: 8,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    })
}

fn draw_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let storage = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee meshlet draw"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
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
            storage(5),
            storage(6),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shaders read these as flat arrays and structs; a stride that disagreed would draw
    /// one meshlet's triangles with another's vertices, which is exactly the kind of mistake
    /// that only shows up as a flicker in one corner of one scene.
    #[test]
    fn the_gpu_structs_are_the_size_the_shaders_read() {
        assert_eq!(size_of::<MeshletGpu>(), 48);
        assert_eq!(size_of::<InstanceGpu>(), 64);
        // wgpu reads the first sixteen bytes of these as its own draw arguments.
        assert_eq!(size_of::<DrawArgs>(), DRAW_ARGS_BYTES as usize);
        assert_eq!(size_of::<wgpu::util::DrawIndirectArgs>(), 16);
        // The cull uniform is std140-shaped: six planes, three vec4s, then a matrix.
        assert_eq!(size_of::<CullUniform>(), 96 + 48 + 64);
        assert_eq!(
            MAX_TRIANGLES as usize,
            ackee_asset::meshlets::MESHLET_MAX_TRIANGLES,
            "a draw covers exactly what a meshlet can hold"
        );
    }

    /// The control buffer is read three ways: as two indirect dispatches and as counters. The
    /// words each of them lives at must not overlap.
    #[test]
    fn the_control_words_do_not_overlap() {
        // Dispatch arguments are three words each, and wgpu reads them at a four-byte-aligned
        // offset: word 0 and word 3.
        assert_eq!(
            CONTROL_VISIBLE, 7,
            "past both dispatches and the deferred count"
        );
        assert!(CONTROL_OCCLUDED > CONTROL_VISIBLE);
        assert_eq!(CONTROL_WORDS as usize, CONTROL_OCCLUDED + 1);
    }
}
