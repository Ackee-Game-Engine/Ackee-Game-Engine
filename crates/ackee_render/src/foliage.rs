//! Foliage rendering: instanced meshes in patches, culled per instance and drawn in levels of
//! detail, swaying in the wind.
//!
//! A [`GpuFoliage`] holds a set of foliage layers (each with up to [`MAX_FOLIAGE_LODS`]
//! mesh-and-material levels of detail) and their instances, in patches set with
//! [`Renderer::set_foliage_patch`](crate::Renderer::set_foliage_patch). Instances are in world
//! space. Every frame:
//! 1. patches farther than their layer's meshes are drawn, or outside the view, are skipped (both
//!    tiers);
//! 2. every remaining instance is tested against the view frustum and the cull distance and
//!    sorted into its level of detail:
//!    - on the Full tier by compute passes (`foliage_cull.wgsl`) that fill each level's block
//!      of instances, in the order the candidates came in, and its indirect draw's count;
//!    - on the Downlevel tier by the same test on the CPU, with ordinary instanced draws;
//! 3. layers with shadows are also selected on the CPU for each cascade;
//! 4. a layer with an impostor ([`FoliageImpostor`], Phase 51g) draws it, on the CPU's
//!    selection on both tiers, for the instances past its distance: its meshes fade out over
//!    the impostor's fade as the impostor fades in (`common/foliage.wgsl`), and no mesh is
//!    drawn past it. Shadows keep the meshes out to the cull distance, as before.
//!
//! Instances are vertex attributes (slot 1), so the Downlevel tier needs no storage buffers.

use std::collections::HashMap;
use std::sync::Arc;

use ackee_core::Handle;
use ackee_core::math::{Mat4, Quat, Vec3, Vec4};
use ackee_ecs::Component;
use bytemuck::{Pod, Zeroable};

use crate::gpu_scene::Frustum;
use crate::renderer::{GpuMesh, Material, MaterialTemplate};
use crate::shared_pool::PoolSnapshot;

/// Levels of detail a foliage layer has at most.
pub const MAX_FOLIAGE_LODS: usize = 4;
/// The workgroup size of the culling compute shader.
const CULL_WORKGROUP: u32 = 64;

/// One level of detail: a mesh drawn with a material while nearer than `distance`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoliageLodDesc {
    pub mesh: Handle<GpuMesh>,
    pub material: Handle<Material>,
    pub distance: f32,
}

/// A layer of foliage.
#[derive(Debug, Clone, PartialEq)]
pub struct FoliageLayerDesc {
    /// Nearest first; the last is drawn up to `cull_distance`.
    pub lods: Vec<FoliageLodDesc>,
    pub cull_distance: f32,
    pub shadows: bool,
    /// Sway in meters per meter of height, and sways per second.
    pub wind_strength: f32,
    pub wind_frequency: f32,
    /// Drawn as an impostor in the distance; `None` for meshes all the way out.
    pub impostor: Option<FoliageImpostor>,
    /// Drawn as virtual geometry instead (Phase 86d, ADR 0122): every instance out to
    /// `cull_distance` is this cluster DAG with the first level's material, its cut chosen per
    /// instance on the GPU, and the level meshes and the impostor are not drawn. It sways by
    /// its material's `sway`, as a virtual model does, not by `wind_strength`. Measured faster
    /// than the levels and the impostor for a wood of palms on the RTX 4070 (`docs/perf.md`).
    /// Where the device cannot draw virtual geometry the layer is drawn by its levels as if
    /// this were `None`.
    pub virtual_geometry: Option<Handle<crate::VirtualMesh>>,
    /// How its leaves take the light.
    pub leaf: FoliageLeaf,
}

/// How light goes through a layer's leaves, and how its plants differ ([`FoliageLayerDesc`]).
/// All zero, the default, is a plain surface like any mesh's.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FoliageLeaf {
    /// How much of the sun on the far side of a leaf comes out on the near one, 0 to 1.
    pub translucency: f32,
    /// How much the mesh's second UV set's x, the share of the sky a vertex sees, counts: 0
    /// leaves it out, 1 takes it whole.
    pub occlusion: f32,
    /// How far plants differ from one another in brightness and hue.
    pub variation: f32,
    /// How much a plant takes of the colour of the ground map under it ([`FoliageGround`]).
    pub ground: f32,
}

/// The ground map a foliage set stands on (`Renderer::set_terrain_ground_map`): the same
/// texture over the same square of the world, so grass is tinted as the soil under it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoliageGround {
    pub map: Handle<crate::GpuTexture>,
    /// The map's (-X, -Z) corner in the world, and its size along X and Z in metres.
    pub corner: [f32; 2],
    pub size: [f32; 2],
}

/// A layer's impostor (Phase 51g): drawn instead of its meshes from `distance` out to the
/// layer's cull distance, its last level of detail fading out over the `fade` metres after
/// `distance` while the impostor fades in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoliageImpostor {
    pub impostor: Handle<crate::impostor::GpuImpostor>,
    pub distance: f32,
    pub fade: f32,
}

/// What a [`GpuFoliage`] draws.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FoliageDesc {
    pub layers: Vec<FoliageLayerDesc>,
    /// The ground map the plants take their tint from; `None` for none.
    pub ground: Option<FoliageGround>,
}

/// One instance, in world space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoliageInstanceDesc {
    /// Where the mesh's origin goes.
    pub position: Vec3,
    pub rotation: Quat,
    pub scale: f32,
}

/// Draws a foliage set made with [`Renderer::create_foliage`](crate::Renderer::create_foliage).
/// Its instances are already in world space, so the entity's transform doesn't apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoliageRenderer {
    pub foliage: Handle<GpuFoliage>,
}

impl Component for FoliageRenderer {}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub(crate) struct InstanceGpu {
    placement: [f32; 4],
    rotation: [f32; 4],
}

impl InstanceGpu {
    /// The way its trunk points: up, but for one that leans or lies.
    fn up(&self) -> Vec3 {
        Quat::from_array(self.rotation) * Vec3::Y
    }
}

const INSTANCE_SIZE: u64 = size_of::<InstanceGpu>() as u64;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct WindUniform {
    wind: [f32; 4],
    direction: [f32; 4],
    /// Where the meshes fade out and the impostor in (zeros: no impostor).
    fade: [f32; 4],
    /// The camera the frame is drawn from.
    camera: [f32; 4],
    /// The wind volume's window (Phase 53d): xyz its corner, w its spacing, zero for none.
    volume: [f32; 4],
    /// The layer's [`FoliageLeaf`], in its order.
    leaf: [f32; 4],
    /// The ground map: xy its corner, zw one over its size, zeros for none.
    ground: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CullUniform {
    planes: [[f32; 4]; 6],
    camera: [f32; 4],
    lods: [f32; 4],
    counts: [u32; 4],
    bounds: [f32; 4],
}

#[derive(Debug, Clone)]
struct Patch {
    layer: usize,
    /// Shared, so that changing one patch while a frame holds the set copies no other's.
    instances: Arc<[InstanceGpu]>,
    /// A sphere around every instance's base.
    center: Vec3,
    radius: f32,
}

/// A layer's per-frame GPU state: the buffers each frame's culling writes and its draws read.
/// The frame's, in [`FoliageLayers`], rather than the set's.
#[derive(Debug)]
struct LayerGpu {
    wind: wgpu::Buffer,
    wind_group: wgpu::BindGroup,
    capacity: u64,
    /// Full tier: this frame's candidates.
    candidates: Option<wgpu::Buffer>,
    /// Each level's block of `capacity` visible instances.
    visible: wgpu::Buffer,
    /// Full tier: the levels' indirect draws.
    draws: Option<wgpu::Buffer>,
    cull: Option<(wgpu::Buffer, wgpu::BindGroup)>,
    /// Full tier: a word a candidate and [`MAX_FOLIAGE_LODS`] a culling workgroup, which is
    /// how the passes put the visible instances in order (`foliage_cull.wgsl`).
    ranks: Option<(wgpu::Buffer, wgpu::Buffer)>,
    shadow: wgpu::Buffer,
    shadow_capacity: u64,
    /// The instances drawn as the layer's impostor this frame.
    impostors: wgpu::Buffer,
    impostor_capacity: u64,
}

/// A foliage set: what it is and the instances its patches hold. The buffers a frame culls
/// them into are the frame's (`FoliageLayers`), so a set is only ever read by the draw.
#[derive(Debug, Clone)]
pub struct GpuFoliage {
    desc: FoliageDesc,
    patches: HashMap<u64, Patch>,
    /// Per layer, a sphere around one instance at scale 1: radius and its center's height.
    bounds: Vec<(f32, f32)>,
    /// The ground map's view, where the set has one ([`FoliageGround`]).
    ground: Option<wgpu::TextureView>,
}

/// How a foliage set sways in a frame ([`crate::Renderer::set_foliage_wind`]).
///
/// Set every frame, so it travels with the frame's settings rather than living in the set:
/// a set changed every frame would be copied every frame the moment a render thread holds a
/// snapshot of the pool (Phase 23, step 3).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FoliageSway {
    /// This frame's and last frame's time, in seconds.
    time: (f32, f32),
    /// The wind the whole frame is drawn in ([`crate::Renderer::set_wind`]), which is what
    /// says which way the layers lean and how far; a layer's own `wind_strength` scales it.
    wind: crate::WindFrame,
}

