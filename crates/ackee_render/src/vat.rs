//! Vertex animation textures (Phase 63b): crowds of a skinned mesh drawn with no skeleton.
//!
//! [`Renderer::create_vat`](crate::Renderer::create_vat) uploads a baked
//! [`VatAsset`] as two RGBA32F textures, every vertex's position
//! and normal at every frame. An entity with a [`VatRenderer`] draws its mesh once per
//! [`VatInstance`] in one instanced draw: the vertex stage reads its two frames' positions
//! and normals by `vertex_index` and blends them, then turns, scales and moves the result onto
//! the instance. Which frames an instance is between is worked out on the CPU (by the engine,
//! from its clip, time and speed), so the GPU does no clip arithmetic and the two tiers draw
//! the same thing.
//!
//! Instances are vertex attributes (slot 1), as foliage's are, so the Downlevel tier needs no
//! storage buffers, and the textures are read with `textureLoad` in the vertex stage, which
//! both tiers have. Instances outside the view are dropped on the CPU before the draw; the
//! shadow cascades take every instance. The pipelines are built the first frame a crowd is
//! drawn, so a scene without one pays nothing for them.

use std::sync::Arc;

use ackee_asset::vat::VatAsset;
use ackee_core::Handle;
use ackee_core::math::{Mat4, Quat, Vec3, Vec4};
use ackee_ecs::Component;
use bytemuck::{Pod, Zeroable};

use crate::foliage::FoliagePipelineInputs;
use crate::renderer::{GpuMesh, Material, MaterialTemplate};
use crate::shared_pool::PoolSnapshot;

/// One instance as the vertex stage reads it: where it stands and which frames it is between,
/// now and last frame (for the motion vectors).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub struct VatInstance {
    /// xyz: where the mesh's origin goes, in world space; w: its scale.
    pub placement: [f32; 4],
    /// Its rotation, a unit quaternion (xyz, w).
    pub rotation: [f32; 4],
    /// The frame before, the frame after and how far between them, 0 to 1; and last, how far
    /// the instance has faded out towards its crowd's impostor (0 whole, Phase 67c), by the
    /// dither the impostor fades in with.
    pub frames: [f32; 4],
    /// `placement` last frame.
    pub previous_placement: [f32; 4],
    /// `frames` last frame.
    pub previous_frames: [f32; 4],
}

impl VatInstance {
    /// An instance standing still at `frames` (a, b, t).
    pub fn new(position: Vec3, rotation: Quat, scale: f32, frames: (u32, u32, f32)) -> Self {
        let placement = [position.x, position.y, position.z, scale];
        let frames = [frames.0 as f32, frames.1 as f32, frames.2, 0.0];
        Self {
            placement,
            rotation: rotation.to_array(),
            frames,
            previous_placement: placement,
            previous_frames: frames,
        }
    }

    pub fn position(&self) -> Vec3 {
        Vec3::new(self.placement[0], self.placement[1], self.placement[2])
    }

    /// The same instance as its crowd's impostor draws it.
    pub fn impostor(&self) -> crate::ImpostorInstance {
        crate::ImpostorInstance {
            placement: self.placement,
            rotation: self.rotation,
        }
    }
}

const INSTANCE_SIZE: u64 = size_of::<VatInstance>() as u64;

/// Draws a crowd: `mesh` (the mesh the textures were baked from, in the same vertex order)
/// with `material`, once per instance. Instances are in world space, so the entity's
/// transform doesn't apply.
#[derive(Debug, Clone, PartialEq)]
pub struct VatRenderer {
    pub vat: Handle<GpuVat>,
    pub mesh: Handle<GpuMesh>,
    pub material: Handle<Material>,
    pub shadows: bool,
    /// Shared, so a frame takes the list without copying it.
    pub instances: Arc<Vec<VatInstance>>,
    /// The members far enough to be drawn as an impostor instead (Phase 67c).
    pub impostor: Option<VatImpostor>,
}

impl Component for VatRenderer {}

