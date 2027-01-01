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
//!
//! # Two ways to draw a bin
//!
//! The raster and the shadow cascades draw their bins one of two ways, by
//! [`RasterPath`]: as an indirect draw of a fixed 124 triangles a cluster through a vertex
//! shader (`virtual_raster.wgsl`), which every device can, or with one mesh workgroup a cluster
//! (`virtual_mesh.wgsl`), where the device has mesh shaders — optionally behind a task stage.
//! Both write the same visibility buffer. The mesh path's arguments are a grid rather than a
//! count, because a bin can hold more clusters than one dimension of a dispatch may launch:
//! `cs_vg_mesh_args` turns each bin's count into rows once a frame, after the traversal.

use bytemuck::{Pod, Zeroable};

use std::collections::HashMap;

use crate::renderer::Material;
use crate::shared_pool::PoolSnapshot;
use crate::virtual_cull::{BINS, VirtualWind};
use crate::virtual_geometry::RasterPath;
use ackee_core::Handle;
use ackee_core::math::Mat4;

/// The visibility buffer's format: the packed cluster and triangle, and the instance.
pub(crate) const VISIBILITY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Uint;

/// Triangles a draw covers per cluster. Must match `MAX_CLUSTER_TRIANGLES` in
/// `ackee_geometry::dag`, which is also a meshlet's limit.
const MAX_TRIANGLES: u32 = 124;

/// Bytes of one mesh-argument record: the grid's x, y and z, and the clusters it draws.
const MESH_ARGS_BYTES: u64 = 16;

/// The widest row a bin's mesh or task grid is laid out in. Any width at or under the device's
/// per-dimension limit is correct; this one keeps a bin of a million clusters to a few dozen
/// rows, and is a power of two so a slot is a shift and an add on the hardware that cares.
const MAX_GRID_WIDTH: u32 = 32768;

/// What `cs_vg_mesh_args` lays the bins out by. Must match `VgMeshArgsParams` in
/// `virtual_mesh.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct MeshArgsUniform {
    /// x: bins, y: the mesh grid's width, z: the most clusters a bin holds, w: the most mesh
    /// workgroups one draw may launch.
    mesh: [u32; 4],
    /// x: the task grid's width, y: the most task workgroups one draw may launch.
    task: [u32; 4],
}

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
    /// The frame's wind (`WindFrame::packed`), and x: this frame's sway time, y: last frame's,
    /// z: `SWAY_AMPLITUDE` (Phase 86b).
    wind: [f32; 4],
    wind_time: [f32; 4],
}

/// How a material bucket's clusters are drawn into the visibility buffer and the cascades
/// (Phase 86a): the ones whose material is cut out or two-sided go into the traversal's
/// material bin, which is drawn a bucket at a time with the material bound.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct BucketRaster {
    /// Alpha-tested: the raster and the cascades sample its coverage.
    pub masked: bool,
    /// Drawn from both sides.
    pub two_sided: bool,
    /// The material graph it is drawn with (`GraphId::index`), zero for a template.
    pub graph: u16,
}

impl BucketRaster {
    /// Whether its clusters are in the material bin of a camera view.
    pub fn in_material_bin(self) -> bool {
        self.masked || self.two_sided
    }
}

/// A material graph's virtual geometry pipelines (Phase 86a): its resolve and pre-pass, and a
/// masked graph's raster and cascade, which test its opacity mask.
#[derive(Debug)]
pub(crate) struct VirtualGraphPipelines {
    resolve: wgpu::RenderPipeline,
    motion: wgpu::RenderPipeline,
    /// The camera's raster drawn from the back face culled and from both sides, and the
    /// cascades'.
    masked: Option<([wgpu::RenderPipeline; 2], wgpu::RenderPipeline)>,
}

/// The formats and layouts a pipeline over the visibility buffer is built against, kept for a
/// material graph's pipelines, which are built when the graph is registered.
#[derive(Debug)]
struct PipelineRecipe {
    hdr_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    shadow_format: wgpu::TextureFormat,
    motion_formats: [wgpu::TextureFormat; 4],
    motion_depth_format: wgpu::TextureFormat,
    resolve: wgpu::PipelineLayout,
    motion: wgpu::PipelineLayout,
    material_raster: wgpu::PipelineLayout,
    material_shadow: wgpu::PipelineLayout,
    cache: Option<wgpu::PipelineCache>,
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
    texture: wgpu::Texture,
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
    /// The material bin's raster for a template material (Phase 86a): cut out with back faces
    /// culled, cut out from both sides, and opaque from both sides. The cut-out ones test the
    /// material's alpha; every one of them keeps an appearance override's dither, since a
    /// material bin's discard costs nothing the bin had.
    material_raster: [wgpu::RenderPipeline; 3],
    /// A cut-out template material's cascade.
    material_shadow: wgpu::RenderPipeline,
    /// What a graph's pipelines are built from.
    recipe: PipelineRecipe,
    /// This frame's buckets, as the material bin draws them.
    bucket_rasters: Vec<BucketRaster>,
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
    /// The mesh-shader raster, on a device that has mesh shaders.
    mesh: Option<MeshRaster>,
    /// What this frame draws with ([`VirtualRasterer::set_path`]).
    path: RasterPath,
}

