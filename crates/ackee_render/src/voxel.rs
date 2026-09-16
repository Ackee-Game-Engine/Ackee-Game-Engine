//! The voxel clipmap: the scene around the camera as voxels, which the dynamic global
//! illumination passes trace instead of the triangles ([ADR 0029](../../../docs/adr/0029-voxel-clipmap.md)).
//!
//! [`VOXEL_CASCADES`] cascades of [`VOXEL_RESOLUTION`]³ voxels sit around the camera, each one
//! four times coarser and four times wider than the last. A cascade's corner snaps to its own
//! voxel size, so what a voxel holds doesn't shimmer as the camera moves.
//!
//! A frame rebuilds them in three compute passes:
//! 1. **Clear** empties the atomic buffers a voxel's albedo, normal and emissive light pack
//!    into.
//! 2. **Voxelize** ([`voxel_scene.wgsl`](../shaders/voxel_scene.wgsl)) runs once per object
//!    and cascade the object reaches, a thread per triangle, writing with `atomicMax`. Two
//!    surfaces in one voxel therefore always leave the same one behind, whatever order the
//!    threads run in, and two runs of a frame voxelize identically.
//! 3. **Resolve** unpacks the buffers into three 3D textures the tracing passes sample. The
//!    cascades stack along Z, so one texture serves all of them.
//!
//! The Full tier only: the passes need compute shaders and storage buffers. Skinned meshes and
//! textured albedo aren't voxelized yet — a material's base color factor stands for its
//! surface.

use std::borrow::Cow;
use std::collections::HashMap;

use ackee_core::math::{Mat4, Vec3};
use ackee_core::{Handle, Pool};
use bytemuck::{Pod, Zeroable};

use crate::gpu_scene::Aabb;
use crate::post::HDR_FORMAT;
use crate::renderer::GpuMesh;

/// Voxels along each axis of a cascade. Must match `common/voxel.wgsl`.
pub const VOXEL_RESOLUTION: u32 = 64;
/// Cascades around the camera, from the finest to the coarsest.
pub const VOXEL_CASCADES: usize = 3;
/// Voxels in one cascade.
pub const VOXELS_PER_CASCADE: usize =
    (VOXEL_RESOLUTION * VOXEL_RESOLUTION * VOXEL_RESOLUTION) as usize;
/// How much coarser each cascade is than the one before it.
const CASCADE_RATIO: f32 = 4.0;
/// Voxelize dispatches in a frame at most (objects times the cascades they reach). Objects
/// past it are left out of the clipmap rather than growing the buffer mid-frame.
const MAX_DISPATCHES: usize = 768;
/// Bytes per object entry in the dynamic-offset uniform buffer. A multiple of every device's
/// `min_uniform_buffer_offset_alignment`.
const OBJECT_STRIDE: u64 = 256;
/// Channels in the packed buffer: albedo, normals and emissive light.
const VOXEL_CHANNELS: u64 = 3;
/// Triangles per voxelize workgroup (`@workgroup_size(64)`).
const TRIANGLES_PER_GROUP: u32 = 64;

/// Whether the clipmap is built, and how finely it holds the scene.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoxelSettings {
    /// Whether a frame voxelizes the scene. Off by default: dynamic global illumination turns
    /// it on, and the Voxels debug view builds it while it is shown, so a game that uses
    /// neither pays nothing.
    pub enabled: bool,
    /// The finest cascade's voxel size in meters. The cascade around the camera is
    /// [`VOXEL_RESOLUTION`] of them wide, and each cascade after it four times that.
    pub voxel_size: f32,
}

impl Default for VoxelSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            voxel_size: 0.25,
        }
    }
}

impl VoxelSettings {
    /// A cascade's voxel size in meters.
    pub fn voxel_size_of(&self, cascade: usize) -> f32 {
        self.voxel_size * CASCADE_RATIO.powi(cascade as i32)
    }

    /// How wide a cascade is in meters.
    pub fn extent_of(&self, cascade: usize) -> f32 {
        self.voxel_size_of(cascade) * VOXEL_RESOLUTION as f32
    }
}

/// One cascade's placement: where its minimum corner sits and how big its voxels are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoxelCascade {
    pub origin: Vec3,
    pub voxel_size: f32,
}