/// A crowd's far members, drawn as an octahedral impostor of its mesh ([`crate::impostor`]):
/// from `distance` out, cross-faded with the members' meshes (whose instances carry the fade)
/// over `fade` metres. The instances are every member from `distance` out; the renderer keeps
/// those in view, and for the shadows (where the crowd casts) those past the fade.
#[derive(Debug, Clone, PartialEq)]
pub struct VatImpostor {
    pub impostor: Handle<crate::GpuImpostor>,
    pub distance: f32,
    pub fade: f32,
    pub instances: Arc<Vec<crate::ImpostorInstance>>,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct VatUniform {
    /// x: vertices a frame, y: the textures' width, z: frames in all.
    info: [u32; 4],
}

/// A baked VAT on the GPU.
#[derive(Debug)]
pub struct GpuVat {
    vertex_count: u32,
    frame_count: u32,
    /// A sphere around every frame's positions at scale 1: its centre and radius.
    center: Vec3,
    radius: f32,
    group: wgpu::BindGroup,
    /// Texels a row: `VAT_WIDTH`, or less on a device whose textures are narrower.
    width: u32,
    _textures: [wgpu::Texture; 2],
    _uniform: wgpu::Buffer,
}

impl GpuVat {
    pub fn vertex_count(&self) -> u32 {
        self.vertex_count
    }

    pub fn frame_count(&self) -> u32 {
        self.frame_count
    }

    /// Texels a row of its textures.
    pub fn width(&self) -> u32 {
        self.width
    }
}

/// One crowd's draw this frame: its instances in the frame's buffer.
#[derive(Debug, Clone)]
struct VatDraw {
    vat: Handle<GpuVat>,
    mesh: Handle<GpuMesh>,
    material: Handle<Material>,
    visible: std::ops::Range<u32>,
    /// Empty for a crowd without shadows.
    shadow: std::ops::Range<u32>,
}

/// A frame's crowds.
#[derive(Debug, Default)]
pub(crate) struct VatFrame {
    draws: Vec<VatDraw>,
    /// Instances in the view, over every crowd.
    pub instances: u32,
    /// Instances drawn into the shadow maps.
    pub shadow_instances: u32,
}

impl VatFrame {
    /// Instanced draws the forward pass makes for crowds: one a crowd in view.
    pub fn forward_draws(&self) -> u32 {
        self.draws.iter().filter(|d| !d.visible.is_empty()).count() as u32
    }
}

struct VatPipelines {
    /// Indexed by `masked as usize * 2 + double_sided as usize`.
    forward: [wgpu::RenderPipeline; 4],
    /// Over the pre-pass's depth, `[opaque, masked]`.
    forward_reuse: [wgpu::RenderPipeline; 2],
    shadow: [wgpu::RenderPipeline; 2],
    motion: [wgpu::RenderPipeline; 2],
}

/// What the pipelines are built from, kept until the first frame that draws a crowd.
struct VatInputs {
    forward_shader: String,
    shadow_shader: String,
    motion_shader: String,
    frame_layout: wgpu::BindGroupLayout,
    material_layout: wgpu::BindGroupLayout,
    shadow_light_layout: wgpu::BindGroupLayout,
    motion_view_layout: wgpu::BindGroupLayout,
    formats: [wgpu::TextureFormat; 6],
    early_feedback: bool,
    cache: Option<wgpu::PipelineCache>,
}

/// The renderer's VAT layouts, its pipelines once a crowd has been drawn, and the frame's
/// instance buffer.
pub(crate) struct VatGpu {
    layout: wgpu::BindGroupLayout,
    inputs: Option<VatInputs>,
    pipelines: Option<VatPipelines>,
    instances: Option<wgpu::Buffer>,
}

impl std::fmt::Debug for VatGpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VatGpu")
            .field("pipelines", &self.pipelines.is_some())
            .finish_non_exhaustive()
    }
}

const MESH_ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
    0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 5 => Float32x4, 6 => Float32x2
];
const INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
    7 => Float32x4, 8 => Float32x4, 9 => Float32x4, 10 => Float32x4, 11 => Float32x4
];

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