/// Virtual geometry's raster and shadow pipelines through mesh shaders, and the arguments
/// they are launched with.
#[derive(Debug)]
struct MeshRaster {
    /// The raster's bindings again, visible to the mesh and task stages, with the arguments
    /// on the end: a mesh workgroup reads its bin's count to know whether it is past the end.
    layout: wgpu::BindGroupLayout,
    raster: wgpu::RenderPipeline,
    raster_dithered: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
    shadow_dithered: wgpu::RenderPipeline,
    /// The material bin's (Phase 86a), for a template material: as
    /// [`VirtualRasterer::material_raster`] and [`VirtualRasterer::material_shadow`], a mesh
    /// workgroup a cluster. A graph material's bucket takes the vertex ones of its graph.
    material_raster: [wgpu::RenderPipeline; 3],
    material_shadow: wgpu::RenderPipeline,
    /// The raster and shadow pipelines behind a task stage, built the first time a frame asks
    /// for them: most devices never will, and a pipeline DXC compiles costs D3D12's cold start.
    amplified: Option<[wgpu::RenderPipeline; 2]>,
    /// What those are built from.
    recipe: MeshRecipe,
    args_pipeline: wgpu::ComputePipeline,
    args_layout: wgpu::BindGroupLayout,
    args_uniform: wgpu::Buffer,
    /// Two records a (view, bin): the mesh path's grid and the task path's, each with the
    /// clusters it draws in `w`.
    args: wgpu::Buffer,
    args_capacity: u32,
    /// Bins the arguments were laid out for this frame.
    bins: u32,
    group: Option<wgpu::BindGroup>,
    args_group: Option<wgpu::BindGroup>,
    /// The grids' row widths, and the most workgroups one draw may launch, from the device's
    /// limits.
    width: u32,
    task_width: u32,
    total: u32,
    task_total: u32,
}