/// Every foliage set's sway, by set.
pub(crate) type FoliageSways = HashMap<Handle<GpuFoliage>, FoliageSway>;

/// Every foliage set's per-frame buffers, by set (Phase 23, step 2): the wind uniform, the
/// candidates, the visible instances by level and the indirect draws, and the shadow
/// instances. They are made the first frame a set is drawn and dropped once the set is gone.
#[derive(Debug, Default)]
pub(crate) struct FoliageLayers {
    sets: HashMap<Handle<GpuFoliage>, Vec<LayerGpu>>,
}

impl FoliageLayers {
    /// Forgets the buffers of sets that no longer exist.
    pub fn retain_live(&mut self, sets: &PoolSnapshot<GpuFoliage>) {
        self.sets.retain(|handle, _| sets.contains(*handle));
    }

    /// Drops the tier-specific buffers, to be made again for the current tier.
    pub fn reset(&mut self) {
        for layer in self.sets.values_mut().flatten() {
            layer.capacity = 0;
            layer.candidates = None;
            layer.draws = None;
            layer.cull = None;
        }
    }
}

impl GpuFoliage {
    pub fn desc(&self) -> &FoliageDesc {
        &self.desc
    }

    pub fn patch_count(&self) -> usize {
        self.patches.len()
    }

    pub fn has_patch(&self, key: u64) -> bool {
        self.patches.contains_key(&key)
    }

    /// Instances in every patch.
    pub fn instance_count(&self) -> usize {
        self.patches.values().map(|p| p.instances.len()).sum()
    }

    /// The instances that join the ray scene: the coarsest level of detail of every layer that
    /// casts shadows, within `distance` of `camera`, with the transform each one stands at.
    ///
    /// Shadows are the line between a tree and a blade of grass here. A layer nobody bothered
    /// to shadow is small enough that its reflection would be a smear of noise for the price of
    /// a structure per patch, and the wind it sways in is a vertex-shader effect the arena has
    /// no copy of — so grass reflects as ground, which is roughly what it looks like anyway.
    /// The coarsest level is deliberate too: a reflection at a distance is exactly the case a
    /// level of detail was made for.
    pub(crate) fn ray_instances(
        &self,
        camera: Vec3,
        distance: f32,
    ) -> Vec<(Handle<GpuMesh>, Handle<Material>, Mat4)> {
        let mut out = Vec::new();
        // Patches are a hash map, which has no order; the ray scene's indices must not depend
        // on one, so they are sorted by key.
        let mut keys: Vec<u64> = self.patches.keys().copied().collect();
        keys.sort_unstable();
        for key in keys {
            let patch = &self.patches[&key];
            let Some(layer) = self.desc.layers.get(patch.layer).filter(|l| l.shadows) else {
                continue;
            };
            let Some(lod) = layer.lods.last() else {
                continue;
            };
            if patch.center.distance(camera) > distance + patch.radius {
                continue;
            }
            for instance in patch.instances.iter() {
                let base = Vec3::from_slice(&instance.placement[..3]);
                if base.distance(camera) > distance {
                    continue;
                }
                let scale = instance.placement[3];
                let rotation = Quat::from_array(instance.rotation);
                out.push((
                    lod.mesh,
                    lod.material,
                    Mat4::from_scale_rotation_translation(Vec3::splat(scale), rotation, base),
                ));
            }
        }
        out
    }
}

/// How a frame draws one layer's level of detail.
#[derive(Debug, Clone)]
pub(crate) struct FoliageDraw {
    foliage: Handle<GpuFoliage>,
    layer: usize,
    lod: usize,
    /// Downlevel: how many of the level's block to draw. Full: drawn indirectly.
    count: Option<u32>,
}

/// A shadow draw: foliage, layer, level of detail, and instances in the layer's shadow buffer.
type ShadowDraw = (Handle<GpuFoliage>, usize, usize, std::ops::Range<u32>);

/// A layer's impostor draw: set, layer, impostor and how many instances of the layer's impostor
/// buffer.
type ImpostorDraw = (
    Handle<GpuFoliage>,
    usize,
    Handle<crate::impostor::GpuImpostor>,
    u32,
);

/// A frame's foliage draws.
#[derive(Debug, Default)]
pub(crate) struct FoliageFrame {
    forward: Vec<FoliageDraw>,
    impostors: Vec<ImpostorDraw>,
    /// Instances drawn as impostors.
    pub impostor_instances: u32,
    /// Per cascade: the shadow draws.
    shadows: Vec<Vec<ShadowDraw>>,
    /// Instances in patches that passed patch culling, near enough for their meshes.
    pub candidates: u32,
    /// Instances drawn (Downlevel) or handed to the compute pass (Full).
    pub drawn: u32,
    pub shadow_instances: u32,
    /// Full: per layer with candidates, what its culling binds and the workgroups it takes.
    culls: Vec<(wgpu::BindGroup, u32)>,
}

impl FoliageFrame {
    /// Whether the frame has instances for the GPU to cull ([`FoliageGpu::record_cull`]).
    pub fn culls(&self) -> bool {
        !self.culls.is_empty()
    }
}

/// The renderer's foliage pipelines and layouts.
pub(crate) struct FoliageGpu {
    /// Whether a layer with `virtual_geometry` is the traversal's (the device draws virtual
    /// geometry) rather than its levels' (Phase 86d).
    pub virtual_layers: bool,
    wind_layout: wgpu::BindGroupLayout,
    /// The wind volume every layer's group binds on the Full tier, and its window this frame.
    wind_volume: (wgpu::TextureView, [f32; 4]),
    /// What a set without a ground map binds in its place.
    no_ground: wgpu::TextureView,
    cull_layout: Option<wgpu::BindGroupLayout>,
    cull_pipeline: Option<FoliageCull>,
    pipelines: Option<FoliagePipelines>,
}

/// The Full tier's culling passes, in the order they run (`foliage_cull.wgsl`).
pub(crate) struct FoliageCull {
    cull: wgpu::ComputePipeline,
    scan: wgpu::ComputePipeline,
    scatter: wgpu::ComputePipeline,
}

/// Whether a layer's shadow needs only the faces turned to the light. A shadow is drawn from both
/// sides, for a plant modelled with one; but leaves that let light through are cards with a triangle
/// each way round, or double-sided, and drawing both gives the same shadow at twice the price.
fn casts_one_side(layer: &FoliageLayerDesc) -> bool {
    layer.leaf.translucency > 0.0
}

pub(crate) struct FoliagePipelines {
    /// Indexed by `masked as usize * 2 + double_sided as usize`.
    forward: [wgpu::RenderPipeline; 4],
    /// The two a frame takes when its forward pass tests against the pre-pass's depth
    /// (`Renderer::set_depth_reuse`), in the same order: the faces the pre-pass drew, and no
    /// depth write.
    forward_reuse: [wgpu::RenderPipeline; 4],
    /// Indexed by `masked as usize * 2 + one_side as usize`: whether only the faces turned to the
    /// light are drawn (`casts_one_side`).
    shadow: [wgpu::RenderPipeline; 4],
    /// In the order of `forward`.
    motion: [wgpu::RenderPipeline; 4],
}

/// The shaders and layouts foliage pipelines are built from.
pub(crate) struct FoliagePipelineInputs<'a> {
    pub forward_shader: &'a str,
    pub shadow_shader: &'a str,
    pub motion_shader: &'a str,
    pub cull_shader: &'a str,
    pub frame_layout: &'a wgpu::BindGroupLayout,
    pub material_layout: &'a wgpu::BindGroupLayout,
    pub shadow_light_layout: &'a wgpu::BindGroupLayout,
    pub motion_view_layout: &'a wgpu::BindGroupLayout,
    pub hdr_format: wgpu::TextureFormat,
    pub depth_format: wgpu::TextureFormat,
    pub velocity_format: wgpu::TextureFormat,
    pub depth_copy_format: wgpu::TextureFormat,
    /// The pre-pass's normal and roughness target.
    pub normal_format: wgpu::TextureFormat,
    /// The pre-pass scatter target's format: the fourth thing the pre-pass writes.
    pub scatter_format: wgpu::TextureFormat,
    /// Whether the forward shader has the entry points that force the depth test first
    /// (texture streaming's feedback, Phase 28i), which the pipelines over the pre-pass's
    /// depth use.
    pub early_feedback: bool,
    pub cache: Option<&'a wgpu::PipelineCache>,
}