impl VoxelCascade {
    /// The cascade around `camera` with voxels of `voxel_size`, its corner snapped to a whole
    /// voxel so that a voxel keeps covering the same piece of the world as the camera moves.
    pub fn around(camera: Vec3, voxel_size: f32) -> Self {
        let extent = VOXEL_RESOLUTION as f32 * voxel_size;
        let corner = camera - Vec3::splat(extent * 0.5);
        Self {
            origin: (corner / voxel_size).floor() * voxel_size,
            voxel_size,
        }
    }

    /// The corner past the last voxel.
    pub fn end(&self) -> Vec3 {
        self.origin + Vec3::splat(VOXEL_RESOLUTION as f32 * self.voxel_size)
    }

    /// Whether a world-space box reaches into the cascade.
    fn reaches(&self, min: Vec3, max: Vec3) -> bool {
        let end = self.end();
        min.x < end.x
            && max.x > self.origin.x
            && min.y < end.y
            && max.y > self.origin.y
            && min.z < end.z
            && max.z > self.origin.z
    }
}

/// A cascade of the clipmap read back from the GPU, for tests and tools.
#[derive(Debug, Clone, PartialEq)]
pub struct VoxelSnapshot {
    pub cascade: VoxelCascade,
    /// One RGBA per voxel, x fastest then y then z. The fourth channel is 255 where a surface
    /// wrote the voxel and 0 where none did.
    pub albedo: Vec<[u8; 4]>,
}

impl VoxelSnapshot {
    /// A voxel's albedo and opacity, or zeros outside the cascade.
    pub fn at(&self, [x, y, z]: [u32; 3]) -> [u8; 4] {
        if x >= VOXEL_RESOLUTION || y >= VOXEL_RESOLUTION || z >= VOXEL_RESOLUTION {
            return [0; 4];
        }
        let index = (x + y * VOXEL_RESOLUTION + z * VOXEL_RESOLUTION * VOXEL_RESOLUTION) as usize;
        self.albedo[index]
    }

    /// Whether a surface wrote the voxel a world position falls in.
    pub fn filled(&self, position: Vec3) -> bool {
        self.coord_of(position)
            .is_some_and(|coord| self.at(coord)[3] > 0)
    }

    /// The voxel a world position falls in, or `None` outside the cascade.
    pub fn coord_of(&self, position: Vec3) -> Option<[u32; 3]> {
        let coord = (position - self.cascade.origin) / self.cascade.voxel_size;
        let last = VOXEL_RESOLUTION as f32;
        (coord.min_element() >= 0.0 && coord.max_element() < last).then_some([
            coord.x as u32,
            coord.y as u32,
            coord.z as u32,
        ])
    }

    /// How many voxels hold a surface.
    pub fn filled_count(&self) -> usize {
        self.albedo.iter().filter(|texel| texel[3] > 0).count()
    }
}

/// Where a frame looks from, which places the cascades and lights the debug view.
#[derive(Debug, Clone, Copy)]
pub(crate) struct VoxelView {
    pub camera: Vec3,
    pub inverse_view_proj: Mat4,
    /// The direction the main light travels.
    pub sun: Vec3,
}

/// An object to voxelize: a mesh, where it is, and the surface it stands for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct VoxelObject {
    pub mesh: Handle<GpuMesh>,
    pub model: Mat4,
    /// The mesh's local-space bounds.
    pub bounds: Aabb,
    pub base_color: [f32; 4],
    pub emissive: [f32; 3],
}

/// The compute and debug shaders' preprocessed sources.
pub(crate) struct VoxelShaders<'a> {
    pub clear: &'a str,
    pub scene: &'a str,
    pub resolve: &'a str,
    pub debug: &'a str,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FrameUniform {
    inverse_view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    sun: [f32; 4],
    cascades: [[f32; 4]; VOXEL_CASCADES],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ObjectUniform {
    model: [[f32; 4]; 4],
    base_color: [f32; 4],
    emissive: [f32; 4],
    /// x: triangles, y: the cascade to voxelize into
    counts: [u32; 4],
}

struct Layouts {
    clear: wgpu::BindGroupLayout,
    scene: wgpu::BindGroupLayout,
    resolve: wgpu::BindGroupLayout,
    debug: wgpu::BindGroupLayout,
}