/// What the task pipelines are built from, kept for when a frame first asks for them.
#[derive(Debug)]
struct MeshRecipe {
    module: wgpu::ShaderModule,
    raster_layout: wgpu::PipelineLayout,
    shadow_layout: wgpu::PipelineLayout,
    /// The same with the material's group, for the material bin.
    material_raster_layout: wgpu::PipelineLayout,
    material_shadow_layout: wgpu::PipelineLayout,
    depth_format: wgpu::TextureFormat,
    shadow_format: wgpu::TextureFormat,
    cache: Option<wgpu::PipelineCache>,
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
    /// `virtual_mesh.wgsl`, on a device with mesh shaders.
    pub mesh_module: Option<&'a wgpu::ShaderModule>,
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
        let motion_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee virtual motion"),
                bind_group_layouts: &[
                    None,
                    Some(shaders.material_layout),
                    None,
                    Some(&motion_layout),
                ],
                immediate_size: 0,
            });
        // The material bin's: the raster's bindings and the material's, which the raster's
        // fragment stage samples a cut-out material's coverage from.
        let material_raster_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee virtual material raster"),
                bind_group_layouts: &[
                    Some(shaders.frame_layout),
                    Some(shaders.material_layout),
                    None,
                    Some(&raster_layout),
                ],
                immediate_size: 0,
            });
        let material_shadow_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee virtual material shadow"),
                bind_group_layouts: &[
                    None,
                    Some(shaders.material_layout),
                    None,
                    Some(&raster_layout),
                ],
                immediate_size: 0,
            });
        let recipe = PipelineRecipe {
            hdr_format: shaders.hdr_format,
            depth_format: shaders.depth_format,
            shadow_format: shaders.shadow_format,
            motion_formats: shaders.motion_formats,
            motion_depth_format: shaders.motion_depth_format,
            resolve: resolve_pipeline_layout,
            motion: motion_pipeline_layout,
            material_raster: material_raster_layout,
            material_shadow: material_shadow_layout,
            cache: cache.cloned(),
        };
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
        let resolve = recipe.resolve_pipeline(device, shaders.module);
        let motion = recipe.motion_pipeline(device, shaders.module);
        let material_raster =
            [(true, false), (true, true), (false, true)].map(|(masked, two_sided)| {
                recipe.material_raster(device, shaders.module, masked, two_sided)
            });
        let material_shadow = recipe.material_shadow(device, shaders.module);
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
        let mesh = shaders
            .mesh_module
            .map(|module| MeshRaster::new(device, shaders, module, cache));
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
            material_raster,
            material_shadow,
            recipe,
            bucket_rasters: Vec::new(),
            raster_group: None,
            resolve_group: None,
            motion_group: None,
            built_for: BuiltFor::default(),
            mesh,
            path: RasterPath::Vertex,
        }
    }

    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: &RasterShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        let (dithered, path) = (self.dithered, self.path);
        let widths = self.mesh.as_ref().map(|mesh| (mesh.width, mesh.task_width));
        *self = Self::new(device, shaders, cache);
        self.dithered = dithered;
        if let (Some(mesh), Some((width, task_width))) = (self.mesh.as_mut(), widths) {
            (mesh.width, mesh.task_width) = (width, task_width);
        }
        self.set_path(device, path);
    }

    /// Sets what this frame draws its bins with, and says what it got: a device without mesh
    /// shaders draws through the vertex path whatever it is asked, and a frame that dithers
    /// draws through the plain mesh path rather than the task one, whose variants do not.
    pub fn set_path(&mut self, device: &wgpu::Device, path: RasterPath) -> RasterPath {
        self.path = match (path, self.mesh.as_mut()) {
            (RasterPath::Vertex, _) | (_, None) => RasterPath::Vertex,
            (RasterPath::Mesh, Some(_)) => RasterPath::Mesh,
            (RasterPath::MeshAmplified, Some(_)) if self.dithered => RasterPath::Mesh,
            (RasterPath::MeshAmplified, Some(mesh)) => {
                mesh.ensure_amplified(device);
                RasterPath::MeshAmplified
            }
        };
        self.path
    }

    /// What the frame draws its bins with.
    pub fn path(&self) -> RasterPath {
        self.path
    }

    /// Lays the mesh and task grids out in rows of `width` workgroups rather than the device's
    /// widest, so a test can make a bin span rows without a scene of a hundred thousand
    /// clusters. `None` puts the device's back.
    pub fn set_mesh_row_width(&mut self, device: &wgpu::Device, width: Option<u32>) {
        if let Some(mesh) = self.mesh.as_mut() {
            mesh.width = width.unwrap_or(u32::MAX).clamp(1, mesh_grid_width(device));
            mesh.task_width = width.unwrap_or(u32::MAX).clamp(1, task_grid_width(device));
        }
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
        // How each material bucket is drawn: the resolve's passes, and the material bin's.
        bucket_rasters: &[BucketRaster],
        // Each view's first hardware-bin entry, its material bin's, and how many a bin holds.
        bins: &[(u32, u32, u32)],
        // What each view draws with. The camera's is never read — the frame uniform carries
        // its matrix — and the cascades' are their own.
        view_projs: &[Mat4],
        // The camera's three, which the motion pass reads out of the same uniform.
        motion: &MotionMatrices,
        wind: &VirtualWind,
        draws: bool,
    ) -> RasterFrame {
        let buckets = bucket_rasters.len() as u32;
        if !draws || buckets == 0 || bins.is_empty() {
            return RasterFrame::default();
        }
        self.bucket_rasters = bucket_rasters.to_vec();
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
        // An entry per view and bin, then one per material bucket for the resolve, then one
        // per view and bucket for the material bin's draws ([`Self::material_entry`]).
        let views = bins.len() as u32;
        let entries = views * BINS + buckets + views * buckets;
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
        let first_material_entry = views * BINS + buckets;
        for entry in 0..entries {
            // A raster or shadow entry's own index is its bin's record in the mesh arguments;
            // a resolve entry's, and a material-bin draw's, is the material bucket it shades.
            let (base, capacity, which, view) = if entry < views * BINS {
                let (view, bin) = (entry / BINS, entry % BINS);
                let (first, material, capacity) = bins[view as usize];
                let base = match bin {
                    2 => material,
                    _ => first + bin * capacity,
                };
                (base, capacity, entry, view)
            } else if entry < first_material_entry {
                (0, 0, entry - views * BINS, 0)
            } else {
                let (view, bucket) = (
                    (entry - first_material_entry) / buckets,
                    (entry - first_material_entry) % buckets,
                );
                let (_, material, capacity) = bins[view as usize];
                (material, capacity, bucket, view)
            };
            // A material-bin draw's entry names its bin's mesh arguments in `z`, as any raster
            // entry does, and its bucket in `w`; a resolve entry's `w` says there is only one
            // bucket.
            let bin = match entry < first_material_entry {
                true => [base, capacity, which, u32::from(buckets == 1)],
                false => [base, capacity, view * BINS + 2, which],
            };
            let uniform = RasterUniform {
                bin,
                screen: [
                    screen.0 as f32,
                    screen.1 as f32,
                    1.0 / screen.0.max(1) as f32,
                    1.0 / screen.1.max(1) as f32,
                ],
                view_proj: view_projs
                    .get(view as usize)
                    .copied()
                    .unwrap_or(Mat4::IDENTITY)
                    .to_cols_array_2d(),
                jittered: motion.jittered.to_cols_array_2d(),
                current: motion.current.to_cols_array_2d(),
                previous: motion.previous.to_cols_array_2d(),
                wind: wind.wind,
                wind_time: [wind.seconds, wind.previous_seconds, wind.amplitude, 0.0],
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
        // The mesh path's grids are the GPU's to write; what it writes them by is laid out
        // here. Only on the mesh paths, so a vertex frame does what it did before they existed.
        if let Some(mesh) = self
            .mesh
            .as_mut()
            .filter(|_| self.path != RasterPath::Vertex)
        {
            mesh.prepare(device, queue, draws_needed, bins[0].2);
        }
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
        let mesh_built = self.mesh.as_ref().is_none_or(|mesh| mesh.group.is_some());
        if self.resolve_group.is_some() && self.built_for == wanted && mesh_built {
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
        if let Some(mesh) = self.mesh.as_ref() {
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
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&self.empty),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: entire(&mesh.args),
                },
            ];
            for (binding, buffer) in [
                (1, resident.clusters),
                (2, resident.pages),
                (3, resident.page_table),
                (4, instances),
                (5, lists),
                (7, objects),
            ] {
                entries.push(wgpu::BindGroupEntry {
                    binding,
                    resource: entire(buffer),
                });
            }
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee virtual mesh raster"),
                layout: &mesh.layout,
                entries: &entries,
            });
            let args_group = mesh.args_group(device);
            let mesh = self.mesh.as_mut().expect("checked above");
            mesh.group = Some(group);
            mesh.args_group = Some(args_group);
        }
    }

    /// Draws every selected cluster into the visibility buffer, clearing the depth the rest of
    /// the frame goes on using.
    ///
    /// `bins` is how many of the traversal's two bins this pipeline draws. One, and the small
    /// clusters are left to the compute rasterizer, which merges its pixels in afterwards; two,
    /// and they are simply a second indirect draw. Which is what keeps the two comparable
    /// rather than alternatives: the same clusters either way, and a test that says so.
    #[allow(clippy::too_many_arguments)]
    pub fn record_raster(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        frame_group: &wgpu::BindGroup,
        bins: u32,
        buckets: &[Handle<Material>],
        materials: &PoolSnapshot<Material>,
        graphs: &HashMap<u16, VirtualGraphPipelines>,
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
            timestamp_writes: crate::gpu_timing::stamp().render(),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, frame_group, &[]);
        if let Some((mesh, mesh_group)) = self.mesh_drawing() {
            let amplified = self.path == RasterPath::MeshAmplified;
            pass.set_pipeline(match (amplified, self.dithered) {
                (true, _) => &mesh.amplified.as_ref().expect("built by set_path")[0],
                (false, true) => &mesh.raster_dithered,
                (false, false) => &mesh.raster,
            });
            for bin in 0..bins.min(2) {
                pass.set_bind_group(3, mesh_group, &[self.uniform_offset(bin)]);
                pass.draw_mesh_tasks_indirect(&mesh.args, mesh_args_offset(bin, amplified));
            }
        } else {
            pass.set_pipeline(self.raster_pipeline());
            for bin in 0..bins.min(2) {
                pass.set_bind_group(3, group, &[self.uniform_offset(bin)]);
                pass.draw_indirect(&self.draw_args, u64::from(bin) * 16);
            }
        }
        self.record_material_bin(&mut pass, 0, buckets, materials, graphs, false);
    }

    /// Draws a view's material bin (Phase 86a): a bucket at a time, each with its material
    /// bound and through the vertex path whatever the other bins drew with, every pass keeping
    /// only its own bucket's clusters. In a cascade only the cut-out buckets have clusters
    /// there, and they test their coverage too.
    fn record_material_bin(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        view: u32,
        buckets: &[Handle<Material>],
        materials: &PoolSnapshot<Material>,
        graphs: &HashMap<u16, VirtualGraphPipelines>,
        shadow: bool,
    ) {
        let Some(group) = self.raster_group.as_ref() else {
            return;
        };
        let mesh = self.mesh_drawing();
        for (bucket, (raster, handle)) in self.bucket_rasters.iter().zip(buckets).enumerate() {
            let drawn = match shadow {
                true => raster.masked,
                false => raster.in_material_bin(),
            };
            if !drawn {
                continue;
            }
            let Some(material) = materials.get(*handle) else {
                continue;
            };
            let graph = graphs.get(&raster.graph).and_then(|g| g.masked.as_ref());
            let offset = self.uniform_offset(self.material_entry(view, bucket as u32));
            // A template's bucket through the mesh raster where the frame draws with it; a
            // graph's through its own vertex pipelines, which are what it builds.
            if let (Some((mesh, mesh_group)), 0) = (mesh, raster.graph) {
                pass.set_pipeline(match (shadow, raster.masked, raster.two_sided) {
                    (true, ..) => &mesh.material_shadow,
                    (false, true, false) => &mesh.material_raster[0],
                    (false, true, true) => &mesh.material_raster[1],
                    (false, false, _) => &mesh.material_raster[2],
                });
                pass.set_bind_group(1, material.bind_group(), &[]);
                pass.set_bind_group(3, mesh_group, &[offset]);
                pass.draw_mesh_tasks_indirect(&mesh.args, mesh_args_offset(view * BINS + 2, false));
                continue;
            }
            let pipeline = match (shadow, raster.masked, raster.two_sided, graph) {
                (true, _, _, Some((_, shadow))) => shadow,
                (true, _, _, None) => &self.material_shadow,
                (false, true, two_sided, Some((rasters, _))) => &rasters[usize::from(two_sided)],
                (false, true, false, None) => &self.material_raster[0],
                (false, true, true, None) => &self.material_raster[1],
                (false, false, _, _) => &self.material_raster[2],
            };
            pass.set_pipeline(pipeline);
            pass.set_bind_group(1, material.bind_group(), &[]);
            pass.set_bind_group(3, group, &[offset]);
            pass.draw_indirect(&self.draw_args, u64::from(view * BINS + 2) * 16);
        }
    }

    /// The uniform entry a view's material-bin draw of `bucket` reads.
    fn material_entry(&self, view: u32, bucket: u32) -> u32 {
        let buckets = self.bucket_rasters.len() as u32;
        self.views * BINS + buckets + view * buckets + bucket
    }

    /// The mesh raster and its bind group, when this frame draws through them.
    fn mesh_drawing(&self) -> Option<(&MeshRaster, &wgpu::BindGroup)> {
        if self.path == RasterPath::Vertex {
            return None;
        }
        let mesh = self.mesh.as_ref()?;
        Some((mesh, mesh.group.as_ref()?))
    }

    /// Shades the visibility buffer, one full-screen pass per material.
    pub fn record_resolve(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame: &RasterFrame,
        frame_group: &wgpu::BindGroup,
        buckets: &[Handle<Material>],
        materials: &PoolSnapshot<Material>,
        graphs: &HashMap<u16, VirtualGraphPipelines>,
    ) {
        let Some(group) = self.resolve_group.as_ref() else {
            return;
        };
        pass.set_bind_group(0, frame_group, &[]);
        for (bucket, handle) in buckets.iter().enumerate().take(frame.buckets as usize) {
            let Some(material) = materials.get(*handle) else {
                continue;
            };
            // A graph material shades through its graph (Phase 86a); a template through the
            // template's resolve, as before.
            pass.set_pipeline(
                self.graph_of(bucket)
                    .and_then(|graph| graphs.get(&graph))
                    .map_or(&self.resolve, |pipelines| &pipelines.resolve),
            );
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
        graphs: &HashMap<u16, VirtualGraphPipelines>,
    ) {
        let Some(group) = self.motion_group.as_ref() else {
            return;
        };
        for (bucket, handle) in buckets.iter().enumerate().take(frame.buckets as usize) {
            let Some(material) = materials.get(*handle) else {
                continue;
            };
            pass.set_pipeline(
                self.graph_of(bucket)
                    .and_then(|graph| graphs.get(&graph))
                    .map_or(&self.motion, |pipelines| &pipelines.motion),
            );
            pass.set_bind_group(1, material.bind_group(), &[]);
            pass.set_bind_group(
                3,
                group,
                &[self.uniform_offset(bucket as u32 + self.views * BINS)],
            );
            pass.draw(0..3, 0..1);
        }
    }

    /// The material graph bucket `bucket` is shaded with, if it is a graph material.
    fn graph_of(&self, bucket: usize) -> Option<u16> {
        self.bucket_rasters
            .get(bucket)
            .map(|raster| raster.graph)
            .filter(|&graph| graph != 0)
    }

    /// Builds a material graph's pipelines over the visibility buffer (Phase 86a): `module` is
    /// `virtual_raster.wgsl` with the graph in it, and `depth_module` the same with
    /// `GRAPH_DEPTH_PASS`, which the pre-pass and a cut-out graph's raster and cascade are built
    /// from, since they bind no frame for the graph to read.
    pub fn graph_pipelines(
        &self,
        device: &wgpu::Device,
        module: &wgpu::ShaderModule,
        depth_module: &wgpu::ShaderModule,
        masked: bool,
    ) -> VirtualGraphPipelines {
        let recipe = &self.recipe;
        VirtualGraphPipelines {
            resolve: recipe.resolve_pipeline(device, module),
            motion: recipe.motion_pipeline(device, depth_module),
            masked: masked.then(|| {
                (
                    [false, true].map(|two_sided| {
                        recipe.material_raster(device, depth_module, true, two_sided)
                    }),
                    recipe.material_shadow(device, depth_module),
                )
            }),
        }
    }

    /// Copies every view's bin counts into its draws' instance counts.
    ///
    /// Recorded once, before any of the passes that issue them and outside the frame graph: a
    /// buffer a pass writes cannot also be what it draws from, and the shadow cascades and the
    /// raster both draw from this one.
    ///
    /// The mesh paths copy the counts into their arguments' `w` instead, and then lay each one
    /// out as a grid in one small compute pass.
    pub fn record_counts(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        control: &wgpu::Buffer,
        counters: &[(u64, u64, u64)],
    ) {
        // The material bin is drawn through the vertex path whichever raster the others take.
        for (view, &(_, _, material)) in counters.iter().enumerate() {
            let at = (view as u64 * u64::from(BINS) + 2) * 16 + 4;
            encoder.copy_buffer_to_buffer(control, material, &self.draw_args, at, 4);
        }
        if let Some((mesh, _)) = self.mesh_drawing() {
            for (view, &(hardware, software, material)) in counters.iter().enumerate() {
                let entry = view as u32 * BINS;
                for (bin, counter) in [
                    (entry, hardware),
                    (entry + 1, software),
                    (entry + 2, material),
                ] {
                    encoder.copy_buffer_to_buffer(
                        control,
                        counter,
                        &mesh.args,
                        mesh_args_offset(bin, false) + 12,
                        4,
                    );
                }
            }
            let Some(args_group) = mesh.args_group.as_ref() else {
                return;
            };
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee virtual mesh arguments"),
                timestamp_writes: crate::gpu_timing::stamp().compute(),
            });
            pass.set_pipeline(&mesh.args_pipeline);
            pass.set_bind_group(2, args_group, &[]);
            pass.dispatch_workgroups(mesh.bins.div_ceil(64), 1, 1);
            return;
        }
        for (view, &(hardware, software, _)) in counters.iter().enumerate() {
            let base = view as u64 * u64::from(BINS) * 16;
            encoder.copy_buffer_to_buffer(control, hardware, &self.draw_args, base + 4, 4);
            encoder.copy_buffer_to_buffer(control, software, &self.draw_args, base + 20, 4);
        }
    }

    /// Draws a shadow view's clusters into the cascade already bound on `pass`, its cut-out
    /// materials' with their coverage tested (Phase 86a).
    pub fn record_shadow(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        view: u32,
        buckets: &[Handle<Material>],
        materials: &PoolSnapshot<Material>,
        graphs: &HashMap<u16, VirtualGraphPipelines>,
    ) {
        let Some(group) = self.raster_group.as_ref() else {
            return;
        };
        if view >= self.views {
            return;
        }
        if let Some((mesh, mesh_group)) = self.mesh_drawing() {
            let amplified = self.path == RasterPath::MeshAmplified;
            pass.set_pipeline(match (amplified, self.dithered) {
                (true, _) => &mesh.amplified.as_ref().expect("built by set_path")[1],
                (false, true) => &mesh.shadow_dithered,
                (false, false) => &mesh.shadow,
            });
            for bin in 0..2 {
                let entry = view * BINS + bin;
                pass.set_bind_group(3, mesh_group, &[self.uniform_offset(entry)]);
                pass.draw_mesh_tasks_indirect(&mesh.args, mesh_args_offset(entry, amplified));
            }
        } else {
            pass.set_pipeline(match self.dithered {
                true => &self.shadow_dithered,
                false => &self.shadow,
            });
            for bin in 0..2 {
                let entry = view * BINS + bin;
                pass.set_bind_group(3, group, &[self.uniform_offset(entry)]);
                pass.draw_indirect(&self.draw_args, u64::from(entry) * 16);
            }
        }
        self.record_material_bin(pass, view, buckets, materials, graphs, true);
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
            // Copied out by `read_visibility`, for the tests that compare the two rasters.
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        self.visibility = Some(Visibility {
            view: texture.create_view(&Default::default()),
            texture,
            size,
        });
        self.raster_group = None;
        self.resolve_group = None;
        self.motion_group = None;
        if let Some(mesh) = self.mesh.as_mut() {
            mesh.group = None;
        }
    }

    /// The visibility buffer as the last frame left it: the packed cluster and triangle and
    /// the instance of every pixel, row by row. Waits for the GPU, so it is for tests only.
    pub fn read_visibility(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Option<(u32, u32, Vec<[u32; 2]>)> {
        let target = self.visibility.as_ref()?;
        let (width, height) = target.size;
        let row = u64::from(width) * 8;
        let padded = row.div_ceil(u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT))
            * u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee visibility readback"),
            size: padded * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ackee visibility readback"),
        });
        encoder.copy_texture_to_buffer(
            target.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded as u32),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the readback");
        let bytes = slice.get_mapped_range().expect("the readback maps");
        let mut ids = Vec::with_capacity((width * height) as usize);
        for y in 0..height as usize {
            let start = y * padded as usize;
            let words: &[u32] = bytemuck::cast_slice(&bytes[start..start + row as usize]);
            ids.extend(words.as_chunks::<2>().0.iter().copied());
        }
        drop(bytes);
        buffer.unmap();
        Some((width, height, ids))
    }
}