const MESH_ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
    0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 5 => Float32x4, 6 => Float32x2
];
const INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![7 => Float32x4, 8 => Float32x4];

fn vertex_layouts() -> [wgpu::VertexBufferLayout<'static>; 2] {
    [
        wgpu::VertexBufferLayout {
            array_stride: 56,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &MESH_ATTRIBUTES,
        },
        wgpu::VertexBufferLayout {
            array_stride: INSTANCE_SIZE,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &INSTANCE_ATTRIBUTES,
        },
    ]
}

impl FoliageFrame {
    /// Whether any layer draws its impostor this frame.
    pub fn has_impostors(&self) -> bool {
        !self.impostors.is_empty()
    }
}

impl FoliageGpu {
    /// The layout of a layer's uniform (its wind, fade and camera), which impostors bind too.
    pub fn layer_layout(&self) -> &wgpu::BindGroupLayout {
        &self.wind_layout
    }

    /// `compute` when the tier has compute shaders and storage buffers.
    pub fn new(device: &wgpu::Device, compute: bool) -> Self {
        let uniform = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        // The Full tier's grass and trees sway in the wind where each stands (Phase 53d).
        let volume = wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D3,
                multisampled: false,
            },
            count: None,
        };
        // The ground map its plants take their tint from.
        let ground = wgpu::BindGroupLayoutEntry {
            binding: 2,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        // On both tiers, so a layer's group outlives a switch of tier: the Downlevel tier's
        // shaders never read it, and its window there is always zero.
        let wind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee foliage wind layout"),
            entries: &[uniform, volume, ground],
        });
        let cull_layout = compute.then(|| {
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
                label: Some("ackee foliage cull layout"),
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
                    storage(2, false),
                    storage(3, false),
                    storage(4, false),
                    storage(5, false),
                ],
            })
        });
        Self {
            virtual_layers: false,
            wind_layout,
            wind_volume: (crate::wind_volume::still_air(device), [0.0; 4]),
            no_ground: crate::terrain::no_ground_map(device),
            cull_layout,
            cull_pipeline: None,
            pipelines: None,
        }
    }

    /// The wind volume's view and this frame's window (Phase 53d).
    pub fn set_wind_volume(&mut self, view: &wgpu::TextureView, window: [f32; 4]) {
        let window = if self.compute() { window } else { [0.0; 4] };
        self.wind_volume = (view.clone(), window);
    }

    pub fn compute(&self) -> bool {
        self.cull_layout.is_some()
    }

    pub fn set_pipelines(&mut self, (pipelines, cull): (FoliagePipelines, Option<FoliageCull>)) {
        self.pipelines = Some(pipelines);
        self.cull_pipeline = cull;
    }

    /// Builds the pipelines (again after a shader reload or tier change).
    pub fn build_pipelines(
        &self,
        device: &wgpu::Device,
        inputs: &FoliagePipelineInputs<'_>,
    ) -> (FoliagePipelines, Option<FoliageCull>) {
        let module = |label, source: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        };
        let forward_shader = module("ackee foliage shader", inputs.forward_shader);
        let shadow_shader = module("ackee foliage shadow shader", inputs.shadow_shader);
        let motion_shader = module("ackee foliage motion shader", inputs.motion_shader);
        let layout = |label, first: &wgpu::BindGroupLayout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[
                    Some(first),
                    Some(inputs.material_layout),
                    Some(&self.wind_layout),
                ],
                immediate_size: 0,
            })
        };
        let buffers = vertex_layouts().map(Some);
        let depth = |bias| wgpu::DepthStencilState {
            format: inputs.depth_format,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias,
        };
        let target = |format| {
            Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })
        };
        let forward_layout = layout("ackee foliage layout", inputs.frame_layout);
        let forward = |masked: bool, double_sided: bool, reuse: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ackee foliage pipeline"),
                layout: Some(&forward_layout),
                vertex: wgpu::VertexState {
                    module: &forward_shader,
                    entry_point: Some("vs_foliage"),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                primitive: wgpu::PrimitiveState {
                    // The same faces over the pre-pass's depth as without it, and the same the
                    // pre-pass draws. A leaf card often holds two triangles back to back with
                    // one normal between them: drawn without culling, the back one lies at the
                    // same depth, comes second and is lit with its normal turned away.
                    cull_mode: (!double_sided).then_some(wgpu::Face::Back),
                    ..Default::default()
                },
                depth_stencil: Some(match reuse {
                    true => wgpu::DepthStencilState {
                        depth_write_enabled: Some(false),
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        ..depth(Default::default())
                    },
                    false => depth(Default::default()),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &forward_shader,
                    entry_point: Some(match (masked, reuse && inputs.early_feedback) {
                        (true, false) => "fs_masked",
                        (true, true) => "fs_masked_early",
                        (false, false) => "fs_main",
                        (false, true) => "fs_main_early",
                    }),
                    compilation_options: Default::default(),
                    targets: &[target(inputs.hdr_format)],
                }),
                multiview_mask: None,
                cache: inputs.cache,
            })
        };
        let shadow_layout = layout("ackee foliage shadow layout", inputs.shadow_light_layout);
        let shadow = |masked: bool, one_side: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ackee foliage shadow pipeline"),
                layout: Some(&shadow_layout),
                vertex: wgpu::VertexState {
                    module: &shadow_shader,
                    entry_point: Some("vs_foliage_shadow"),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: one_side.then_some(wgpu::Face::Back),
                    ..Default::default()
                },
                depth_stencil: Some(depth(wgpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 2.0,
                    clamp: 0.0,
                })),
                multisample: Default::default(),
                fragment: masked.then(|| wgpu::FragmentState {
                    module: &shadow_shader,
                    entry_point: Some("fs_foliage_shadow_masked"),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                multiview_mask: None,
                cache: inputs.cache,
            })
        };
        let motion_layout = layout("ackee foliage motion layout", inputs.motion_view_layout);
        let motion_targets = [
            target(inputs.velocity_format),
            target(inputs.depth_copy_format),
            target(inputs.normal_format),
            target(inputs.scatter_format),
        ];
        let motion = |masked: bool, double_sided: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ackee foliage motion pipeline"),
                layout: Some(&motion_layout),
                vertex: wgpu::VertexState {
                    module: &motion_shader,
                    entry_point: Some("vs_foliage_motion"),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: (!double_sided).then_some(wgpu::Face::Back),
                    ..Default::default()
                },
                depth_stencil: Some(depth(Default::default())),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &motion_shader,
                    entry_point: Some(if masked {
                        "fs_foliage_motion_masked"
                    } else {
                        "fs_foliage_motion"
                    }),
                    compilation_options: Default::default(),
                    targets: &motion_targets,
                }),
                multiview_mask: None,
                cache: inputs.cache,
            })
        };
        // Built on the worker pool and collected in this order (Phase 33b).
        #[derive(Clone, Copy)]
        enum Job {
            Forward(bool, bool, bool),
            Shadow(bool, bool),
            Motion(bool, bool),
        }
        let jobs = [
            Job::Forward(false, false, false),
            Job::Forward(false, true, false),
            Job::Forward(true, false, false),
            Job::Forward(true, true, false),
            Job::Forward(false, false, true),
            Job::Forward(false, true, true),
            Job::Forward(true, false, true),
            Job::Forward(true, true, true),
            Job::Shadow(false, false),
            Job::Shadow(false, true),
            Job::Shadow(true, false),
            Job::Shadow(true, true),
            Job::Motion(false, false),
            Job::Motion(false, true),
            Job::Motion(true, false),
            Job::Motion(true, true),
        ];
        let mut built = crate::renderer::build_in_order(&jobs, |job| match job {
            Job::Forward(masked, double_sided, reuse) => forward(masked, double_sided, reuse),
            Job::Shadow(masked, one_side) => shadow(masked, one_side),
            Job::Motion(masked, double_sided) => motion(masked, double_sided),
        })
        .into_iter();
        let mut next = || built.next().expect("one pipeline a job");
        let pipelines = FoliagePipelines {
            forward: [next(), next(), next(), next()],
            forward_reuse: [next(), next(), next(), next()],
            shadow: [next(), next(), next(), next()],
            motion: [next(), next(), next(), next()],
        };
        let cull = self.cull_layout.as_ref().map(|cull_layout| {
            let cull_shader = module("ackee foliage cull shader", inputs.cull_shader);
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee foliage cull layout"),
                bind_group_layouts: &[Some(cull_layout)],
                immediate_size: 0,
            });
            let pipeline = |entry: &str| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some("ackee foliage cull pipeline"),
                    layout: Some(&layout),
                    module: &cull_shader,
                    entry_point: Some(entry),
                    // Each writes its workgroup memory whole before it reads it.
                    compilation_options: crate::shader::unzeroed_workgroup_memory(),
                    cache: inputs.cache,
                })
            };
            FoliageCull {
                cull: pipeline("cs_foliage_cull"),
                scan: pipeline("cs_foliage_scan"),
                scatter: pipeline("cs_foliage_scatter"),
            }
        });
        (pipelines, cull)
    }

    /// A foliage set without instances. `meshes` gives each level's bounds.
    pub fn create(
        desc: &FoliageDesc,
        meshes: &PoolSnapshot<GpuMesh>,
        ground: Option<wgpu::TextureView>,
    ) -> GpuFoliage {
        let bounds = desc
            .layers
            .iter()
            .map(|layer| {
                // A sphere around every level's mesh, grown by the sway at its top.
                let (mut low, mut high) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
                for lod in &layer.lods {
                    if let Some(mesh) = meshes.get(lod.mesh) {
                        let bounds = mesh.bounds();
                        low = low.min(bounds.min);
                        high = high.max(bounds.max);
                    }
                }
                if low.x > high.x {
                    (low, high) = (Vec3::splat(-0.5), Vec3::splat(0.5));
                }
                let center = (low + high) * 0.5;
                let sway = layer.wind_strength * high.y.max(0.0);
                let off_axis = (center.x * center.x + center.z * center.z).sqrt();
                let radius = (high - center).length() + off_axis + sway;
                (radius, center.y)
            })
            .collect();
        GpuFoliage {
            desc: desc.clone(),
            patches: HashMap::new(),
            bounds,
            ground,
        }
    }

    /// A set's per-frame buffers, made the first frame it is drawn.
    fn create_layers(
        &self,
        device: &wgpu::Device,
        desc: &FoliageDesc,
        ground: Option<&wgpu::TextureView>,
    ) -> Vec<LayerGpu> {
        desc.layers
            .iter()
            .map(|layer| {
                let wind = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("ackee foliage wind"),
                    size: size_of::<WindUniform>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let uniform = wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wind.as_entire_binding(),
                };
                let volume = wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.wind_volume.0),
                };
                let ground = wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(ground.unwrap_or(&self.no_ground)),
                };
                let wind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("ackee foliage wind"),
                    layout: &self.wind_layout,
                    entries: &[uniform, volume, ground],
                });
                let mut gpu = LayerGpu {
                    wind,
                    wind_group,
                    capacity: 0,
                    candidates: None,
                    visible: create_buffer(device, "ackee foliage instances", INSTANCE_SIZE, false),
                    draws: None,
                    cull: None,
                    ranks: None,
                    shadow: create_buffer(
                        device,
                        "ackee foliage shadow instances",
                        INSTANCE_SIZE,
                        false,
                    ),
                    shadow_capacity: 1,
                    impostors: create_buffer(
                        device,
                        "ackee foliage impostor instances",
                        INSTANCE_SIZE,
                        false,
                    ),
                    impostor_capacity: 1,
                };
                self.grow(device, &mut gpu, layer, 1);
                gpu
            })
            .collect()
    }

    /// Makes room for `needed` candidates in a layer.
    fn grow(
        &self,
        device: &wgpu::Device,
        layer: &mut LayerGpu,
        desc: &FoliageLayerDesc,
        needed: u64,
    ) {
        if needed <= layer.capacity {
            return;
        }
        let capacity = needed.next_power_of_two();
        layer.capacity = capacity;
        let lods = desc.lods.len().max(1) as u64;
        let compute = self.compute();
        layer.visible = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee foliage instances"),
            size: capacity * lods * INSTANCE_SIZE,
            usage: wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::COPY_DST
                | if compute {
                    wgpu::BufferUsages::STORAGE
                } else {
                    wgpu::BufferUsages::empty()
                },
            mapped_at_creation: false,
        });
        if let Some(cull_layout) = &self.cull_layout {
            let candidates = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee foliage candidates"),
                size: capacity * INSTANCE_SIZE,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let draws = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee foliage draws"),
                size: lods * 20,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::INDIRECT
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee foliage cull"),
                size: size_of::<CullUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let ranks = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee foliage ranks"),
                size: capacity * 4,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
            let groups = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee foliage workgroup counts"),
                size: capacity.div_ceil(u64::from(CULL_WORKGROUP)) * MAX_FOLIAGE_LODS as u64 * 4,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee foliage cull"),
                layout: cull_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: candidates.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: layer.visible.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: draws.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: ranks.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: groups.as_entire_binding(),
                    },
                ],
            });
            layer.candidates = Some(candidates);
            layer.draws = Some(draws);
            layer.cull = Some((uniform, group));
            layer.ranks = Some((ranks, groups));
        }
    }

    /// Selects this frame's instances for the camera (and each cascade), runs the culling
    /// compute pass on the Full tier, and returns the draws. The sets are only read; what the
    /// frame writes goes into `buffers`.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        foliage: &PoolSnapshot<GpuFoliage>,
        buffers: &mut FoliageLayers,
        placed: &[Handle<GpuFoliage>],
        sways: &FoliageSways,
        meshes: &PoolSnapshot<GpuMesh>,
        (camera, view_proj): (Vec3, &Mat4),
        hidden: crate::hidden::Hidden,
        cascades: &[Mat4],
        (receivers, sweep): (
            &[Option<crate::shadows::CascadeReceivers>],
            &crate::shadows::ShadowSweep,
        ),
        scalability: &crate::scalability::Scalability,
        impostors: &PoolSnapshot<crate::impostor::GpuImpostor>,
    ) -> FoliageFrame {
        let mut frame = FoliageFrame {
            shadows: vec![Vec::new(); cascades.len()],
            ..Default::default()
        };
        let planes = normalized_planes(view_proj);
        let cascade_planes: Vec<[Vec4; 6]> = cascades.iter().map(normalized_planes).collect();
        // How far a layer reaches this frame, and its switch distances, under the scalability
        // settings (ADR 0071), which leave them as they are by default. `None` for a layer
        // nothing here draws: one without levels, or drawn as virtual geometry, which is the
        // traversal's (`virtual_instances`).
        let reach_of = |desc: &FoliageLayerDesc| -> Option<LayerReach> {
            let lods = desc.lods.len().min(MAX_FOLIAGE_LODS);
            if lods == 0
                || (desc.virtual_geometry.is_some() && self.virtual_layers)
                || (hidden.grass && !desc.shadows)
            {
                return None;
            }
            let reach = scalability.cull_distance(desc.cull_distance);
            // Its impostor, where it has one baked: the meshes fade out from `start` and are
            // gone at `end`, and stop being drawn there (shadows still reach `reach`).
            let impostor = desc.impostor.and_then(|i| {
                let set = impostors.get(i.impostor)?;
                let start = scalability.switch_distance(i.distance);
                let end = scalability.switch_distance(i.distance + i.fade.max(0.0));
                (start < reach).then_some((i.impostor, set.bounds(), start, end.max(start + 1e-3)))
            });
            Some(LayerReach {
                lods,
                reach,
                impostor,
                mesh_reach: impostor.map_or(reach, |(_, _, _, end)| end.min(reach)),
                lod_ends: std::array::from_fn(|i| {
                    desc.lods
                        .get(i)
                        .map_or(f32::MAX, |lod| scalability.switch_distance(lod.distance))
                }),
            })
        };
        // Which instances each view takes, found on the pool: a wood is tens of thousands of
        // instances tested against every cascade, which on one thread was most of the frame's
        // preparation. A task takes a few thousand of a layer's instances for one view, however
        // dense the layer, and the answers are put together in this order, so the buffers are
        // the ones a serial walk would have written.
        let patches_scope = ackee_core::profile::scope("foliage patches");
        let mut near_patches: Vec<Vec<&Patch>> = Vec::new();
        let mut jobs: Vec<SelectJob> = Vec::new();
        let mut answers = 0;
        for set in placed.iter().filter_map(|&handle| foliage.get(handle)) {
            let reaches: Vec<Option<LayerReach>> = set.desc.layers.iter().map(reach_of).collect();
            // A layer's patches within its reach, in their keys' order.
            let mut near: Vec<Vec<(u64, &Patch)>> = vec![Vec::new(); reaches.len()];
            for (&key, patch) in &set.patches {
                if let Some(Some(reach)) = reaches.get(patch.layer)
                    && patch.center.distance(camera) - patch.radius <= reach.reach
                {
                    near[patch.layer].push((key, patch));
                }
            }
            for (index, (reach, mut near)) in reaches.into_iter().zip(near).enumerate() {
                let (Some(reach), Some(&bounds)) = (reach, set.bounds.get(index)) else {
                    continue;
                };
                // For the camera from near to far, so that what is in front hides the rest before
                // it is shaded; for the cascades in their keys' order.
                near.sort_unstable_by_key(|&(key, _)| key);
                let mut seen: Vec<&Patch> = near.iter().map(|&(_, patch)| patch).collect();
                seen.sort_by(|a, b| {
                    let reach = |patch: &Patch| patch.center.distance(camera) - patch.radius;
                    reach(a).total_cmp(&reach(b))
                });
                let near: Vec<&Patch> = near.into_iter().map(|(_, patch)| patch).collect();
                let patches = near_patches.len();
                let runs = [select_runs(&seen), select_runs(&near)];
                near_patches.push(seen);
                near_patches.push(near);
                let views = match set.desc.layers[index].shadows {
                    true => cascades.len(),
                    false => 0,
                };
                for view in 0..=views {
                    let list = usize::from(view > 0);
                    jobs.extend(runs[list].iter().map(|&run| SelectJob {
                        reach,
                        bounds,
                        patches: patches + list,
                        run,
                        answer: answers,
                        cascade: view.checked_sub(1),
                    }));
                    answers += 1;
                }
            }
        }
        drop(patches_scope);
        let mut selected: Vec<Selected> = Vec::new();
        selected.resize_with(answers, Selected::default);
        {
            ackee_core::profile_scope!("foliage lists");
            let parts = ackee_core::tasks::par_chunks_here(&jobs, 1, |_, job| {
                let job = &job[0];
                let view = match job.cascade {
                    None => (&planes, None),
                    Some(cascade) => (
                        &cascade_planes[cascade],
                        // A view past the cascades (the rain occlusion map) has no slice.
                        receivers.get(cascade).copied().flatten(),
                    ),
                };
                let patches = &near_patches[job.patches][job.run.0..job.run.1];
                job.select(patches, camera, view, sweep, scalability)
            });
            for (job, part) in jobs.iter().zip(parts) {
                selected[job.answer].append(part);
            }
        }
        let mut selected = selected.into_iter();
        ackee_core::profile_scope!("foliage upload");
        for &handle in placed {
            let Some(set) = foliage.get(handle) else {
                continue;
            };
            let GpuFoliage {
                desc,
                patches: _,
                bounds,
                ground: _,
            } = set;
            let FoliageSway { time, wind } = sways.get(&handle).copied().unwrap_or_default();
            let layers = buffers
                .sets
                .entry(handle)
                .or_insert_with(|| self.create_layers(device, desc, set.ground.as_ref()));
            for (index, ((layer_desc, layer), &(radius, center_height))) in desc
                .layers
                .iter()
                .zip(layers.iter_mut())
                .zip(bounds)
                .enumerate()
            {
                let Some(LayerReach {
                    lods,
                    impostor,
                    mesh_reach,
                    lod_ends,
                    ..
                }) = reach_of(layer_desc)
                else {
                    continue;
                };
                let direction = wind.direction.normalize_or(Vec3::X);
                queue.write_buffer(
                    &layer.wind,
                    0,
                    bytemuck::bytes_of(&WindUniform {
                        wind: [
                            // The layer says how far its tops move at the reference wind
                            // speed; the frame's wind says how much of that this frame is
                            // worth, which is one for the wind a scene without weather has.
                            layer_desc.wind_strength * wind.sway_scale(),
                            layer_desc.wind_frequency,
                            time.0,
                            time.1,
                        ],
                        // w: the frame's wind speed, what a local wind is a share of.
                        direction: [direction.x, direction.y, direction.z, wind.speed],
                        fade: impostor
                            .map_or([0.0; 4], |(_, _, start, end)| [start, end, 0.0, 0.0]),
                        camera: camera.extend(1.0).to_array(),
                        volume: self.wind_volume.1,
                        leaf: {
                            let leaf = layer_desc.leaf;
                            [
                                leaf.translucency,
                                leaf.occlusion,
                                leaf.variation,
                                leaf.ground,
                            ]
                        },
                        ground: match (desc.ground, &set.ground) {
                            (Some(g), Some(_)) => [
                                g.corner[0],
                                g.corner[1],
                                1.0 / g.size[0].max(1e-3),
                                1.0 / g.size[1].max(1e-3),
                            ],
                            _ => [0.0; 4],
                        },
                    }),
                );
                let Selected {
                    mut candidates,
                    impostors: mut chosen,
                    ..
                } = selected.next().expect("a camera's answer a layer");
                if hidden.trees && layer_desc.shadows {
                    candidates.clear();
                }
                if hidden.impostors {
                    chosen.clear();
                }
                frame.candidates += candidates.len() as u32;
                self.grow(device, layer, layer_desc, candidates.len() as u64);
                if let (Some(_), Some(candidate_buffer), Some(draws), Some((uniform, group))) = (
                    &self.cull_pipeline,
                    &layer.candidates,
                    &layer.draws,
                    &layer.cull,
                ) {
                    // Full: the compute passes sort candidates into levels.
                    queue.write_buffer(candidate_buffer, 0, bytemuck::cast_slice(&candidates));
                    let mut args = Vec::with_capacity(lods * 20);
                    for lod in &layer_desc.lods[..lods] {
                        let index_count = meshes.get(lod.mesh).map_or(0, |mesh| mesh.index_count());
                        args.extend_from_slice(
                            wgpu::util::DrawIndexedIndirectArgs {
                                index_count,
                                instance_count: 0,
                                first_index: 0,
                                base_vertex: 0,
                                first_instance: 0,
                            }
                            .as_bytes(),
                        );
                    }
                    queue.write_buffer(draws, 0, &args);
                    queue.write_buffer(
                        uniform,
                        0,
                        bytemuck::bytes_of(&CullUniform {
                            planes: planes.map(|p| p.to_array()),
                            camera: camera.extend(mesh_reach).to_array(),
                            lods: lod_ends,
                            counts: [
                                candidates.len() as u32,
                                lods as u32,
                                layer.capacity as u32,
                                0,
                            ],
                            bounds: [radius, center_height, 0.0, 0.0],
                        }),
                    );
                    if !candidates.is_empty() {
                        let workgroups = (candidates.len() as u32).div_ceil(CULL_WORKGROUP);
                        frame.culls.push((group.clone(), workgroups));
                    }
                    frame.drawn += candidates.len() as u32;
                    for lod in 0..lods {
                        frame.forward.push(FoliageDraw {
                            foliage: handle,
                            layer: index,
                            lod,
                            count: None,
                        });
                    }
                } else {
                    // Downlevel: the same test on the CPU.
                    let mut blocks: Vec<Vec<InstanceGpu>> = vec![Vec::new(); lods];
                    for instance in &candidates {
                        let scale = instance.placement[3];
                        let base = Vec3::from_slice(&instance.placement[..3]);
                        let center = base + instance.up() * (center_height * scale);
                        if !sphere_in(&planes, center, radius * scale) {
                            continue;
                        }
                        // The camera draws meshes out to where the impostor has taken over.
                        let distance = base.distance(camera);
                        if let Some(lod) = level_within(&lod_ends, lods, distance, mesh_reach) {
                            blocks[lod].push(*instance);
                        }
                    }
                    for (lod, block) in blocks.iter().enumerate() {
                        if block.is_empty() {
                            continue;
                        }
                        queue.write_buffer(
                            &layer.visible,
                            lod as u64 * layer.capacity * INSTANCE_SIZE,
                            bytemuck::cast_slice(block),
                        );
                        frame.drawn += block.len() as u32;
                        frame.forward.push(FoliageDraw {
                            foliage: handle,
                            layer: index,
                            lod,
                            count: Some(block.len() as u32),
                        });
                    }
                }

                // The impostor: every candidate past where it starts and within reach, in
                // view, the same on both tiers.
                if let Some((handle_of, ..)) = impostor {
                    if !chosen.is_empty() {
                        let needed = chosen.len() as u64;
                        if needed > layer.impostor_capacity {
                            layer.impostor_capacity = needed.next_power_of_two();
                            layer.impostors = create_buffer(
                                device,
                                "ackee foliage impostor instances",
                                layer.impostor_capacity * INSTANCE_SIZE,
                                false,
                            );
                        }
                        queue.write_buffer(&layer.impostors, 0, bytemuck::cast_slice(&chosen));
                        frame.impostor_instances += chosen.len() as u32;
                        frame
                            .impostors
                            .push((handle, index, handle_of, chosen.len() as u32));
                    }
                }

                // Shadows: per cascade, the instances in the cascade's view, by the level the
                // camera sees them at.
                if layer_desc.shadows && !cascades.is_empty() {
                    let mut shadow_instances: Vec<InstanceGpu> = Vec::new();
                    for cascade in 0..cascades.len() {
                        let blocks = selected.next().expect("a cascade's answer a layer").shadows;
                        for (lod, block) in blocks.into_iter().enumerate() {
                            if block.is_empty() {
                                continue;
                            }
                            let start = shadow_instances.len() as u32;
                            shadow_instances.extend(block);
                            frame.shadows[cascade].push((
                                handle,
                                index,
                                lod,
                                start..shadow_instances.len() as u32,
                            ));
                        }
                    }
                    frame.shadow_instances += shadow_instances.len() as u32;
                    let needed = shadow_instances.len() as u64;
                    if needed > layer.shadow_capacity {
                        layer.shadow_capacity = needed.next_power_of_two();
                        layer.shadow = create_buffer(
                            device,
                            "ackee foliage shadow instances",
                            layer.shadow_capacity * INSTANCE_SIZE,
                            false,
                        );
                    }
                    if !shadow_instances.is_empty() {
                        queue.write_buffer(
                            &layer.shadow,
                            0,
                            bytemuck::cast_slice(&shadow_instances),
                        );
                    }
                }
            }
        }
        frame
    }

    /// Records the Full tier's culling of the frame's layers, before anything that draws them.
    pub fn record_cull(&self, encoder: &mut wgpu::CommandEncoder, frame: &FoliageFrame) {
        let Some(pipeline) = &self.cull_pipeline else {
            return;
        };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee foliage culling"),
            timestamp_writes: None,
        });
        // A stage of every layer before the next stage of any: the layers share nothing, so only
        // the stages wait for one another.
        for (compute, scans) in [
            (&pipeline.cull, false),
            (&pipeline.scan, true),
            (&pipeline.scatter, false),
        ] {
            pass.set_pipeline(compute);
            for (group, workgroups) in &frame.culls {
                pass.set_bind_group(0, group, &[]);
                pass.dispatch_workgroups(if scans { 1 } else { *workgroups }, 1, 1);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_layer<'p>(
        pass: &mut wgpu::RenderPass<'_>,
        set: &GpuFoliage,
        buffers: &[LayerGpu],
        layer: usize,
        lod: usize,
        meshes: (
            &PoolSnapshot<GpuMesh>,
            Option<&crate::geometry::GeometryArena>,
        ),
        materials: &PoolSnapshot<Material>,
        pipeline: &dyn Fn(bool, bool) -> Option<&'p wgpu::RenderPipeline>,
        instances: Instances,
    ) {
        let (Some(layer_desc), Some(layer_gpu)) = (set.desc.layers.get(layer), buffers.get(layer))
        else {
            return;
        };
        let Some(lod_desc) = layer_desc.lods.get(lod) else {
            return;
        };
        let (meshes, arena) = meshes;
        let (Some(mesh), Some(material)) =
            (meshes.get(lod_desc.mesh), materials.get(lod_desc.material))
        else {
            return;
        };
        // Its slices of the geometry arena, or its own buffers (Phase 33a).
        let Some((vertices, indices)) = mesh
            .buffers(lod_desc.mesh, arena)
            .and_then(|buffers| buffers.vertex_slice().zip(buffers.index_slice()))
        else {
            return;
        };
        let desc = material.desc();
        let masked = desc.template == MaterialTemplate::Masked;
        let Some(pipeline) = pipeline(masked, desc.double_sided) else {
            return;
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(1, material.bind_group(), &[]);
        pass.set_bind_group(2, &layer_gpu.wind_group, &[]);
        pass.set_vertex_buffer(0, vertices);
        pass.set_index_buffer(indices, wgpu::IndexFormat::Uint32);
        fn block(buffer: &wgpu::Buffer, start: u64, end: u64) -> wgpu::BufferSlice<'_> {
            buffer.slice(start * INSTANCE_SIZE..end * INSTANCE_SIZE)
        }
        match instances {
            Instances::Visible(count) => {
                let start = lod as u64 * layer_gpu.capacity;
                match (count, &layer_gpu.draws) {
                    (Some(count), _) => {
                        pass.set_vertex_buffer(
                            1,
                            block(&layer_gpu.visible, start, start + u64::from(count)),
                        );
                        pass.draw_indexed(0..mesh.index_count(), 0, 0..count);
                    }
                    (None, Some(draws)) => {
                        pass.set_vertex_buffer(
                            1,
                            block(&layer_gpu.visible, start, start + layer_gpu.capacity),
                        );
                        pass.draw_indexed_indirect(draws, lod as u64 * 20);
                    }
                    (None, None) => {}
                }
            }
            Instances::Shadow(range) => {
                pass.set_vertex_buffer(
                    1,
                    block(
                        &layer_gpu.shadow,
                        u64::from(range.start),
                        u64::from(range.end),
                    ),
                );
                pass.draw_indexed(0..mesh.index_count(), 0, 0..range.end - range.start);
            }
        }
    }

    /// Draws foliage into the forward pass (the frame bind group is at group 0).
    /// Draws the frame's foliage into the forward pass; with `reuse`, tested against the
    /// pre-pass's depth (`Renderer::set_depth_reuse`).
    #[allow(
        clippy::too_many_arguments,
        reason = "the pass, the frame's group and pools, and which depth test"
    )]
    pub fn draw_forward(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame_group: &wgpu::BindGroup,
        (foliage, buffers): (&PoolSnapshot<GpuFoliage>, &FoliageLayers),
        frame: &FoliageFrame,
        meshes: (
            &PoolSnapshot<GpuMesh>,
            Option<&crate::geometry::GeometryArena>,
        ),
        materials: &PoolSnapshot<Material>,
        reuse: bool,
        impostors: (
            &crate::impostor::ImpostorGpu,
            &PoolSnapshot<crate::impostor::GpuImpostor>,
        ),
    ) {
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        for &(set, layer, impostor, count) in &frame.impostors {
            let (Some(layers), Some(gpu)) = (buffers.sets.get(&set), impostors.1.get(impostor))
            else {
                continue;
            };
            let Some(layer) = layers.get(layer) else {
                continue;
            };
            impostors.0.draw_forward(
                pass,
                frame_group,
                gpu,
                &layer.wind_group,
                layer.impostors.slice(..u64::from(count) * INSTANCE_SIZE),
                count,
                reuse,
            );
        }
        for draw in &frame.forward {
            let (Some(set), Some(layers)) =
                (foliage.get(draw.foliage), buffers.sets.get(&draw.foliage))
            else {
                continue;
            };
            pass.set_bind_group(0, frame_group, &[]);
            Self::draw_layer(
                pass,
                set,
                layers,
                draw.layer,
                draw.lod,
                meshes,
                materials,
                &|masked, double_sided| {
                    let which = usize::from(masked) * 2 + usize::from(double_sided);
                    Some(match reuse {
                        true => &pipelines.forward_reuse[which],
                        false => &pipelines.forward[which],
                    })
                },
                Instances::Visible(draw.count),
            );
        }
    }

    /// Draws foliage into the depth and motion pre-pass.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_motion(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        view_group: &wgpu::BindGroup,
        (foliage, buffers): (&PoolSnapshot<GpuFoliage>, &FoliageLayers),
        frame: &FoliageFrame,
        meshes: (
            &PoolSnapshot<GpuMesh>,
            Option<&crate::geometry::GeometryArena>,
        ),
        materials: &PoolSnapshot<Material>,
        impostors: (
            &crate::impostor::ImpostorGpu,
            &PoolSnapshot<crate::impostor::GpuImpostor>,
        ),
    ) {
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        for &(set, layer, impostor, count) in &frame.impostors {
            let (Some(layers), Some(gpu)) = (buffers.sets.get(&set), impostors.1.get(impostor))
            else {
                continue;
            };
            let Some(layer) = layers.get(layer) else {
                continue;
            };
            impostors.0.draw_motion(
                pass,
                view_group,
                gpu,
                &layer.wind_group,
                layer.impostors.slice(..u64::from(count) * INSTANCE_SIZE),
                count,
            );
        }
        for draw in &frame.forward {
            let (Some(set), Some(layers)) =
                (foliage.get(draw.foliage), buffers.sets.get(&draw.foliage))
            else {
                continue;
            };
            pass.set_bind_group(0, view_group, &[]);
            Self::draw_layer(
                pass,
                set,
                layers,
                draw.layer,
                draw.lod,
                meshes,
                materials,
                &|masked, double_sided| {
                    Some(&pipelines.motion[usize::from(masked) * 2 + usize::from(double_sided)])
                },
                Instances::Visible(draw.count),
            );
        }
    }

    /// Draws foliage into cascade `cascade`'s shadow map.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_shadow(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        light: (&wgpu::BindGroup, u32),
        (foliage, buffers): (&PoolSnapshot<GpuFoliage>, &FoliageLayers),
        frame: &FoliageFrame,
        cascade: usize,
        meshes: (
            &PoolSnapshot<GpuMesh>,
            Option<&crate::geometry::GeometryArena>,
        ),
        materials: &PoolSnapshot<Material>,
    ) {
        let (Some(pipelines), Some(draws)) = (&self.pipelines, frame.shadows.get(cascade)) else {
            return;
        };
        for (handle, layer, lod, range) in draws {
            let (Some(set), Some(layers)) = (foliage.get(*handle), buffers.sets.get(handle)) else {
                continue;
            };
            let one_side = set.desc.layers.get(*layer).is_some_and(casts_one_side);
            pass.set_bind_group(0, light.0, &[light.1]);
            Self::draw_layer(
                pass,
                set,
                layers,
                *layer,
                *lod,
                meshes,
                materials,
                &|masked, double_sided| {
                    let one_side = !double_sided && one_side;
                    Some(&pipelines.shadow[usize::from(masked) * 2 + usize::from(one_side)])
                },
                Instances::Shadow(range.clone()),
            );
        }
    }
}