struct Pipelines {
    clear: wgpu::ComputePipeline,
    scene: wgpu::ComputePipeline,
    resolve: wgpu::ComputePipeline,
    debug: wgpu::RenderPipeline,
}

/// The scene as voxels around the camera.
pub(crate) struct VoxelClipmap {
    settings: VoxelSettings,
    cascades: [VoxelCascade; VOXEL_CASCADES],
    frame: wgpu::Buffer,
    objects: wgpu::Buffer,
    /// The packed albedo, normals and emissive light the voxelize pass writes with atomics,
    /// one channel after the other in one buffer (a compute stage binds four at most).
    packed: wgpu::Buffer,
    /// The resolved albedo, the one cascade snapshots read back. The normal and emissive
    /// textures stay alive in the bind groups that use them.
    albedo: wgpu::Texture,
    /// The resolved albedo, normals and emissive light.
    views: [wgpu::TextureView; 3],
    layouts: Layouts,
    pipelines: Pipelines,
    clear_group: wgpu::BindGroup,
    resolve_group: wgpu::BindGroup,
    debug_group: wgpu::BindGroup,
    /// This frame's voxelize dispatches: a mesh's bind group, its object entry's offset into
    /// [`Self::objects`], and the workgroups its triangles need.
    dispatches: Vec<(wgpu::BindGroup, u32, u32)>,
}