impl PipelineRecipe {
    /// The resolve: a full-screen pass per material, shading the visibility buffer.
    fn resolve_pipeline(
        &self,
        device: &wgpu::Device,
        module: &wgpu::ShaderModule,
    ) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee virtual resolve"),
            layout: Some(&self.resolve),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs_vg_resolve"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("fs_vg_resolve"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: self.hdr_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: self.cache.as_ref(),
        })
    }

    /// The pre-pass's: the resolve again, writing depth, velocity and normals. No frame
    /// uniform: see `fs_vg_motion`. What it needs of one is in `RasterUniform`.
    fn motion_pipeline(
        &self,
        device: &wgpu::Device,
        module: &wgpu::ShaderModule,
    ) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee virtual motion"),
            layout: Some(&self.motion),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs_vg_resolve"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: self.motion_depth_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("fs_vg_motion"),
                compilation_options: Default::default(),
                targets: &self.motion_formats.map(|format| {
                    Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })
                }),
            }),
            multiview_mask: None,
            cache: self.cache.as_ref(),
        })
    }

    /// The material bin's raster: a bucket's clusters into the visibility buffer, its coverage
    /// tested where it is cut out, its back faces kept where it is two-sided.
    fn material_raster(
        &self,
        device: &wgpu::Device,
        module: &wgpu::ShaderModule,
        masked: bool,
        two_sided: bool,
    ) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee virtual material raster"),
            layout: Some(&self.material_raster),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs_vg_raster_material"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: (!two_sided).then_some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: self.depth_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some(match masked {
                    true => "fs_vg_raster_masked",
                    false => "fs_vg_raster_two_sided",
                }),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: VISIBILITY_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: self.cache.as_ref(),
        })
    }

    /// A cut-out material's cascade: both faces, depth only, its coverage tested.
    fn material_shadow(
        &self,
        device: &wgpu::Device,
        module: &wgpu::ShaderModule,
    ) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ackee virtual material shadow"),
            layout: Some(&self.material_shadow),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs_vg_shadow_material"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: self.shadow_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("fs_vg_shadow_masked"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: self.cache.as_ref(),
        })
    }
}