enum Instances {
    /// The level's visible block; `None` for the Full tier's indirect draw.
    Visible(Option<u32>),
    Shadow(std::ops::Range<u32>),
}

fn create_buffer(device: &wgpu::Device, label: &str, size: u64, storage: bool) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(INSTANCE_SIZE),
        usage: wgpu::BufferUsages::VERTEX
            | wgpu::BufferUsages::COPY_DST
            | if storage {
                wgpu::BufferUsages::STORAGE
            } else {
                wgpu::BufferUsages::empty()
            },
        mapped_at_creation: false,
    })
}

/// How far one layer reaches in a frame, and where its levels switch.
#[derive(Debug, Clone, Copy)]
struct LayerReach {
    lods: usize,
    reach: f32,
    /// The impostor, its bounds, and where it starts and has taken over.
    #[allow(clippy::type_complexity)]
    impostor: Option<(Handle<crate::impostor::GpuImpostor>, (Vec3, f32), f32, f32)>,
    /// Where the meshes stop: at the impostor's end, or at the reach.
    mesh_reach: f32,
    lod_ends: [f32; 4],
}

/// One layer against one view: the camera, or a cascade.
#[derive(Debug, Clone, Copy)]
struct SelectJob {
    reach: LayerReach,
    bounds: (f32, f32),
    /// Which of the frame's lists of near patches is the layer's.
    patches: usize,
    /// The patches of that list the task takes, from and up to.
    run: (usize, usize),
    /// Which layer and view the answer is for, counted over the frame.
    answer: usize,
    cascade: Option<usize>,
}