impl VatGpu {
    pub fn new(device: &wgpu::Device) -> Self {
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee vat layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture(1),
                texture(2),
            ],
        });
        Self {
            layout,
            inputs: None,
            pipelines: None,
            instances: None,
        }
    }

    /// Takes what the pipelines are built from (again after a shader reload or tier change);
    /// they are built the next time a crowd is drawn.
    pub fn set_inputs(&mut self, inputs: &FoliagePipelineInputs<'_>, shaders: [&str; 3]) {
        self.inputs = Some(VatInputs {
            forward_shader: shaders[0].to_owned(),
            shadow_shader: shaders[1].to_owned(),
            motion_shader: shaders[2].to_owned(),
            frame_layout: inputs.frame_layout.clone(),
            material_layout: inputs.material_layout.clone(),
            shadow_light_layout: inputs.shadow_light_layout.clone(),
            motion_view_layout: inputs.motion_view_layout.clone(),
            formats: [
                inputs.hdr_format,
                inputs.depth_format,
                inputs.velocity_format,
                inputs.depth_copy_format,
                inputs.normal_format,
                inputs.scatter_format,
            ],
            early_feedback: inputs.early_feedback,
            cache: inputs.cache.cloned(),
        });
        self.pipelines = None;
    }

    /// The layout a VAT's bind group is made against.
    pub fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    /// Uploads a baked asset, its bind group made against `layout` ([`VatGpu::layout`]). The
    /// textures are as wide as the device takes, up to `VAT_WIDTH`; an asset with more rows than
    /// the device's 2D textures have is refused with what it would take, rather than made into a
    /// texture the device cannot hold.
    pub fn create(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        asset: &VatAsset,
    ) -> Result<GpuVat, String> {
        let (width, height) =
            asset.texture_size_within(device.limits().max_texture_dimension_2d)?;
        let (positions, normals) = asset.texels_in((width, height));
        let texture = |label, texels: &[[f32; 4]]| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            queue.write_texture(
                texture.as_image_copy(),
                bytemuck::cast_slice(texels),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 16),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            texture
        };
        let position_texture = texture("ackee vat positions", &positions);
        let normal_texture = texture("ackee vat normals", &normals);
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee vat"),
            size: size_of::<VatUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(
            &uniform,
            0,
            bytemuck::bytes_of(&VatUniform {
                info: [asset.vertex_count, width, asset.frame_count, 0],
            }),
        );
        let position_view = position_texture.create_view(&Default::default());
        let normal_view = normal_texture.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee vat"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&position_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&normal_view),
                },
            ],
        });
        let low = Vec3::from(asset.bounds_min);
        let high = Vec3::from(asset.bounds_max);
        let (center, radius) = if low.x <= high.x {
            ((low + high) * 0.5, (high - low).length() * 0.5)
        } else {
            (Vec3::ZERO, 1.0)
        };
        Ok(GpuVat {
            vertex_count: asset.vertex_count,
            frame_count: asset.frame_count,
            center,
            radius,
            group,
            width,
            _textures: [position_texture, normal_texture],
            _uniform: uniform,
        })
    }

    fn build_pipelines(&self, device: &wgpu::Device, inputs: &VatInputs) -> VatPipelines {
        let module = |label, source: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        };
        let forward_shader = module("ackee vat shader", &inputs.forward_shader);
        let shadow_shader = module("ackee vat shadow shader", &inputs.shadow_shader);
        let motion_shader = module("ackee vat motion shader", &inputs.motion_shader);
        let layout = |label, first: &wgpu::BindGroupLayout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[
                    Some(first),
                    Some(&inputs.material_layout),
                    Some(&self.layout),
                ],
                immediate_size: 0,
            })
        };
        let [hdr, depth_format, velocity, depth_copy, normal, scatter] = inputs.formats;
        let buffers = vertex_layouts().map(Some);
        let depth = |bias| wgpu::DepthStencilState {
            format: depth_format,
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
        let cache = inputs.cache.as_ref();
        let forward_layout = layout("ackee vat layout", &inputs.frame_layout);
        let forward = |masked: bool, double_sided: bool, reuse: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ackee vat pipeline"),
                layout: Some(&forward_layout),
                vertex: wgpu::VertexState {
                    module: &forward_shader,
                    entry_point: Some("vs_vat"),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: (!double_sided && !reuse).then_some(wgpu::Face::Back),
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
                    targets: &[target(hdr)],
                }),
                multiview_mask: None,
                cache,
            })
        };
        let shadow_layout = layout("ackee vat shadow layout", &inputs.shadow_light_layout);
        let shadow = |masked: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ackee vat shadow pipeline"),
                layout: Some(&shadow_layout),
                vertex: wgpu::VertexState {
                    module: &shadow_shader,
                    entry_point: Some("vs_vat_shadow"),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                primitive: Default::default(),
                depth_stencil: Some(depth(wgpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 2.0,
                    clamp: 0.0,
                })),
                multisample: Default::default(),
                fragment: masked.then(|| wgpu::FragmentState {
                    module: &shadow_shader,
                    entry_point: Some("fs_vat_shadow_masked"),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                multiview_mask: None,
                cache,
            })
        };
        let motion_layout = layout("ackee vat motion layout", &inputs.motion_view_layout);
        let motion_targets = [
            target(velocity),
            target(depth_copy),
            target(normal),
            target(scatter),
        ];
        let motion = |masked: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ackee vat motion pipeline"),
                layout: Some(&motion_layout),
                vertex: wgpu::VertexState {
                    module: &motion_shader,
                    entry_point: Some("vs_vat_motion"),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                primitive: Default::default(),
                depth_stencil: Some(depth(Default::default())),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &motion_shader,
                    entry_point: Some(if masked {
                        "fs_vat_motion_masked"
                    } else {
                        "fs_vat_motion"
                    }),
                    compilation_options: Default::default(),
                    targets: &motion_targets,
                }),
                multiview_mask: None,
                cache,
            })
        };
        VatPipelines {
            forward: [
                forward(false, false, false),
                forward(false, true, false),
                forward(true, false, false),
                forward(true, true, false),
            ],
            forward_reuse: [forward(false, true, true), forward(true, true, true)],
            shadow: [shadow(false), shadow(true)],
            motion: [motion(false), motion(true)],
        }
    }

    /// Lays out the frame's crowds ([`lay_out`]) and uploads their instances.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        sets: &PoolSnapshot<GpuVat>,
        crowds: &[VatRenderer],
        (camera, view_proj): (Vec3, &Mat4),
    ) -> VatFrame {
        if crowds.is_empty() {
            return VatFrame::default();
        }
        let (frame, data) = lay_out(
            |vat| sets.get(vat).map(|set| (set.center, set.radius)),
            crowds,
            (camera, view_proj),
        );
        if frame.draws.is_empty() {
            return frame;
        }
        let bytes = (data.len() as u64 * INSTANCE_SIZE).max(INSTANCE_SIZE);
        if self.instances.as_ref().is_none_or(|b| b.size() < bytes) {
            self.instances = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee vat instances"),
                size: bytes.next_power_of_two(),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        if let Some(buffer) = &self.instances {
            queue.write_buffer(buffer, 0, bytemuck::cast_slice(&data));
        }
        if self.pipelines.is_none()
            && let Some(inputs) = &self.inputs
        {
            self.pipelines = Some(self.build_pipelines(device, inputs));
        }
        frame
    }

    #[allow(clippy::too_many_arguments)]
    fn draw<'p>(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        draw: &VatDraw,
        sets: &PoolSnapshot<GpuVat>,
        meshes: (
            &PoolSnapshot<GpuMesh>,
            Option<&crate::geometry::GeometryArena>,
        ),
        materials: &PoolSnapshot<Material>,
        pipeline: &dyn Fn(bool, bool) -> Option<&'p wgpu::RenderPipeline>,
        range: std::ops::Range<u32>,
    ) {
        if range.is_empty() {
            return;
        }
        let (meshes, arena) = meshes;
        let (Some(set), Some(mesh), Some(material), Some(instances)) = (
            sets.get(draw.vat),
            meshes.get(draw.mesh),
            materials.get(draw.material),
            self.instances.as_ref(),
        ) else {
            return;
        };
        let Some((vertices, indices)) = mesh
            .buffers(draw.mesh, arena)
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
        pass.set_bind_group(2, &set.group, &[]);
        pass.set_vertex_buffer(0, vertices);
        pass.set_vertex_buffer(
            1,
            instances.slice(
                u64::from(range.start) * INSTANCE_SIZE..u64::from(range.end) * INSTANCE_SIZE,
            ),
        );
        pass.set_index_buffer(indices, wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..mesh.index_count(), 0, 0..range.end - range.start);
    }

    /// Draws the frame's crowds into the forward pass; with `reuse`, tested against the
    /// pre-pass's depth.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_forward(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame_group: &wgpu::BindGroup,
        sets: &PoolSnapshot<GpuVat>,
        frame: &VatFrame,
        meshes: (
            &PoolSnapshot<GpuMesh>,
            Option<&crate::geometry::GeometryArena>,
        ),
        materials: &PoolSnapshot<Material>,
        reuse: bool,
    ) {
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        for draw in &frame.draws {
            pass.set_bind_group(0, frame_group, &[]);
            self.draw(
                pass,
                draw,
                sets,
                meshes,
                materials,
                &|masked, double_sided| {
                    Some(match reuse {
                        true => &pipelines.forward_reuse[usize::from(masked)],
                        false => {
                            &pipelines.forward[usize::from(masked) * 2 + usize::from(double_sided)]
                        }
                    })
                },
                draw.visible.clone(),
            );
        }
    }

    /// Draws the frame's crowds into the depth and motion pre-pass.
    pub fn draw_motion(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        view_group: &wgpu::BindGroup,
        sets: &PoolSnapshot<GpuVat>,
        frame: &VatFrame,
        meshes: (
            &PoolSnapshot<GpuMesh>,
            Option<&crate::geometry::GeometryArena>,
        ),
        materials: &PoolSnapshot<Material>,
    ) {
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        for draw in &frame.draws {
            pass.set_bind_group(0, view_group, &[]);
            self.draw(
                pass,
                draw,
                sets,
                meshes,
                materials,
                &|masked, _| Some(&pipelines.motion[usize::from(masked)]),
                draw.visible.clone(),
            );
        }
    }

    /// Draws the frame's crowds with shadows into a shadow view.
    pub fn draw_shadow(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        light: (&wgpu::BindGroup, u32),
        sets: &PoolSnapshot<GpuVat>,
        frame: &VatFrame,
        meshes: (
            &PoolSnapshot<GpuMesh>,
            Option<&crate::geometry::GeometryArena>,
        ),
        materials: &PoolSnapshot<Material>,
    ) {
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        for draw in &frame.draws {
            pass.set_bind_group(0, light.0, &[light.1]);
            self.draw(
                pass,
                draw,
                sets,
                meshes,
                materials,
                &|masked, _| Some(&pipelines.shadow[usize::from(masked)]),
                draw.shadow.clone(),
            );
        }
    }
}

