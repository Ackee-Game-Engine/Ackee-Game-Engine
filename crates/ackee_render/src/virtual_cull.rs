//! Picking a frame's cut of the cluster DAGs on the GPU: the passes, their buffers, and the
//! counters they come back with.
//!
//! The rule is [`crate::virtual_geometry_cpu`]'s, and `virtual_cull.wgsl` is where it runs. This
//! is the plumbing around it — what the CPU has to say about a view, how the waves are chained
//! together, and how the page requests get back.
//!
//! # Waves, not levels
//!
//! A DAG's levels are ragged: a group that could not be simplified carries its clusters up
//! unchanged, so a "level" is not a number every cluster agrees on. The traversal therefore
//! walks in **waves** — wave 0 is the roots, wave *k+1* is whatever wave *k* expanded into —
//! and each wave is one indirect dispatch whose workgroup count the wave before it wrote. A
//! wave that expanded nothing dispatches nothing, so a scene of coarse clusters costs the
//! waves it uses and not the waves the deepest asset has.
//!
//! # One buffer where there should be four
//!
//! A compute stage is only promised eight storage buffers on the Full tier
//! ([`crate::RenderCaps`]), and this pass wants twelve things. So the candidate waves and the
//! two rasterizer bins share one buffer in blocks, and the counters, the page requests and the
//! per-group claims share another. The offsets are in the uniform; the blocks never overlap.

use ackee_core::math::{Mat4, Vec3};
use bytemuck::{Pod, Zeroable};

use crate::gpu_scene::Frustum;

/// Threads per workgroup. Must match `VG_WORKGROUP` in `virtual_cull.wgsl`.
const CULL_WORKGROUP: u32 = 64;

/// Waves a traversal may take. A wave at least descends one DAG level, and a DAG of 32 levels
/// is a mesh of more triangles than a machine holds; the cap is here so a header that claimed
/// otherwise could not spin.
pub(crate) const MAX_WAVES: u32 = 32;

/// Control words each view has. Must match the `VG_CONTROL_*` constants in `virtual_cull.wgsl`.
const CONTROL_REQUESTS: u32 = 0;
const CONTROL_HARDWARE: u32 = 1;
const CONTROL_SOFTWARE: u32 = 2;
const CONTROL_DRAWN: u32 = 3;
const CONTROL_WANTED: u32 = 4;
const CONTROL_OVERFLOW: u32 = 5;
/// Clusters in the material bin (Phase 86a).
const CONTROL_MATERIAL: u32 = 6;
const CONTROL_WAVE: u32 = 8;
const CONTROL_GROUPS: u32 = CONTROL_WAVE + MAX_WAVES;
const CONTROL_WORDS: u32 = CONTROL_GROUPS + MAX_WAVES;

/// Views one frame culls for at most: the camera and the shadow cascades.
const MAX_VIEWS: u32 = 8;

/// Page requests one frame can make. Past that the request is dropped; the page is asked for
/// again next frame, because the cluster that wanted it is still drawn coarse.
pub(crate) const MAX_REQUESTS: u32 = 4096;

/// One virtual model the frame offers. Must match `VirtualInstance` in
/// `common/virtual_geometry.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct InstanceGpu {
    bounds_min: [f32; 4],
    bounds_max: [f32; 4],
    /// x: the object index, y: its first root in the child array, z: how many roots, w: where
    /// its claims start.
    data: [u32; 4],
    /// x: the asset, y: its first page-table entry, z: its first group, w: the material
    /// bucket its first slot's pixels are shaded in.
    asset: [u32; 4],
    /// The material bucket of each material slot, two 16-bit halves a word.
    buckets: [u32; 4],
    /// A bit per material slot: cut out, two-sided, swaying, casting no shadow.
    slots: [u32; 4],
}

/// Rasterizer bins a view's cut is sorted into: the hardware bin, the software bin (small
/// clusters), and the material bin (Phase 86a) -- the clusters of a cut-out or two-sided
/// material, drawn a material at a time with it bound.
pub(crate) const BINS: u32 = 3;