/// How many instances a task of the selection takes, give or take a patch: enough to be worth
/// a worker's while, few enough that one dense layer is shared out.
const SELECT_RUN: usize = 4096;

/// A layer's near patches in runs of about [`SELECT_RUN`] instances, in order; one empty run
/// for none, so every layer and view has an answer.
fn select_runs(patches: &[&Patch]) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let (mut start, mut held) = (0, 0);
    for (index, patch) in patches.iter().enumerate() {
        held += patch.instances.len();
        if held >= SELECT_RUN {
            runs.push((start, index + 1));
            (start, held) = (index + 1, 0);
        }
    }
    if start < patches.len() || runs.is_empty() {
        runs.push((start, patches.len()));
    }
    runs
}

/// What a [`SelectJob`] found.
#[derive(Debug, Default)]
struct Selected {
    /// The camera's: every instance of a patch in view and near enough for its meshes, for the
    /// culling pass.
    candidates: Vec<InstanceGpu>,
    /// The camera's: those drawn as the impostor.
    impostors: Vec<InstanceGpu>,
    /// A cascade's: the instances it draws, by level.
    shadows: Vec<Vec<InstanceGpu>>,
}

impl Selected {
    /// Adds what the next run of the same layer and view found.
    fn append(&mut self, mut next: Self) {
        self.candidates.append(&mut next.candidates);
        self.impostors.append(&mut next.impostors);
        self.shadows
            .resize_with(self.shadows.len().max(next.shadows.len()), Vec::new);
        for (level, more) in self.shadows.iter_mut().zip(&mut next.shadows) {
            level.append(more);
        }
    }
}