/// Lays out a frame's crowds on the CPU: each crowd's instances in the view, then (for a crowd
/// with shadows) all of them, in one list, in the order the crowds came in. `bounds` gives a
/// set's sphere at scale 1, or `None` for a set that is gone (its crowd is skipped).
///
/// A crowd with an impostor (Phase 67c) gives each instance inside the impostor's fade the
/// share of its dither it keeps, measured from `camera` as the impostor's own fade is, so the
/// two cover each pixel once; instances past the fade are left to the impostor, in the view and
/// in the shadows.
///
/// This is all the CPU does for a crowd each frame, and what Phase 63b's budget is measured
/// on: one sphere test and one copy an instance, then one instanced draw a crowd.
fn lay_out(
    bounds: impl Fn(Handle<GpuVat>) -> Option<(Vec3, f32)>,
    crowds: &[VatRenderer],
    (camera, view_proj): (Vec3, &Mat4),
) -> (VatFrame, Vec<VatInstance>) {
    let mut frame = VatFrame::default();
    let planes = normalized_planes(view_proj);
    let mut data: Vec<VatInstance> = Vec::with_capacity(
        crowds
            .iter()
            .map(|c| c.instances.len() * (1 + usize::from(c.shadows)))
            .sum(),
    );
    for crowd in crowds {
        let Some((center, radius)) = bounds(crowd.vat) else {
            continue;
        };
        // Where the impostor takes over, and how much of each instance its mesh keeps.
        let range = crowd.impostor.as_ref().map(|far| {
            let start = far.distance.max(0.0);
            (start, start + far.fade.max(1e-3))
        });
        let kept = |instance: &VatInstance| -> Option<f32> {
            let Some((start, end)) = range else {
                return Some(1.0);
            };
            let fade = ((end - instance.position().distance(camera)) / (end - start)).min(1.0);
            (fade > 0.0).then_some(fade)
        };
        let start = data.len() as u32;
        data.extend(crowd.instances.iter().filter_map(|instance| {
            let scale = instance.placement[3];
            let at = instance.position() + Quat::from_array(instance.rotation) * (center * scale);
            if !sphere_in(&planes, at, radius * scale.abs()) {
                return None;
            }
            let fade = kept(instance)?;
            let mut instance = *instance;
            instance.frames[3] = 1.0 - fade;
            Some(instance)
        }));
        let visible = start..data.len() as u32;
        let shadow_start = data.len() as u32;
        if crowd.shadows {
            match range {
                None => data.extend_from_slice(&crowd.instances),
                Some(_) => data.extend(crowd.instances.iter().filter(|i| kept(i).is_some())),
            }
        }
        let shadow = shadow_start..data.len() as u32;
        frame.instances += visible.len() as u32;
        frame.shadow_instances += shadow.len() as u32;
        if visible.is_empty() && shadow.is_empty() {
            continue;
        }
        frame.draws.push(VatDraw {
            vat: crowd.vat,
            mesh: crowd.mesh,
            material: crowd.material,
            visible,
            shadow,
        });
    }
    (frame, data)
}