impl VoxelClipmap {
    pub fn new(
        device: &wgpu::Device,
        shaders: &VoxelShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let voxels = (VOXELS_PER_CASCADE * VOXEL_CASCADES) as u64;
        let packed = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee voxels"),
            size: voxels * VOXEL_CHANNELS * 4,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let frame = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee voxel frame"),
            size: size_of::<FrameUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let objects = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee voxel objects"),
            size: MAX_DISPATCHES as u64 * OBJECT_STRIDE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let texture = |what: &str, format| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(&format!("ackee voxel {what}")),
                size: wgpu::Extent3d {
                    width: VOXEL_RESOLUTION,
                    height: VOXEL_RESOLUTION,
                    depth_or_array_layers: VOXEL_RESOLUTION * VOXEL_CASCADES as u32,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format,
                usage: wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
        };
        let albedo = texture("albedo", wgpu::TextureFormat::Rgba8Unorm);
        let normal = texture("normals", wgpu::TextureFormat::Rgba8Snorm);
        let emissive = texture("emissive", wgpu::TextureFormat::Rgba16Float);
        let views = [&albedo, &normal, &emissive].map(|t| t.create_view(&Default::default()));
        let layouts = Layouts::new(device);
        let pipelines = Pipelines::new(device, &layouts, shaders, cache);
        let clear_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee voxel clear"),
            layout: &layouts.clear,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: packed.as_entire_binding(),
            }],
        });
        let mut resolve_entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: packed.as_entire_binding(),
        }];
        resolve_entries.extend((0..3).map(|i| wgpu::BindGroupEntry {
            binding: 1 + i as u32,
            resource: wgpu::BindingResource::TextureView(&views[i]),
        }));
        let resolve_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee voxel resolve"),
            layout: &layouts.resolve,
            entries: &resolve_entries,
        });
        let debug_group = debug_bind_group(device, &layouts.debug, &frame, &views);
        Self {
            settings: VoxelSettings::default(),
            cascades: cascades_around(Vec3::ZERO, VoxelSettings::default()),
            frame,
            objects,
            packed,
            albedo,
            views,
            layouts,
            pipelines,
            clear_group,
            resolve_group,
            debug_group,
            dispatches: Vec::new(),
        }
    }

    /// The resolved albedo, which the frame graph imports so that the voxelize passes count
    /// as work whether or not this frame traces the clipmap.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.views[0]
    }

    pub fn settings(&self) -> VoxelSettings {
        self.settings
    }

    pub fn set_settings(&mut self, settings: VoxelSettings) {
        self.settings = settings;
    }

    /// Rebuilds the pipelines from new shaders. The bind groups outlive them: every layout is
    /// spelled out rather than taken from a pipeline.
    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: &VoxelShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        self.pipelines = Pipelines::new(device, &self.layouts, shaders, cache);
    }

    /// Places the cascades around the camera and works out what to voxelize. Objects are taken
    /// in the order they are given, so a frame's clipmap doesn't depend on timing.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: VoxelView,
        objects: &[VoxelObject],
        meshes: &Pool<GpuMesh>,
    ) {
        let VoxelView {
            camera,
            inverse_view_proj,
            sun,
        } = view;
        self.cascades = cascades_around(camera, self.settings);
        queue.write_buffer(
            &self.frame,
            0,
            bytemuck::bytes_of(&FrameUniform {
                inverse_view_proj: inverse_view_proj.to_cols_array_2d(),
                camera: [camera.x, camera.y, camera.z, 0.0],
                sun: [sun.x, sun.y, sun.z, 0.0],
                cascades: self
                    .cascades
                    .map(|c| [c.origin.x, c.origin.y, c.origin.z, c.voxel_size]),
            }),
        );
        self.dispatches.clear();
        let mut entries: Vec<u8> = Vec::new();
        let mut groups: HashMap<Handle<GpuMesh>, wgpu::BindGroup> = HashMap::new();
        for (cascade, placement) in self.cascades.iter().enumerate() {
            for object in objects {
                let (min, max) = world_bounds(&object.model, &object.bounds);
                if !placement.reaches(min, max) {
                    continue;
                }
                let Some(mesh) = meshes.get(object.mesh) else {
                    continue;
                };
                let triangles = mesh.index_count() / 3;
                if triangles == 0 || self.dispatches.len() >= MAX_DISPATCHES {
                    continue;
                }
                let group = groups.entry(object.mesh).or_insert_with(|| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("ackee voxelize"),
                        layout: &self.layouts.scene,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: self.frame.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: &self.objects,
                                    offset: 0,
                                    size: wgpu::BufferSize::new(size_of::<ObjectUniform>() as u64),
                                }),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: mesh.vertex_buffer().as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: mesh.index_buffer().as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 4,
                                resource: self.packed.as_entire_binding(),
                            },
                        ],
                    })
                });
                let offset = (self.dispatches.len() as u64 * OBJECT_STRIDE) as u32;
                entries.resize(offset as usize, 0);
                entries.extend_from_slice(bytemuck::bytes_of(&ObjectUniform {
                    model: object.model.to_cols_array_2d(),
                    base_color: object.base_color,
                    emissive: [
                        object.emissive[0],
                        object.emissive[1],
                        object.emissive[2],
                        0.0,
                    ],
                    counts: [triangles, cascade as u32, 0, 0],
                }));
                self.dispatches.push((
                    group.clone(),
                    offset,
                    triangles.div_ceil(TRIANGLES_PER_GROUP),
                ));
            }
        }
        if !entries.is_empty() {
            queue.write_buffer(&self.objects, 0, &entries);
        }
    }

    /// Records the clear, voxelize and resolve passes. Runs even with nothing to voxelize, so
    /// that the clipmap holds this frame's scene and not the last one's.
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder) {
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee voxel clear"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipelines.clear);
            pass.set_bind_group(0, &self.clear_group, &[]);
            let voxels = (VOXELS_PER_CASCADE * VOXEL_CASCADES) as u32;
            pass.dispatch_workgroups((voxels * VOXEL_CHANNELS as u32).div_ceil(64), 1, 1);
        }
        if !self.dispatches.is_empty() {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee voxelize"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipelines.scene);
            for (group, offset, workgroups) in &self.dispatches {
                pass.set_bind_group(0, group, &[*offset]);
                pass.dispatch_workgroups(*workgroups, 1, 1);
            }
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee voxel resolve"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipelines.resolve);
            pass.set_bind_group(0, &self.resolve_group, &[]);
            let groups = VOXEL_RESOLUTION.div_ceil(4);
            pass.dispatch_workgroups(groups, groups, groups * VOXEL_CASCADES as u32);
        }
    }

    /// Draws the Voxels debug view over `target`.
    pub fn draw_debug(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee voxel debug"),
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
        pass.set_pipeline(&self.pipelines.debug);
        pass.set_bind_group(0, &self.debug_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Reads a cascade's albedo back (blocks on the GPU).
    pub fn snapshot(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cascade: usize,
    ) -> VoxelSnapshot {
        let bytes = (VOXELS_PER_CASCADE * 4) as u64;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee voxel readback"),
            size: bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.albedo,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: cascade as u32 * VOXEL_RESOLUTION,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(VOXEL_RESOLUTION * 4),
                    rows_per_image: Some(VOXEL_RESOLUTION),
                },
            },
            wgpu::Extent3d {
                width: VOXEL_RESOLUTION,
                height: VOXEL_RESOLUTION,
                depth_or_array_layers: VOXEL_RESOLUTION,
            },
        );
        queue.submit([encoder.finish()]);
        staging.map_async(wgpu::MapMode::Read, .., |_| {});
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the device polls");
        let data = staging.get_mapped_range(..).expect("mapped").to_vec();
        VoxelSnapshot {
            cascade: self.cascades[cascade],
            albedo: data.as_chunks::<4>().0.to_vec(),
        }
    }
}