/// The level drawn at `distance`, none past `limit`.
fn level_within(lod_ends: &[f32; 4], lods: usize, distance: f32, limit: f32) -> Option<usize> {
    (distance <= limit).then(|| {
        (0..lods)
            .find(|&l| distance <= lod_ends[l])
            .unwrap_or(lods - 1)
    })
}

impl SelectJob {
    fn select(
        &self,
        patches: &[&Patch],
        camera: Vec3,
        (planes, receivers): (&[Vec4; 6], Option<crate::shadows::CascadeReceivers>),
        sweep: &crate::shadows::ShadowSweep,
        scalability: &crate::scalability::Scalability,
    ) -> Selected {
        let (radius, center_height) = self.bounds;
        let LayerReach {
            lods,
            reach,
            impostor,
            mesh_reach,
            lod_ends,
        } = self.reach;
        let thinned = scalability.foliage_density < 1.0;
        let kept = |instance: &InstanceGpu| {
            !thinned
                || scalability.keeps_foliage([
                    instance.placement[0],
                    instance.placement[1],
                    instance.placement[2],
                ])
        };
        let patch_radius = |patch: &Patch| patch.radius + radius * 4.0;
        let mut found = Selected::default();
        if self.cascade.is_none() {
            for patch in patches {
                if !sphere_in(planes, patch.center, patch_radius(patch)) {
                    continue;
                }
                let away = patch.center.distance(camera);
                // The meshes end where the impostor has taken over: past that there is nothing for
                // the culling pass to keep, and a wood runs on for kilometres.
                if away - patch.radius <= mesh_reach {
                    match thinned {
                        true => found
                            .candidates
                            .extend(patch.instances.iter().filter(|i| kept(i)).copied()),
                        false => found.candidates.extend_from_slice(&patch.instances),
                    }
                }
                let Some((_, (center, radius), start, _)) = impostor else {
                    continue;
                };
                if away + patch.radius <= start {
                    continue;
                }
                for instance in patch.instances.iter().filter(|i| kept(i)) {
                    let scale = instance.placement[3];
                    let base = Vec3::from_slice(&instance.placement[..3]);
                    let distance = base.distance(camera);
                    if distance <= start || distance > reach {
                        continue;
                    }
                    let at = base + Quat::from_array(instance.rotation) * (center * scale);
                    if sphere_in(planes, at, radius * scale.abs()) {
                        found.impostors.push(*instance);
                    }
                }
            }
            if impostor.is_some() {
                found.impostors.sort_by_cached_key(|instance| {
                    let base = Vec3::from_slice(&instance.placement[..3]);
                    base.distance_squared(camera).to_bits()
                });
            }
            return found;
        }
        // A cascade leaves out what cannot darken the slice of the view it is read for, as it
        // does the meshes (`CascadeReceivers`): a wood behind the camera is in the far
        // cascade's box, and its shadows fall behind the camera too.
        let reaches_slice = |center: Vec3, radius: f32| {
            receivers.is_none_or(|slice| slice.reached_by(center, radius, sweep))
        };
        found.shadows = vec![Vec::new(); lods];
        for patch in patches {
            let around = patch_radius(patch);
            if !sphere_in(planes, patch.center, around) || !reaches_slice(patch.center, around) {
                continue;
            }
            for instance in patch.instances.iter().filter(|i| kept(i)) {
                let base = Vec3::from_slice(&instance.placement[..3]);
                let distance = base.distance(camera);
                // Shadows reach the cull distance whatever the impostor has taken over.
                let Some(lod) = level_within(&lod_ends, lods, distance, reach) else {
                    continue;
                };
                let scale = instance.placement[3];
                let center = base + instance.up() * (center_height * scale);
                if sphere_in(planes, center, radius * scale)
                    && reaches_slice(center, radius * scale)
                {
                    found.shadows[lod].push(*instance);
                }
            }
        }
        found
    }
}