/// Where a bin's mesh record (or, `amplified`, its task record) sits in the arguments.
fn mesh_args_offset(bin: u32, amplified: bool) -> u64 {
    (u64::from(bin) * 2 + u64::from(amplified)) * MESH_ARGS_BYTES
}

/// The widest a mesh grid's rows may be on `device`.
fn mesh_grid_width(device: &wgpu::Device) -> u32 {
    device
        .limits()
        .max_mesh_workgroups_per_dimension
        .clamp(1, MAX_GRID_WIDTH)
}

/// The widest a task grid's rows may be on `device`.
fn task_grid_width(device: &wgpu::Device) -> u32 {
    device
        .limits()
        .max_task_workgroups_per_dimension
        .clamp(1, MAX_GRID_WIDTH)
}

impl MeshRaster {
    fn new(
        device: &wgpu::Device,
        shaders: &RasterShaders<'_>,
        module: &wgpu::ShaderModule,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let layout = mesh_bindings(device);
        let raster_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee virtual mesh raster"),
            bind_group_layouts: &[Some(shaders.frame_layout), None, None, Some(&layout)],
            immediate_size: 0,
        });
        let shadow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee virtual mesh shadow"),
            bind_group_layouts: &[None, None, None, Some(&layout)],
            immediate_size: 0,
        });
        let material_raster_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee virtual mesh material raster"),
                bind_group_layouts: &[
                    Some(shaders.frame_layout),
                    Some(shaders.material_layout),
                    None,
                    Some(&layout),
                ],
                immediate_size: 0,
            });
        let material_shadow_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee virtual mesh material shadow"),
                bind_group_layouts: &[None, Some(shaders.material_layout), None, Some(&layout)],
                immediate_size: 0,
            });
        let recipe = MeshRecipe {
            module: module.clone(),
            raster_layout,
            shadow_layout,
            material_raster_layout,
            material_shadow_layout,
            depth_format: shaders.depth_format,
            shadow_format: shaders.shadow_format,
            cache: cache.cloned(),
        };
        let args_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee virtual mesh arguments"),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let args_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("ackee virtual mesh arguments"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("ackee virtual mesh arguments"),
                    bind_group_layouts: &[None, None, Some(&args_layout)],
                    immediate_size: 0,
                }),
            ),
            module,
            entry_point: Some("cs_vg_mesh_args"),
            compilation_options: Default::default(),
            cache,
        });
        let limits = device.limits();
        Self {
            layout,
            raster: recipe.pipeline(device, None, "ms_vg_raster", Some("fs_vg_mesh_raster")),
            raster_dithered: recipe.pipeline(
                device,
                None,
                "ms_vg_raster",
                Some("fs_vg_mesh_raster_dithered"),
            ),
            shadow: recipe.shadow_pipeline(device, None, "ms_vg_shadow", None),
            shadow_dithered: recipe.shadow_pipeline(
                device,
                None,
                "ms_vg_shadow_dithered",
                Some("fs_vg_mesh_shadow_dithered"),
            ),
            material_raster: [(true, false), (true, true), (false, true)]
                .map(|(masked, two_sided)| recipe.material_pipeline(device, masked, two_sided)),
            material_shadow: recipe.material_shadow_pipeline(device),
            amplified: None,
            recipe,
            args_pipeline,
            args_layout,
            args_uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee virtual mesh arguments"),
                size: size_of::<MeshArgsUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            args: mesh_args_buffer(device, 8),
            args_capacity: 8,
            bins: 0,
            group: None,
            args_group: None,
            width: mesh_grid_width(device),
            task_width: task_grid_width(device),
            total: limits.max_mesh_workgroup_total_count.max(1),
            task_total: limits.max_task_workgroup_total_count.max(1),
        }
    }

    /// Builds the task variants, the first time a frame asks for them.
    fn ensure_amplified(&mut self, device: &wgpu::Device) {
        if self.amplified.is_none() {
            self.amplified = Some([
                self.recipe.pipeline(
                    device,
                    Some("ts_vg_raster"),
                    "ms_vg_raster_amplified",
                    Some("fs_vg_mesh_raster"),
                ),
                self.recipe.shadow_pipeline(
                    device,
                    Some("ts_vg_shadow"),
                    "ms_vg_shadow_amplified",
                    None,
                ),
            ]);
        }
    }

    /// Sizes the arguments for `bins` (view, bin) pairs and writes what the argument pass lays
    /// them out by.
    fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, bins: u32, capacity: u32) {
        if bins > self.args_capacity {
            self.args_capacity = bins.next_power_of_two();
            self.args = mesh_args_buffer(device, self.args_capacity);
            self.group = None;
            self.args_group = None;
        }
        self.bins = bins;
        let uniform = MeshArgsUniform {
            mesh: [bins, self.width, capacity, self.total],
            task: [self.task_width, self.task_total, 0, 0],
        };
        queue.write_buffer(&self.args_uniform, 0, bytemuck::bytes_of(&uniform));
    }

    fn args_group(&self, device: &wgpu::Device) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee virtual mesh arguments"),
            layout: &self.args_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.args_uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.args.as_entire_binding(),
                },
            ],
        })
    }
}