/// What a culling pass is told about the view and the wave. Must match `VirtualCull` in
/// `virtual_cull.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CullUniform {
    planes: [[f32; 4]; 6],
    camera: [f32; 4],
    counts: [u32; 4],
    limits: [f32; 4],
    offsets: [u32; 4],
    flags: [u32; 4],
    pyramid: [f32; 4],
    blocks: [u32; 4],
    pyramid_view_proj: [[f32; 4]; 4],
    wind: [f32; 4],
    wind_time: [f32; 4],
}

/// What a virtual model's material slots say to the traversal and the raster: a bit per slot
/// (Phase 86).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SlotFlags {
    /// Cut out by its alpha (a masked material): drawn in the material bin, alpha-tested.
    pub masked: u32,
    /// Drawn from both sides: the material bin in a camera view, and no cone test.
    pub two_sided: u32,
    /// Leans in the wind (`MaterialDesc::sway`).
    pub sway: u32,
    /// Casts no shadow (`MaterialDesc::cast_shadows` off).
    pub no_shadow: u32,
}

impl SlotFlags {
    fn packed(self) -> [u32; 4] {
        [self.masked, self.two_sided, self.sway, self.no_shadow]
    }
}

/// The frame's wind as the traversal and the raster lean a swaying material by (Phase 86b).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct VirtualWind {
    /// `WindFrame::packed`: the direction's x and z, the speed, the gust.
    pub wind: [f32; 4],
    /// This frame's sway time and last frame's.
    pub seconds: f32,
    pub previous_seconds: f32,
    /// `SWAY_AMPLITUDE`.
    pub amplitude: f32,
}

/// One virtual model, as the frame's builder is handed it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct VirtualDraw {
    /// The object whose model matrix places it, in the frame's object buffer.
    pub object: u32,
    pub bounds: crate::gpu_scene::Aabb,
    pub asset: u32,
    pub group_offset: u32,
    /// The frame's material bucket of each of the model's material slots, two to a word.
    pub buckets: [u32; 4],
    /// What its slots are.
    pub slots: SlotFlags,
    pub group_count: u32,
    pub page_offset: u32,
    pub root_offset: u32,
    pub root_count: u32,
}

/// What a view asks of the traversal.
#[derive(Debug, Clone, Copy)]
pub(crate) struct VirtualView {
    pub frustum: Frustum,
    pub camera: Vec3,
    /// Pixels one world unit covers at one unit from the camera.
    pub pixels_per_unit: f32,
    /// The screen error a cluster is allowed, in pixels.
    pub error: f32,
    /// Whether the normal cone may cull: off for a shadow view, whose caster is drawn from
    /// both sides.
    pub cone_culling: bool,
    /// Whether the projection is perspective. A shadow cascade's is orthographic, where an
    /// error covers the same number of texels wherever it is.
    pub perspective: bool,
    /// Whether this view's misses turn into page requests. Only the camera's do: a shadow
    /// cascade wanting a page it has not got should draw a coarser cluster, not pull the
    /// streamer away from what is on the screen.
    pub requests_pages: bool,
    /// Whether this is a shadow view: both faces of everything are drawn, so only a cut-out
    /// slot needs the material bin, and a slot that casts no shadow is left out.
    pub shadow: bool,
}

/// The depth pyramid a view's occlusion test reads.
#[derive(Debug, Clone, Copy)]
pub(crate) struct VirtualPyramid {
    pub size: [f32; 2],
    pub levels: u32,
    pub view_proj: Mat4,
}

/// What one frame's traversal came to, handed from the preparation to the recording.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct VirtualFrame {
    /// Virtual models offered.
    pub instances: u32,
    /// Waves to walk, which is the deepest DAG in the frame.
    pub waves: u32,
    /// Views culled for.
    pub views: u32,
}

impl VirtualFrame {
    pub fn is_empty(&self) -> bool {
        self.instances == 0 || self.views == 0
    }
}