/// The cascades around a camera, from the finest to the coarsest.
fn cascades_around(camera: Vec3, settings: VoxelSettings) -> [VoxelCascade; VOXEL_CASCADES] {
    std::array::from_fn(|cascade| VoxelCascade::around(camera, settings.voxel_size_of(cascade)))
}

/// A mesh's bounds in world space.
fn world_bounds(model: &Mat4, bounds: &Aabb) -> (Vec3, Vec3) {
    let center = model.transform_point3((bounds.min + bounds.max) * 0.5);
    let half = (bounds.max - bounds.min) * 0.5;
    let axes = [model.x_axis, model.y_axis, model.z_axis].map(|a| a.truncate().abs());
    let extent = axes[0] * half.x + axes[1] * half.y + axes[2] * half.z;
    (center - extent, center + extent)
}

fn debug_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frame: &wgpu::Buffer,
    views: &[wgpu::TextureView; 3],
) -> wgpu::BindGroup {
    let mut entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: frame.as_entire_binding(),
    }];
    entries.extend((0..3).map(|i| wgpu::BindGroupEntry {
        binding: 1 + i as u32,
        resource: wgpu::BindingResource::TextureView(&views[i]),
    }));
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ackee voxel debug"),
        layout,
        entries: &entries,
    })
}

impl Layouts {
    fn new(device: &wgpu::Device) -> Self {
        let compute = wgpu::ShaderStages::COMPUTE;
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let uniform = |binding, dynamic, size| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: dynamic,
                min_binding_size: wgpu::BufferSize::new(size),
            },
            count: None,
        };
        let storage_texture = |binding, format| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format,
                view_dimension: wgpu::TextureViewDimension::D3,
            },
            count: None,
        };
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        Self {
            clear: layout("ackee voxel clear", &[storage(0, false)]),
            scene: layout(
                "ackee voxelize",
                &[
                    uniform(0, false, size_of::<FrameUniform>() as u64),
                    uniform(1, true, size_of::<ObjectUniform>() as u64),
                    storage(2, true),
                    storage(3, true),
                    storage(4, false),
                ],
            ),
            resolve: layout(
                "ackee voxel resolve",
                &[
                    storage(0, true),
                    storage_texture(1, wgpu::TextureFormat::Rgba8Unorm),
                    storage_texture(2, wgpu::TextureFormat::Rgba8Snorm),
                    storage_texture(3, wgpu::TextureFormat::Rgba16Float),
                ],
            ),
            debug: layout("ackee voxel debug", &{
                let texture = |binding| wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                };
                [
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: wgpu::BufferSize::new(
                                size_of::<FrameUniform>() as u64
                            ),
                        },
                        count: None,
                    },
                    texture(1),
                    texture(2),
                    texture(3),
                ]
            }),
        }
    }
}