fn normalized_planes(view_proj: &Mat4) -> [Vec4; 6] {
    crate::gpu_scene::Frustum::new(view_proj)
        .planes()
        .map(|plane| plane / plane.truncate().length().max(f32::EPSILON))
}

fn sphere_in(planes: &[Vec4; 6], center: Vec3, radius: f32) -> bool {
    planes
        .iter()
        .all(|p| p.truncate().dot(center) + p.w >= -radius)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instances_are_five_vectors() {
        assert_eq!(INSTANCE_SIZE, 80);
        assert_eq!(INSTANCE_ATTRIBUTES.len(), 5);
    }

    fn crowd(instances: Vec<VatInstance>, shadows: bool) -> VatRenderer {
        VatRenderer {
            vat: Handle::from_raw_parts(0, 0),
            mesh: Handle::from_raw_parts(0, 0),
            material: Handle::from_raw_parts(0, 0),
            shadows,
            instances: Arc::new(instances),
            impostor: None,
        }
    }

    /// Ten thousand instances on a 100 x 100 grid, a camera over one corner: those in view
    /// are kept in order, the shadows take them all, one draw is made, and the layout fits
    /// well inside a frame even in a debug build.
    #[test]
    fn ten_thousand_instances_lay_out_in_budget() {
        let instances: Vec<VatInstance> = (0..10_000)
            .map(|i| {
                let (x, z) = ((i % 100) as f32, (i / 100) as f32);
                VatInstance::new(
                    Vec3::new(x, 0.0, z),
                    Quat::IDENTITY,
                    1.0,
                    (i % 30, i % 30 + 1, 0.5),
                )
            })
            .collect();
        let view = ackee_core::math::camera::rh::view::look_at_mat4(
            Vec3::new(-5.0, 20.0, -5.0),
            Vec3::new(20.0, 0.0, 20.0),
            Vec3::Y,
        );
        let proj =
            ackee_core::math::camera::rh::proj::directx::perspective(1.0, 16.0 / 9.0, 0.1, 200.0);
        let crowds = [crowd(instances, true)];
        let bounds = |_| Some((Vec3::new(0.0, 1.0, 0.0), 1.0));
        let started = std::time::Instant::now();
        let mut best = std::time::Duration::MAX;
        let mut laid = None;
        for _ in 0..5 {
            let t = std::time::Instant::now();
            laid = Some(lay_out(bounds, &crowds, (Vec3::ZERO, &(proj * view))));
            best = best.min(t.elapsed());
        }
        let (frame, data) = laid.unwrap();
        assert!(started.elapsed().as_secs() < 5);
        assert_eq!(frame.draws.len(), 1);
        assert_eq!(frame.forward_draws(), 1);
        assert!(
            frame.instances > 100 && frame.instances < 10_000,
            "{}",
            frame.instances
        );
        assert_eq!(frame.shadow_instances, 10_000);
        assert_eq!(data.len() as u32, frame.instances + 10_000);
        // In view: kept in the order they came.
        let visible = &data[..frame.instances as usize];
        assert!(visible.windows(2).all(|w| {
            (w[0].placement[2], w[0].placement[0]) < (w[1].placement[2], w[1].placement[0])
        }));
        assert!(
            best.as_micros() < 8_000,
            "{best:?} to lay out 10,000 instances"
        );
    }

    #[test]
    fn a_crowd_out_of_view_and_without_shadows_draws_nothing() {
        let crowds = [crowd(
            vec![VatInstance::new(
                Vec3::new(0.0, 0.0, 50.0),
                Quat::IDENTITY,
                1.0,
                (0, 0, 0.0),
            )],
            false,
        )];
        let view = ackee_core::math::camera::rh::view::look_at_mat4(
            Vec3::ZERO,
            Vec3::new(0.0, 0.0, -1.0),
            Vec3::Y,
        );
        let proj = ackee_core::math::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0);
        let view_proj = proj * view;
        let (frame, data) = lay_out(
            |_| Some((Vec3::ZERO, 1.0)),
            &crowds,
            (Vec3::ZERO, &view_proj),
        );
        assert!(frame.draws.is_empty() && data.is_empty());
        // A set that is gone skips its crowd.
        let (frame, _) = lay_out(|_| None, &crowds, (Vec3::ZERO, &view_proj));
        assert!(frame.draws.is_empty());
    }
}