/// The counters one view's traversal reported, read back a frame or two late.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct VirtualCounts {
    /// Clusters the cut came to.
    pub drawn: u32,
    /// Of those, the ones drawn coarse because a child's page had not arrived.
    pub wanted: u32,
    /// Clusters in each rasterizer bin.
    pub hardware: u32,
    pub software: u32,
    /// Clusters of a cut-out or two-sided material, in the camera's material bin.
    pub material: u32,
    /// Appends that found their buffer full, which is what makes the buffers grow.
    pub overflow: u32,
    /// Clusters the shadow views' cuts came to, summed over the cascades.
    pub shadow: u32,
}

/// Everything the traversal owns between frames.
#[derive(Debug)]
pub(crate) struct VirtualCuller {
    layout: wgpu::BindGroupLayout,
    instance_cull: wgpu::ComputePipeline,
    traverse: wgpu::ComputePipeline,

    instances: wgpu::Buffer,
    instance_capacity: u32,
    /// The candidate waves and the two visible bins.
    lists: wgpu::Buffer,
    list_capacity: u32,
    /// Candidates one wave block holds.
    wave_capacity: u32,
    /// Entries one rasterizer bin holds.
    bin_capacity: u32,
    /// Counters, requests and claims.
    control: wgpu::Buffer,
    control_capacity: u32,
    claim_base: u32,
    claim_words: u32,
    /// The arguments each wave's dispatch is issued with, copied in from the counters.
    dispatch: wgpu::Buffer,
    dispatch_capacity: u32,
    /// One entry per view and wave, bound with a dynamic offset.
    uniform: wgpu::Buffer,
    uniform_stride: u64,
    uniform_capacity: u32,

    readback: wgpu::Buffer,
    readback_state: ReadbackState,
    /// Whether the readback is waited for rather than polled; see `poll`.
    wait_for_requests: bool,
    readback_ready: std::sync::Arc<std::sync::atomic::AtomicBool>,
    counts: VirtualCounts,
    /// The pages the last readback asked for, as (asset, page).
    requests: Vec<(u32, u32)>,
    /// Counts up by [`MAX_VIEWS`] every frame, so each view of each frame has a tag of its own
    /// and a claim never has to be cleared.
    tag: u32,
    /// Views the buffers were last laid out for, which the offsets are relative to.
    views: u32,
    /// Bumped whenever a buffer moves, so a bind group built against the old one is rebuilt.
    generation: u64,