impl Pipelines {
    fn new(
        device: &wgpu::Device,
        layouts: &Layouts,
        shaders: &VoxelShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let module = |label, source: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
            })
        };
        let compute = |label, source: &str, entry, layout: &wgpu::BindGroupLayout| {
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                module: &module(label, source),
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache,
            })
        };
        let debug_module = module("ackee voxel debug", shaders.debug);
        let debug_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee voxel debug"),
            bind_group_layouts: &[Some(&layouts.debug)],
            immediate_size: 0,
        });
        Self {
            clear: compute(
                "ackee voxel clear",
                shaders.clear,
                "cs_clear",
                &layouts.clear,
            ),
            scene: compute(
                "ackee voxelize",
                shaders.scene,
                "cs_voxelize",
                &layouts.scene,
            ),
            resolve: compute(
                "ackee voxel resolve",
                shaders.resolve,
                "cs_resolve",
                &layouts.resolve,
            ),
            debug: device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ackee voxel debug"),
                layout: Some(&debug_layout),
                vertex: wgpu::VertexState {
                    module: &debug_module,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &debug_module,
                    entry_point: Some("fs_voxels"),
                    compilation_options: Default::default(),
                    targets: &[Some(HDR_FORMAT.into())],
                }),
                multiview_mask: None,
                cache,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cascades_snap_to_whole_voxels_around_the_camera() {
        let settings = VoxelSettings::default();
        for camera in [
            Vec3::ZERO,
            Vec3::new(1.13, -7.4, 200.0),
            Vec3::new(-1_000.5, 0.0, 0.25),
        ] {
            let cascades = cascades_around(camera, settings);
            let mut extent = 0.0f32;
            for (index, cascade) in cascades.iter().enumerate() {
                assert_eq!(cascade.voxel_size, 0.25 * 4f32.powi(index as i32));
                let voxels = cascade.origin / cascade.voxel_size;
                for axis in [voxels.x, voxels.y, voxels.z] {
                    assert_eq!(axis, axis.round(), "{cascade:?} is not on whole voxels");
                }
                // The camera is inside, and no more than a voxel off the middle.
                let end = cascade.end();
                assert!(camera.cmpge(cascade.origin).all() && camera.cmplt(end).all());
                let middle = (cascade.origin + end) * 0.5;
                assert!((camera - middle).abs().max_element() <= cascade.voxel_size);
                assert!(end.x - cascade.origin.x > extent);
                extent = end.x - cascade.origin.x;
            }
            assert_eq!(extent, settings.extent_of(VOXEL_CASCADES - 1));
        }
    }

    #[test]
    fn a_cascade_moves_by_whole_voxels_as_the_camera_creeps() {
        let coarse = VoxelSettings {
            voxel_size: 1.0,
            ..Default::default()
        };
        let first = VoxelCascade::around(Vec3::ZERO, coarse.voxel_size);
        // A tenth of a voxel leaves the cascade where it was.
        let creep = VoxelCascade::around(Vec3::new(0.1, 0.0, 0.0), coarse.voxel_size);
        assert_eq!(first, creep);
        let stepped = VoxelCascade::around(Vec3::new(1.0, 0.0, 0.0), coarse.voxel_size);
        assert_eq!(stepped.origin - first.origin, Vec3::X);
    }

    #[test]
    fn a_cascade_only_takes_objects_that_reach_it() {
        let cascade = VoxelCascade::around(Vec3::ZERO, 1.0);
        let half = VOXEL_RESOLUTION as f32 * 0.5;
        assert!(cascade.reaches(Vec3::splat(-1.0), Vec3::splat(1.0)));
        assert!(cascade.reaches(Vec3::splat(-1000.0), Vec3::splat(1000.0)));
        assert!(!cascade.reaches(
            Vec3::new(half + 1.0, 0.0, 0.0),
            Vec3::new(half + 2.0, 1.0, 1.0)
        ));
        assert!(!cascade.reaches(
            Vec3::new(0.0, -half - 5.0, 0.0),
            Vec3::new(1.0, -half - 1.0, 1.0)
        ));
    }

    #[test]
    fn world_bounds_grow_with_the_transform() {
        let bounds = Aabb {
            min: Vec3::splat(-1.0),
            max: Vec3::splat(1.0),
        };
        let model = Mat4::from_scale_rotation_translation(
            Vec3::new(2.0, 1.0, 1.0),
            ackee_core::math::Quat::IDENTITY,
            Vec3::new(10.0, 0.0, 0.0),
        );
        let (min, max) = world_bounds(&model, &bounds);
        assert_eq!(min, Vec3::new(8.0, -1.0, -1.0));
        assert_eq!(max, Vec3::new(12.0, 1.0, 1.0));
    }
}