impl MeshRecipe {
    /// A raster pipeline: the vertex path's state, with a mesh (and perhaps a task) stage in
    /// place of the vertex one.
    fn pipeline(
        &self,
        device: &wgpu::Device,
        task: Option<&str>,
        mesh: &str,
        fragment: Option<&str>,
    ) -> wgpu::RenderPipeline {
        let targets = [Some(wgpu::ColorTargetState {
            format: VISIBILITY_FORMAT,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        device.create_mesh_pipeline(&wgpu::MeshPipelineDescriptor {
            label: Some("ackee virtual mesh raster"),
            layout: Some(&self.raster_layout),
            task: task.map(|entry| wgpu::TaskState {
                module: &self.module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
            }),
            mesh: wgpu::MeshState {
                module: &self.module,
                entry_point: Some(mesh),
                compilation_options: mesh_options(task.is_some()),
            },
            // Back faces dropped, as the vertex raster drops them.
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: self.depth_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: fragment.map(|entry| wgpu::FragmentState {
                module: &self.module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &targets,
            }),
            multiview: None,
            cache: self.cache.as_ref(),
        })
    }

    /// The material bin's raster through a mesh shader: a bucket's clusters, its coverage
    /// tested where it is cut out, both faces where it is two-sided.
    fn material_pipeline(
        &self,
        device: &wgpu::Device,
        masked: bool,
        two_sided: bool,
    ) -> wgpu::RenderPipeline {
        let targets = [Some(wgpu::ColorTargetState {
            format: VISIBILITY_FORMAT,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        device.create_mesh_pipeline(&wgpu::MeshPipelineDescriptor {
            label: Some("ackee virtual mesh material raster"),
            layout: Some(&self.material_raster_layout),
            task: None,
            mesh: wgpu::MeshState {
                module: &self.module,
                entry_point: Some("ms_vg_raster_material"),
                compilation_options: mesh_options(false),
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: (!two_sided).then_some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: self.depth_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &self.module,
                entry_point: Some(match masked {
                    true => "fs_vg_mesh_raster_masked",
                    false => "fs_vg_mesh_raster_two_sided",
                }),
                compilation_options: Default::default(),
                targets: &targets,
            }),
            multiview: None,
            cache: self.cache.as_ref(),
        })
    }

    /// A cut-out material's cascade through a mesh shader.
    fn material_shadow_pipeline(&self, device: &wgpu::Device) -> wgpu::RenderPipeline {
        device.create_mesh_pipeline(&wgpu::MeshPipelineDescriptor {
            label: Some("ackee virtual mesh material shadow"),
            layout: Some(&self.material_shadow_layout),
            task: None,
            mesh: wgpu::MeshState {
                module: &self.module,
                entry_point: Some("ms_vg_shadow_material"),
                compilation_options: mesh_options(false),
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: self.shadow_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &self.module,
                entry_point: Some("fs_vg_mesh_shadow_masked"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview: None,
            cache: self.cache.as_ref(),
        })
    }

    /// A cascade's pipeline: depth only, both faces, as the vertex path's shadow is.
    fn shadow_pipeline(
        &self,
        device: &wgpu::Device,
        task: Option<&str>,
        mesh: &str,
        fragment: Option<&str>,
    ) -> wgpu::RenderPipeline {
        device.create_mesh_pipeline(&wgpu::MeshPipelineDescriptor {
            label: Some("ackee virtual mesh shadow"),
            layout: Some(&self.shadow_layout),
            task: task.map(|entry| wgpu::TaskState {
                module: &self.module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
            }),
            mesh: wgpu::MeshState {
                module: &self.module,
                entry_point: Some(mesh),
                compilation_options: mesh_options(task.is_some()),
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: self.shadow_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: fragment.map(|entry| wgpu::FragmentState {
                module: &self.module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview: None,
            cache: self.cache.as_ref(),
        })
    }
}

/// How a mesh pipeline's mesh stage is compiled: without zeroing its workgroup memory
/// ([`crate::shader::mesh_stage_options`]), unless a task stage comes first. wgpu 30 compiles the
/// task stage with the *mesh* stage's `zero_initialize_workgroup_memory`, and naga 30's HLSL for
/// a task entry point that is not zeroed hands its inner function a `local_invocation_index` the
/// wrapper never declared, which DXC refuses. So the amplified pipelines keep the zeroing, on
/// both stages.
fn mesh_options<'a>(amplified: bool) -> wgpu::PipelineCompilationOptions<'a> {
    match amplified {
        true => Default::default(),
        false => crate::shader::mesh_stage_options(),
    }
}

fn mesh_args_buffer(device: &wgpu::Device, bins: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee virtual mesh arguments"),
        size: u64::from(bins) * 2 * MESH_ARGS_BYTES,
        usage: wgpu::BufferUsages::INDIRECT
            | wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// The raster's bindings as the mesh pipelines see them: the vertex raster's, visible to the
/// mesh and task stages, and the arguments as binding 9 — seven storage buffers in each stage,
/// inside the eight the Full tier promises. The empty visibility stand-in stays at 6 so the
/// group has the vertex raster's shape.
fn mesh_bindings(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let stages = wgpu::ShaderStages::MESH | wgpu::ShaderStages::TASK;
    let storage = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: stages,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee virtual mesh raster"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: stages,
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
            storage(7),
            storage(9),
        ],
    })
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
        assert_eq!(size_of::<RasterUniform>(), 320);
        assert_eq!(
            MAX_TRIANGLES as usize,
            ackee_geometry::dag::MAX_CLUSTER_TRIANGLES
        );
    }
}