/// The frustum's planes, scaled so their normals have unit length (for sphere tests).
fn normalized_planes(view_proj: &Mat4) -> [Vec4; 6] {
    Frustum::new(view_proj)
        .planes()
        .map(|plane| plane / plane.truncate().length().max(f32::EPSILON))
}

fn sphere_in(planes: &[Vec4; 6], center: Vec3, radius: f32) -> bool {
    planes
        .iter()
        .all(|plane| plane.truncate().dot(center) + plane.w >= -radius)
}

/// Replaces the instances of patch `key` (creating it), for layer `layer`.
pub(crate) fn set_patch(
    foliage: &mut GpuFoliage,
    key: u64,
    layer: usize,
    instances: &[FoliageInstanceDesc],
) {
    if layer >= foliage.desc.layers.len() {
        return;
    }
    let gpu: Arc<[InstanceGpu]> = instances
        .iter()
        .map(|instance| InstanceGpu {
            placement: instance.position.extend(instance.scale).to_array(),
            rotation: instance.rotation.normalize().to_array(),
        })
        .collect();
    let (low, high) = instances.iter().fold(
        (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
        |(low, high), instance| (low.min(instance.position), high.max(instance.position)),
    );
    let (center, radius) = if instances.is_empty() {
        (Vec3::ZERO, 0.0)
    } else {
        let max_scale = instances.iter().map(|i| i.scale).fold(0.0f32, f32::max);
        let center = (low + high) * 0.5;
        (center, (high - center).length() + max_scale)
    };
    foliage.patches.insert(
        key,
        Patch {
            layer,
            instances: gpu,
            center,
            radius,
        },
    );
}

impl GpuFoliage {
    /// The instances of the set's layers drawn as virtual geometry (Phase 86d) within their
    /// reach of `camera`: each a model matrix, the cluster DAG and the material it draws with.
    /// `reach` turns a layer's cull distance into the frame's, and `keeps` thins the instances
    /// as the foliage cull does, so a virtual layer obeys the scalability settings a mesh layer
    /// does. In patch-key order, so the frame's instance list does not depend on a hash map.
    pub(crate) fn virtual_instances(
        &self,
        camera: Vec3,
        reach: impl Fn(f32) -> f32,
        keeps: impl Fn([f32; 3]) -> bool,
    ) -> Vec<(Mat4, Handle<crate::VirtualMesh>, Handle<Material>)> {
        let mut out = Vec::new();
        let mut keys: Vec<u64> = self.patches.keys().copied().collect();
        keys.sort_unstable();
        for key in keys {
            let patch = &self.patches[&key];
            let Some(layer) = self.desc.layers.get(patch.layer) else {
                continue;
            };
            let (Some(asset), Some(lod)) = (layer.virtual_geometry, layer.lods.first()) else {
                continue;
            };
            let reach = reach(layer.cull_distance);
            if patch.center.distance(camera) - patch.radius > reach {
                continue;
            }
            for instance in patch.instances.iter() {
                let position = Vec3::from_slice(&instance.placement[..3]);
                if position.distance(camera) > reach || !keeps(position.to_array()) {
                    continue;
                }
                let model = Mat4::from_scale_rotation_translation(
                    Vec3::splat(instance.placement[3]),
                    Quat::from_array(instance.rotation),
                    position,
                );
                out.push((model, asset, lod.material));
            }
        }
        out
    }
}

pub(crate) fn remove_patch(foliage: &mut GpuFoliage, key: u64) -> bool {
    foliage.patches.remove(&key).is_some()
}

/// Sets the time foliage sways at (seconds, rising every frame) and the wind it sways in.
pub(crate) fn set_wind(sway: &mut FoliageSway, seconds: f32, wind: crate::WindFrame) {
    sway.time = (seconds, sway.time.0);
    sway.wind = wind;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_structs_match_the_shaders() {
        assert_eq!(size_of::<InstanceGpu>(), 32);
        assert_eq!(size_of::<WindUniform>(), 112);
        assert_eq!(size_of::<CullUniform>(), 6 * 16 + 4 * 16);
    }

    #[test]
    fn spheres_are_tested_against_normalized_planes() {
        let view_proj =
            ackee_core::math::camera::rh::proj::directx::perspective(
                90f32.to_radians(),
                1.0,
                0.1,
                100.0,
            ) * ackee_core::math::camera::rh::view::look_to_mat4(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y);
        let planes = normalized_planes(&view_proj);
        assert!(sphere_in(&planes, Vec3::new(0.0, 0.0, -10.0), 0.1));
        assert!(!sphere_in(&planes, Vec3::new(0.0, 0.0, 10.0), 1.0));
        // 12 m to the side at 10 m depth: 2 m past the 45° plane, about 1.41 m away from it.
        assert!(!sphere_in(&planes, Vec3::new(12.0, 0.0, -10.0), 1.3));
        assert!(sphere_in(&planes, Vec3::new(12.0, 0.0, -10.0), 1.5));
    }

    /// A cascade leaves out the instances whose shadows fall where the camera reads nothing of
    /// it, and no others; what is left keeps its order, so the buffers are a subset of the ones
    /// drawn without the test.
    #[test]
    fn a_cascade_drops_only_instances_whose_shadows_miss_its_slice() {
        use ackee_core::math::Mat4;
        let projection = ackee_core::math::camera::rh::proj::directx::perspective(
            60f32.to_radians(),
            1.0,
            0.1,
            300.0,
        );
        let camera = Vec3::new(0.0, 2.0, 0.0);
        // Looking along -Z, the sun shining the same way and down: a post behind the camera
        // throws its shadow forward, but only by about its own height.
        let sun = Vec3::new(0.0, -1.0, -1.0).normalize();
        let cascades = crate::shadows::cascades(
            &Mat4::from_translation(camera),
            &projection,
            0.1,
            300.0,
            sun,
            2,
            &crate::shadows::ShadowSettings::default(),
        );
        let sweep = crate::shadows::ShadowSweep {
            direction: sun,
            floor: 0.0,
        };
        let instances: Vec<InstanceGpu> = (-60..=60)
            .map(|z| InstanceGpu {
                placement: [0.0, 0.0, z as f32, 1.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            })
            .collect();
        let patch = Patch {
            layer: 0,
            instances: instances.into(),
            center: Vec3::ZERO,
            radius: 60.0,
        };
        let (radius, height) = (2.0, 2.0);
        let mut dropped = 0;
        for (index, cascade) in cascades.iter().enumerate() {
            let job = SelectJob {
                reach: LayerReach {
                    lods: 1,
                    reach: 200.0,
                    impostor: None,
                    mesh_reach: 200.0,
                    lod_ends: [f32::MAX; 4],
                },
                bounds: (radius, height),
                patches: 0,
                run: (0, 1),
                answer: 0,
                cascade: Some(index),
            };
            let planes = normalized_planes(&cascade.view_proj);
            let pick = |receivers| {
                let found = job.select(
                    &[&patch],
                    camera,
                    (&planes, receivers),
                    &sweep,
                    &crate::scalability::Scalability::default(),
                );
                found.shadows.concat()
            };
            let (all, kept) = (pick(None), pick(cascade.receivers));
            let slice = cascade.receivers.expect("a perspective camera's has one");
            let reached: Vec<InstanceGpu> = all
                .iter()
                .filter(|i| {
                    let base = Vec3::from_slice(&i.placement[..3]);
                    slice.reached_by(base + Vec3::Y * height, radius, &sweep)
                })
                .copied()
                .collect();
            assert_eq!(kept, reached, "cascade {index}");
            assert!(!kept.is_empty(), "cascade {index} draws what is in view");
            dropped += all.len() - kept.len();
        }
        assert!(dropped > 0, "the posts well behind the camera are left out");
    }

    /// However dense a layer, its tasks take every patch once and in order.
    #[test]
    fn a_layers_runs_cover_its_patches_in_order() {
        let patch = |count: usize| Patch {
            layer: 0,
            instances: vec![InstanceGpu::zeroed(); count].into(),
            center: Vec3::ZERO,
            radius: 1.0,
        };
        for counts in [vec![], vec![3], vec![0, 5000, 10, 4086, 1], vec![900; 40]] {
            let patches: Vec<Patch> = counts.iter().map(|&count| patch(count)).collect();
            let runs = select_runs(&patches.iter().collect::<Vec<_>>());
            let mut next = 0;
            for &(start, end) in &runs {
                assert_eq!(start, next, "{counts:?}: {runs:?}");
                next = end;
            }
            assert_eq!(next, patches.len(), "{counts:?}: {runs:?}");
        }
        let dense: Vec<Patch> = (0..40).map(|_| patch(900)).collect();
        assert!(select_runs(&dense.iter().collect::<Vec<_>>()).len() >= 8);
    }
}