    group: Option<wgpu::BindGroup>,
    built_for: BuiltFor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct BuiltFor {
    resident: u64,
    objects: u64,
    buffers: u64,
    pyramid: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadbackState {
    Idle,
    Mapping,
}

impl VirtualCuller {
    pub fn new(
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let layout = cull_layout(device);
        let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let uniform_stride = (size_of::<CullUniform>() as u64).div_ceil(alignment) * alignment;
        let pipeline = |entry: &str, label: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(
                    &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some(label),
                        bind_group_layouts: &[Some(&layout)],
                        immediate_size: 0,
                    }),
                ),
                module: shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache,
            })
        };
        let uniform_capacity = MAX_WAVES;
        Self {
            instance_cull: pipeline("cs_vg_instance_cull", "ackee virtual instance cull"),
            traverse: pipeline("cs_vg_traverse", "ackee virtual traverse"),
            instances: storage(
                device,
                "ackee virtual instances",
                64 * size_of::<InstanceGpu>() as u64,
            ),
            instance_capacity: 64,
            lists: storage(device, "ackee virtual lists", 8 * 4096),
            list_capacity: 4096,
            wave_capacity: 1024,
            bin_capacity: 1024,
            control: control_buffer(device, CONTROL_WORDS + MAX_REQUESTS * 2 + 1024),
            control_capacity: CONTROL_WORDS + MAX_REQUESTS * 2 + 1024,
            claim_base: CONTROL_WORDS + MAX_REQUESTS * 2,
            claim_words: 1024,
            dispatch: dispatch_buffer(device, MAX_WAVES),
            dispatch_capacity: MAX_WAVES,
            uniform: uniform_buffer(
                device,
                "ackee virtual cull",
                uniform_stride * u64::from(uniform_capacity),
            ),
            uniform_stride,
            uniform_capacity,
            readback: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee virtual cull readback"),
                size: u64::from(CONTROL_WORDS * MAX_VIEWS + MAX_REQUESTS * 2) * 4,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            readback_state: ReadbackState::Idle,
            wait_for_requests: false,
            readback_ready: std::sync::Arc::default(),
            counts: VirtualCounts::default(),
            requests: Vec::new(),
            tag: 0,
            views: 0,
            generation: 0,
            layout,
            group: None,
            built_for: BuiltFor::default(),
        }
    }

    /// Rebuilds the pipelines from new shader sources (hot reload, a tier change).
    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        *self = Self {
            counts: self.counts,
            ..Self::new(device, shader, cache)
        };
    }

    /// The counters the GPU last reported, and the pages it asked for.
    pub fn counts(&self) -> VirtualCounts {
        self.counts
    }

    pub fn requests(&self) -> &[(u32, u32)] {
        &self.requests
    }

    /// Where a view's hardware and software bins start in the list buffer.
    pub fn bin_offsets(&self, view: u32) -> (u32, u32) {
        let base = self.wave_capacity * 2 * self.views_prepared() + view * self.bin_capacity * BINS;
        (base, base + self.bin_capacity)
    }

    /// Where a view's material bin starts in the list buffer: after its other two.
    pub fn material_bin_offset(&self, view: u32) -> u32 {
        self.bin_offsets(view).0 + self.bin_capacity * 2
    }

    /// Views the buffers were laid out for, which the offsets are relative to.
    fn views_prepared(&self) -> u32 {
        self.views
    }

    /// Lays out the frame: uploads the instances, sizes the buffers and writes the per-wave
    /// parameters.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        draws: &[VirtualDraw],
        views: &[(VirtualView, Option<VirtualPyramid>)],
        waves: u32,
        wind: &VirtualWind,
    ) -> VirtualFrame {
        self.poll(device);
        if draws.is_empty() || views.is_empty() || waves == 0 {
            self.views = 0;
            return VirtualFrame::default();
        }
        self.views = views.len() as u32;
        // A tag per view, not per frame. Sharing one would have the camera claim every group
        // it expands and every shadow cascade then find them taken and draw nothing — which is
        // exactly what happened, and what a scene missing all of its shadows looks like.
        self.tag = self.tag.wrapping_add(MAX_VIEWS).max(MAX_VIEWS);

        let mut claim_offset = 0;
        let instances: Vec<InstanceGpu> = draws
            .iter()
            .map(|draw| {
                let claims = claim_offset;
                claim_offset += draw.group_count;
                InstanceGpu {
                    bounds_min: [draw.bounds.min.x, draw.bounds.min.y, draw.bounds.min.z, 0.0],
                    bounds_max: [draw.bounds.max.x, draw.bounds.max.y, draw.bounds.max.z, 0.0],
                    data: [draw.object, draw.root_offset, draw.root_count, claims],
                    asset: [
                        draw.asset,
                        draw.page_offset,
                        draw.group_offset,
                        draw.buckets[0] & 0xffff,
                    ],
                    buckets: draw.buckets,
                    slots: draw.slots.packed(),
                }
            })
            .collect();
        let waves = waves.min(MAX_WAVES);
        let views_count = views.len() as u32;
        self.grow(
            device,
            instances.len() as u32,
            claim_offset,
            views_count,
            waves,
        );

        queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&instances));
        // Every counter starts at nothing; the claims keep whatever they held, which is a tag
        // from an earlier frame and therefore not this one's.
        let control: Vec<u32> = vec![0; (CONTROL_WORDS * views_count) as usize];
        queue.write_buffer(&self.control, 0, bytemuck::cast_slice(&control));
        let dispatch: Vec<u32> = (0..views_count * MAX_WAVES)
            .flat_map(|_| [0, 1, 1])
            .collect();
        queue.write_buffer(&self.dispatch, 0, bytemuck::cast_slice(&dispatch));

        let mut uniforms =
            vec![0u8; (views_count * MAX_WAVES) as usize * self.uniform_stride as usize];
        for (index, (view, pyramid)) in views.iter().enumerate() {
            let index = index as u32;
            let (hardware, software) = self.bin_offsets(index);
            for wave in 0..MAX_WAVES {
                let uniform = CullUniform {
                    planes: view.frustum.planes().map(|p| p.to_array()),
                    camera: [
                        view.camera.x,
                        view.camera.y,
                        view.camera.z,
                        view.pixels_per_unit,
                    ],
                    counts: [
                        instances.len() as u32,
                        wave,
                        self.wave_capacity,
                        u32::from(view.cone_culling),
                    ],
                    limits: [
                        view.error.max(1e-3),
                        SOFTWARE_RASTER_PIXELS,
                        f32::from(u8::from(view.perspective)),
                        0.0,
                    ],
                    offsets: [
                        index * CONTROL_WORDS,
                        index * self.wave_capacity * 2,
                        hardware,
                        software,
                    ],
                    flags: [
                        self.tag + index,
                        u32::from(pyramid.is_some()),
                        u32::from(view.requests_pages),
                        self.bin_capacity,
                    ],
                    pyramid: pyramid
                        .map_or([0.0; 4], |p| [p.size[0], p.size[1], p.levels as f32, 0.0]),
                    blocks: [
                        CONTROL_WORDS * views_count,
                        MAX_REQUESTS,
                        self.claim_base,
                        self.material_bin_offset(index),
                    ],
                    pyramid_view_proj: pyramid
                        .map_or(Mat4::IDENTITY, |p| p.view_proj)
                        .to_cols_array_2d(),
                    wind: wind.wind,
                    wind_time: [
                        wind.seconds,
                        wind.amplitude,
                        f32::from(u8::from(view.shadow)),
                        0.0,
                    ],
                };
                let at = (index * MAX_WAVES + wave) as usize * self.uniform_stride as usize;
                uniforms[at..at + size_of::<CullUniform>()]
                    .copy_from_slice(bytemuck::bytes_of(&uniform));
            }
        }
        queue.write_buffer(&self.uniform, 0, &uniforms);

        VirtualFrame {
            instances: instances.len() as u32,
            waves,
            views: views_count,
        }
    }

    /// Records the traversal: the instance cull, then a dispatch per wave and view.
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder, frame: &VirtualFrame) {
        let Some(group) = self.group.as_ref() else {
            return;
        };
        if frame.is_empty() {
            return;
        }
        for view in 0..frame.views {
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("ackee virtual instance cull"),
                    timestamp_writes: crate::gpu_timing::stamp().compute(),
                });
                pass.set_pipeline(&self.instance_cull);
                pass.set_bind_group(0, group, &[self.uniform_offset(view, 0)]);
                pass.dispatch_workgroups(frame.instances.div_ceil(CULL_WORKGROUP), 1, 1);
            }
            for wave in 0..frame.waves {
                // The wave before this one counted the workgroups it needs. A buffer a pass
                // writes cannot also be what it dispatches from, so the count is copied into
                // the indirect buffer between the two passes: four bytes and no barrier of its
                // own.
                let from = u64::from(view * CONTROL_WORDS + CONTROL_GROUPS + wave) * 4;
                let into = u64::from(view * MAX_WAVES + wave) * 12;
                encoder.copy_buffer_to_buffer(&self.control, from, &self.dispatch, into, 4);
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("ackee virtual traverse"),
                    timestamp_writes: crate::gpu_timing::stamp().compute(),
                });
                pass.set_pipeline(&self.traverse);
                pass.set_bind_group(0, group, &[self.uniform_offset(view, wave)]);
                pass.dispatch_workgroups_indirect(&self.dispatch, into);
            }
        }
    }

    fn uniform_offset(&self, view: u32, wave: u32) -> u32 {
        ((view * MAX_WAVES + wave) as u64 * self.uniform_stride) as u32
    }

    /// Copies the counters and the requests out, at the end of a frame.
    pub fn record_readback(&self, encoder: &mut wgpu::CommandEncoder) {
        if self.readback_state == ReadbackState::Idle {
            encoder.copy_buffer_to_buffer(
                &self.control,
                0,
                &self.readback,
                0,
                u64::from(CONTROL_WORDS * self.views.max(1) + MAX_REQUESTS * 2) * 4,
            );
        }
    }

    /// Whether [`VirtualCuller::prepare`] waits for the previous frame's request readback
    /// rather than taking whatever has arrived. See [`Renderer::set_deterministic_streaming`].
    pub fn set_wait_for_requests(&mut self, wait: bool) {
        self.wait_for_requests = wait;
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

    /// Takes whatever the last copy holds, without waiting for one that has not arrived —
    /// unless [`VirtualCuller::wait_for_requests`] is set, in which case it waits.
    fn poll(&mut self, device: &wgpu::Device) {
        if self.readback_state != ReadbackState::Mapping {
            return;
        }
        let _ = device.poll(wgpu::PollType::Poll);
        // A run that has to reproduce itself cannot take "whatever arrived". Which page
        // requests a frame sees decides which pages are resident on the next one, and that
        // decides the cut — so a readback that lands a frame later on a busy machine is one
        // cluster of one statue drawn coarser, in one run and not the other.
        if self.wait_for_requests {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !self
                .readback_ready
                .load(std::sync::atomic::Ordering::Acquire)
                && std::time::Instant::now() < deadline
            {
                let _ = device.poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(std::time::Duration::from_millis(100)),
                });
            }
        }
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
            // The camera view's block; a shadow view's counts are not what a frame reports.
            self.counts = VirtualCounts {
                drawn: words[CONTROL_DRAWN as usize],
                wanted: words[CONTROL_WANTED as usize],
                hardware: words[CONTROL_HARDWARE as usize],
                software: words[CONTROL_SOFTWARE as usize],
                material: words[CONTROL_MATERIAL as usize],
                overflow: words[CONTROL_OVERFLOW as usize],
                // Every view's counters come back in one copy; the cascades are the rest.
                shadow: (1..self.views)
                    .map(|view| words[(view * CONTROL_WORDS + CONTROL_DRAWN) as usize])
                    .sum(),
            };
            let requests = words[CONTROL_REQUESTS as usize].min(MAX_REQUESTS) as usize;
            let base = (CONTROL_WORDS * self.views.max(1)) as usize;
            self.requests.clear();
            self.requests
                .extend((0..requests).map(|at| (words[base + at * 2], words[base + at * 2 + 1])));
        }
        self.readback.unmap();
        self.readback_state = ReadbackState::Idle;
        // A buffer that filled up costs detail for a frame; it is grown for the next one.
        if self.counts.overflow > 0 {
            self.wave_capacity = (self.wave_capacity * 2).min(MAX_CAPACITY);
            self.bin_capacity = (self.bin_capacity * 2).min(MAX_CAPACITY);
            self.list_capacity = 0;
        }
    }

    /// The bind group, rebuilt when the resident buffers, the objects or the pyramid move.
    #[allow(clippy::too_many_arguments)]
    pub fn ensure_group(
        &mut self,
        device: &wgpu::Device,
        resident: crate::virtual_geometry::VirtualBuffers<'_>,
        resident_generation: u64,
        objects: &crate::gpu_scene::ObjectBuffers,
        pyramid: &wgpu::TextureView,
        pyramid_generation: u64,
        buffers: u64,
    ) {
        let wanted = BuiltFor {
            resident: resident_generation,
            objects: objects.generation(),
            buffers,
            pyramid: pyramid_generation,
        };
        if self.group.is_some() && self.built_for == wanted {
            return;
        }
        self.built_for = wanted;
        fn entire(buffer: &wgpu::Buffer) -> wgpu::BindingResource<'_> {
            buffer.as_entire_binding()
        }
        self.group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee virtual cull"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.uniform,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<CullUniform>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: entire(resident.clusters),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: entire(resident.groups),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: entire(resident.children),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: entire(resident.page_table),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: entire(&self.instances),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: entire(objects.buffer()),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: entire(&self.lists),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: entire(&self.control),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(pyramid),
                },
            ],
        }));
    }

    /// Entries one rasterizer bin holds, which is what a draw strides its bins by.
    pub fn bin_capacity(&self) -> u32 {
        self.bin_capacity
    }

    /// The (instance, cluster) pairs the traversal appended.
    pub fn lists(&self) -> &wgpu::Buffer {
        &self.lists
    }

    /// The instances the frame offered, which a draw reads the object index out of.
    pub fn instances(&self) -> &wgpu::Buffer {
        &self.instances
    }

    /// The control buffer, which holds the counter a draw's instance count is copied from.
    pub fn control(&self) -> &wgpu::Buffer {
        &self.control
    }

    /// Where a view's hardware and software bin counts sit in the control buffer, in bytes.
    pub fn bin_counters(&self, view: u32) -> (u64, u64) {
        (
            u64::from(view * CONTROL_WORDS + CONTROL_HARDWARE) * 4,
            u64::from(view * CONTROL_WORDS + CONTROL_SOFTWARE) * 4,
        )
    }

    /// Where a view's material bin count sits in the control buffer, in bytes.
    pub fn material_counter(&self, view: u32) -> u64 {
        u64::from(view * CONTROL_WORDS + CONTROL_MATERIAL) * 4
    }

    /// Reads the clusters the last recorded frame selected, waiting for the GPU.
    ///
    /// For the tests that check the traversal against its mirror, and for the tools. Nothing in
    /// a frame does this: it blocks, which is the one thing a renderer must not do.
    pub fn read_visible(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Vec<(u32, u32)> {
        if self.views == 0 {
            return Vec::new();
        }
        let (hardware, software) = self.bin_offsets(0);
        let counts = u64::from(CONTROL_WORDS) * 4;
        let bins = u64::from(self.bin_capacity) * u64::from(BINS) * 8;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee virtual visible readback"),
            size: counts + bins,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ackee virtual visible readback"),
        });
        encoder.copy_buffer_to_buffer(&self.control, 0, &staging, 0, counts);
        encoder.copy_buffer_to_buffer(
            &self.lists,
            u64::from(hardware) * 8,
            &staging,
            counts,
            u64::from(self.bin_capacity) * 8,
        );
        encoder.copy_buffer_to_buffer(
            &self.lists,
            u64::from(software) * 8,
            &staging,
            counts + u64::from(self.bin_capacity) * 8,
            u64::from(self.bin_capacity) * 8,
        );
        encoder.copy_buffer_to_buffer(
            &self.lists,
            u64::from(self.material_bin_offset(0)) * 8,
            &staging,
            counts + u64::from(self.bin_capacity) * 16,
            u64::from(self.bin_capacity) * 8,
        );
        queue.submit([encoder.finish()]);
        let ready = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = ready.clone();
        staging.map_async(wgpu::MapMode::Read, .., move |result| {
            done.store(result.is_ok(), std::sync::atomic::Ordering::Release);
        });
        // Waiting is the point: this is a tool, not a frame.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !ready.load(std::sync::atomic::Ordering::Acquire) {
            let _ = device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_millis(100)),
            });
            if std::time::Instant::now() >= deadline {
                return Vec::new();
            }
        }
        let mut visible = Vec::new();
        {
            let Ok(view) = staging.get_mapped_range(..) else {
                return visible;
            };
            let words: &[u32] = bytemuck::cast_slice(&view);
            let base = CONTROL_WORDS as usize;
            for (bin, counter) in [
                (0usize, CONTROL_HARDWARE as usize),
                (1, CONTROL_SOFTWARE as usize),
                (2, CONTROL_MATERIAL as usize),
            ] {
                let count = words[counter].min(self.bin_capacity) as usize;
                let at = base + bin * self.bin_capacity as usize * 2;
                visible.extend(
                    (0..count).map(|entry| (words[at + entry * 2], words[at + entry * 2 + 1])),
                );
            }
        }
        staging.unmap();
        visible
    }

    /// Bumped whenever a buffer moves, so a bind group built against the old one is rebuilt.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Reallocates whatever this frame does not fit in.
    fn grow(
        &mut self,
        device: &wgpu::Device,
        instances: u32,
        claims: u32,
        views: u32,
        _waves: u32,
    ) {
        let mut moved = false;
        if instances > self.instance_capacity {
            self.instance_capacity = instances.next_power_of_two();
            self.instances = storage(
                device,
                "ackee virtual instances",
                u64::from(self.instance_capacity) * size_of::<InstanceGpu>() as u64,
            );
            moved = true;
        }
        let lists = self.wave_capacity * 2 * views + self.bin_capacity * BINS * views;
        if lists > self.list_capacity {
            self.list_capacity = lists;
            self.lists = storage(
                device,
                "ackee virtual lists",
                u64::from(self.list_capacity) * 8,
            );
            moved = true;
        }
        let control = CONTROL_WORDS * views + MAX_REQUESTS * 2 + claims.max(1);
        if control > self.control_capacity {
            self.control_capacity = control.next_power_of_two();
            self.control = control_buffer(device, self.control_capacity);
            moved = true;
        }
        self.claim_base = CONTROL_WORDS * views + MAX_REQUESTS * 2;
        self.claim_words = claims;
        if views * MAX_WAVES > self.dispatch_capacity {
            self.dispatch_capacity = views * MAX_WAVES;
            self.dispatch = dispatch_buffer(device, self.dispatch_capacity);
            moved = true;
        }
        if views * MAX_WAVES > self.uniform_capacity {
            self.uniform_capacity = views * MAX_WAVES;
            self.uniform = uniform_buffer(
                device,
                "ackee virtual cull",
                self.uniform_stride * u64::from(self.uniform_capacity),
            );
            moved = true;
        }
        if moved {
            self.generation += 1;
            self.group = None;
        }
    }
}

/// The screen radius in pixels below which a cluster goes to the software rasterizer. Must
/// match nothing but the measurements: a cluster smaller than this covers so few pixels that
/// the fixed-function setup costs more than rasterizing it by hand.
const SOFTWARE_RASTER_PIXELS: f32 = 32.0;

/// The most a wave block or a rasterizer bin grows to, so a frame that asks for everything
/// cannot ask for a gigabyte.
const MAX_CAPACITY: u32 = 1 << 21;

fn storage(device: &wgpu::Device, label: &'static str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(4),
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

fn control_buffer(device: &wgpu::Device, words: u32) -> wgpu::Buffer {
    storage(device, "ackee virtual control", u64::from(words) * 4)
}

fn uniform_buffer(device: &wgpu::Device, label: &'static str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(256),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn dispatch_buffer(device: &wgpu::Device, triples: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee virtual dispatch"),
        size: u64::from(triples) * 12,
        usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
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
        label: Some("ackee virtual cull"),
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
            storage(4, true),
            storage(5, true),
            storage(6, true),
            storage(7, false),
            storage(8, false),
            wgpu::BindGroupLayoutEntry {
                binding: 9,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gpu_structs_are_the_size_the_shaders_read() {
        assert_eq!(size_of::<InstanceGpu>(), 96);
        assert_eq!(size_of::<CullUniform>(), 304);
        assert_eq!(size_of::<InstanceGpu>() % 16, 0);
    }

    /// The control words do not overlap: a counter written over a wave's count would make a
    /// dispatch the wrong size, which is the kind of mistake that shows up as a frame missing
    /// a statue rather than as an error.
    #[test]
    fn the_control_words_do_not_overlap() {
        let singles = [
            CONTROL_REQUESTS,
            CONTROL_HARDWARE,
            CONTROL_SOFTWARE,
            CONTROL_DRAWN,
            CONTROL_WANTED,
            CONTROL_OVERFLOW,
            CONTROL_MATERIAL,
        ];
        let mut all: Vec<u32> = singles.to_vec();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), singles.len());
        assert!(singles.iter().all(|&word| word < CONTROL_WAVE));
        assert_eq!(CONTROL_GROUPS, CONTROL_WAVE + MAX_WAVES);
        assert_eq!(CONTROL_WORDS, CONTROL_GROUPS + MAX_WAVES);
    }
}
