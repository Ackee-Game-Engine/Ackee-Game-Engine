//! The voxel clipmap: the scene around the camera as voxels, which the dynamic global
//! illumination passes trace instead of the triangles ([ADR 0029](../../../docs/adr/0029-voxel-clipmap.md)).
//!
//! [`VOXEL_CASCADES`] cascades of [`VOXEL_RESOLUTION`]³ voxels sit around the camera, each one
//! four times coarser and four times wider than the last. A cascade's corner snaps to its own
//! voxel size, so what a voxel holds doesn't shimmer as the camera moves.
//!
//! A frame fills them in these steps:
//! 1. **Voxelize** ([`voxel_scene.wgsl`](../shaders/voxel_scene.wgsl)) runs once per object
//!    and cascade the object reaches, writing with `atomicMax`. Two surfaces in one voxel
//!    therefore always leave the same one behind, whatever order the threads run in, and two
//!    runs of a frame voxelize identically.
//! 2. **Resolve** unpacks the buffer into the albedo and normal 3D textures. The cascades
//!    stack along Z, so one texture serves all of them.
//! 3. **Inject** ([`voxel_inject.wgsl`](../shaders/voxel_inject.wgsl)) lights every voxel that
//!    holds a surface like a Lambertian patch of it — the main light through its shadow
//!    cascades, every point and spot light in range, and what the surface emits — and writes
//!    the radiance leaving it. That is what rays marched through the clipmap read.
//!
//! Most of a scene stands still, and voxelizing it is most of the cost, so step 1 keeps what it
//! can. A surface given unchanged for [`SETTLE_FRAMES`] frames in a row — the same mesh, in the
//! same place, the same colour — goes into a second buffer, the *settled layer*, and is not
//! voxelized again while its cascade stays where it is. A frame copies that layer over the
//! buffer it fills and voxelizes only what moved on top. A cascade's share of the layer is
//! rebuilt when the cascade snaps to a new corner or when a surface in it moves or goes, and a
//! surface that comes to rest is added without one: `atomicMax` only ever adds. Because the
//! maximum of the settled surfaces and then the moving ones is the maximum of them all, the
//! voxels are bit for bit what voxelizing everything every frame gave.
//!
//! A rebuild is kept cheap too. A thread per triangle suits small triangles and is hopeless
//! for a deck that crosses the cascade — one thread walks 4096 columns while the dispatches
//! behind it wait — so a mesh remembers its longest triangles (`VoxelMesh`) and those get a
//! thread per row of their footprint instead.
//!
//! The Full tier only: the passes need compute shaders and storage buffers. Skinned meshes and
//! textured albedo aren't voxelized yet — a material's base color factor stands for its
//! surface.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ackee_core::Handle;
use ackee_core::math::{Mat4, Vec2, Vec3};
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
/// Ground dispatches in a frame at most (terrain tiles times the cascades they reach).
const MAX_GROUND_DISPATCHES: usize = 512;
/// Columns a ground workgroup covers along each axis (`@workgroup_size(8, 8)`).
const GROUND_COLUMNS_PER_GROUP: u32 = 8;
/// Bytes per object entry in the dynamic-offset uniform buffer. A multiple of every device's
/// `min_uniform_buffer_offset_alignment`.
const OBJECT_STRIDE: u64 = 256;
/// Channels in the packed buffer: albedo, normals and emissive light.
const VOXEL_CHANNELS: u64 = 3;
/// Triangles per voxelize workgroup (`@workgroup_size(64)`).
const TRIANGLES_PER_GROUP: u32 = 64;
/// Frames in a row a surface has to be given unchanged before it joins the settled layer. One
/// would do for something that moves every frame; a body the physics steps at 30 Hz under a
/// 144 Hz display stands still for four frames at a time, and taking it in and out of the
/// layer would rebuild its cascades each time it moved.
pub const SETTLE_FRAMES: u32 = 8;
/// The widest footprint, in voxels, a triangle's own thread rasterizes: at most this many
/// columns squared. Wider ones get a thread per row. Must leave [`LARGE_MARGIN`] to spare.
const LARGE_FOOTPRINT: u32 = 16;
/// How much wider than a triangle's longest edge its footprint can be, in voxels: one for each
/// end rounding outwards, and the rest for the arithmetic, since the shader measures the
/// footprint and the CPU only bounds it. Erring high costs a few idle threads; erring low
/// would lose a triangle.
const LARGE_MARGIN: f32 = 3.5;
/// Triangles a mesh lists for the rows pass at most, longest first.
const LARGE_TRIANGLES_LISTED: usize = 4096;

/// What the voxelizer keeps about a mesh besides its buffers. A copy is the same mesh: the frame
/// half's copy of the mesh pool carries the same number.
#[derive(Debug, Clone)]
pub(crate) struct VoxelMesh {
    /// Unlike a handle, never reused and never kept across [`Renderer::replace_mesh`]: the
    /// settled layer knows a surface by it, and new vertices must not pass for the old ones.
    ///
    /// [`Renderer::replace_mesh`]: crate::Renderer::replace_mesh
    id: u64,
    /// Whether something rewrites the vertices in place (a cloth copy). Such a mesh looks the
    /// same from one frame to the next and isn't, so it never settles.
    rewritten: bool,
    large: Option<LargeTriangles>,
}

/// A mesh's longest triangles, for the rows pass.
#[derive(Debug, Clone)]
struct LargeTriangles {
    /// Their indices, longest first, as `voxel_scene.wgsl` reads them.
    buffer: wgpu::Buffer,
    /// Their longest edges in the mesh's own space, in the same order.
    edges: Vec<f32>,
    /// Whether that is every triangle of the mesh.
    complete: bool,
}

impl VoxelMesh {
    /// `storage` is whether the device voxelizes at all; without it the list is left out.
    pub fn new(
        device: &wgpu::Device,
        positions: &[[f32; 3]],
        indices: &[u32],
        storage: bool,
    ) -> Self {
        let large = storage
            .then(|| longest_triangles(positions, indices))
            .filter(|(triangles, ..)| !triangles.is_empty())
            .map(|(triangles, edges, complete)| LargeTriangles {
                buffer: wgpu::util::DeviceExt::create_buffer_init(
                    device,
                    &wgpu::util::BufferInitDescriptor {
                        label: Some("ackee mesh longest triangles"),
                        contents: bytemuck::cast_slice(&triangles),
                        usage: wgpu::BufferUsages::STORAGE,
                    },
                ),
                edges,
                complete,
            });
        Self {
            id: next_mesh_id(),
            rewritten: false,
            large,
        }
    }

    /// A mesh with no list of its longest triangles: one the voxelizer only ever reaches
    /// through another (a Downlevel skin section).
    pub fn plain() -> Self {
        Self {
            id: next_mesh_id(),
            rewritten: false,
            large: None,
        }
    }

    /// A mesh whose vertices are rewritten in place every frame.
    pub fn rewritten() -> Self {
        Self {
            id: next_mesh_id(),
            rewritten: true,
            large: None,
        }
    }

    /// How many triangles from the head of the list may have a footprint wider than
    /// [`LARGE_FOOTPRINT`] voxels of `voxel_size` under `model`, and so go to the rows pass.
    /// `None` when the list can't say — the mesh has none, or has more large triangles than it
    /// lists — and every triangle keeps its own thread.
    fn large_under(&self, model: &Mat4, voxel_size: f32) -> Option<(&wgpu::Buffer, u32)> {
        let large = self.large.as_ref()?;
        let count = large_count(&large.edges, large.complete, model, voxel_size)?;
        Some((&large.buffer, count))
    }
}

/// How many of `edges` (a mesh's longest, longest first, in its own space) may span more than
/// [`LARGE_FOOTPRINT`] voxels of `voxel_size` under `model`. `None` when none do, and when all
/// of them do and they are not `complete`: the mesh may then have large triangles the list
/// leaves out, which only a thread of their own would rasterize.
fn large_count(edges: &[f32], complete: bool, model: &Mat4, voxel_size: f32) -> Option<u32> {
    // No edge grows by more than the matrix's largest singular value. With the axes at right
    // angles, as a rotation and a scale leave them, that is the longest axis; where a parent's
    // scale has sheared them, the Frobenius norm bounds it, at most the square root of three
    // too high.
    let axes = [model.x_axis, model.y_axis, model.z_axis].map(|axis| axis.truncate());
    let lengths = axes.map(Vec3::length);
    let square = [(0, 1), (1, 2), (2, 0)]
        .iter()
        .all(|&(a, b)| axes[a].dot(axes[b]).abs() <= 1e-4 * lengths[a] * lengths[b]);
    let stretch = match square {
        true => lengths[0].max(lengths[1]).max(lengths[2]) * 1.0001,
        false => lengths
            .iter()
            .map(|length| length * length)
            .sum::<f32>()
            .sqrt(),
    };
    let count = edges.partition_point(|edge| {
        edge * stretch / voxel_size + LARGE_MARGIN > LARGE_FOOTPRINT as f32
    });
    let vouched = count < edges.len() || complete;
    (count > 0 && vouched).then_some(count as u32)
}

fn next_mesh_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A mesh's triangles by their longest edge, longest first, at most
/// [`LARGE_TRIANGLES_LISTED`] of them: their indices, those edges, and whether that was all of
/// them. Equal edges keep the mesh's order, so two uploads list alike.
fn longest_triangles(positions: &[[f32; 3]], indices: &[u32]) -> (Vec<u32>, Vec<f32>, bool) {
    let corner = |index: u32| positions.get(index as usize).copied().map(Vec3::from);
    let mut triangles: Vec<(f32, u32)> = indices
        .as_chunks::<3>()
        .0
        .iter()
        .enumerate()
        .map(|(triangle, &[a, b, c])| {
            let edge = match (corner(a), corner(b), corner(c)) {
                (Some(a), Some(b), Some(c)) => a.distance(b).max(b.distance(c)).max(c.distance(a)),
                _ => 0.0,
            };
            // A NaN would sort ahead of everything and then fail every comparison.
            (if edge.is_nan() { 0.0 } else { edge }, triangle as u32)
        })
        .collect();
    let by_length = |a: &(f32, u32), b: &(f32, u32)| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1));
    let complete = triangles.len() <= LARGE_TRIANGLES_LISTED;
    if !complete {
        triangles.select_nth_unstable_by(LARGE_TRIANGLES_LISTED, by_length);
        triangles.truncate(LARGE_TRIANGLES_LISTED);
    }
    triangles.sort_by(by_length);
    let (edges, order) = triangles.into_iter().unzip();
    (order, edges, complete)
}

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
    /// The light leaving each voxel, in the same order.
    pub radiance: Vec<[f32; 3]>,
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

    /// The light leaving a voxel, or black outside the cascade.
    pub fn radiance_at(&self, [x, y, z]: [u32; 3]) -> [f32; 3] {
        if x >= VOXEL_RESOLUTION || y >= VOXEL_RESOLUTION || z >= VOXEL_RESOLUTION {
            return [0.0; 3];
        }
        let index = (x + y * VOXEL_RESOLUTION + z * VOXEL_RESOLUTION * VOXEL_RESOLUTION) as usize;
        self.radiance[index]
    }

    /// The light leaving the voxel a world position falls in, black outside the cascade.
    pub fn light_at(&self, position: Vec3) -> [f32; 3] {
        self.coord_of(position)
            .map_or([0.0; 3], |coord| self.radiance_at(coord))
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

/// A terrain tile's place in the grid and the texture slot it is uploaded to.
pub(crate) type TileSlot = ((u32, u32), u32);

/// A terrain's ground to put in the clipmap: its tiles are height samples in a texture array,
/// not a mesh, so they get a pass of their own.
#[derive(Debug, Clone, Copy)]
pub(crate) struct VoxelGround<'a> {
    /// The terrain's bind group (group 1 of `common/terrain.wgsl`).
    pub bind_group: &'a wgpu::BindGroup,
    /// The (-X, -Z) corner of tile (0, 0) in world space.
    pub origin: Vec2,
    pub tile_size: f32,
    /// The lowest and highest world height the terrain can reach, so a cascade above or below
    /// it is skipped without looking at a tile.
    pub heights: (f32, f32),
    /// Every uploaded tile: its place in the grid and its texture slot.
    pub tiles: &'a [TileSlot],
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

/// The bind group layouts the clipmap's pipelines borrow from the rest of the renderer.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct VoxelPipelineLayouts<'a> {
    /// The frame bind group layout of the current tier, which the injection pass lights from.
    /// `None` on the Downlevel tier, whose frame group the injection shader isn't built
    /// against (and which runs no compute anyway).
    pub frame: Option<&'a wgpu::BindGroupLayout>,
    /// Every terrain's bind group layout, which the ground pass reads height samples through.
    pub terrain: Option<&'a wgpu::BindGroupLayout>,
}

/// The compute and debug shaders' preprocessed sources.
pub(crate) struct VoxelShaders<'a> {
    pub scene: &'a str,
    pub terrain: &'a str,
    pub resolve: &'a str,
    pub inject: &'a str,
    pub debug: &'a str,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct FrameUniform {
    inverse_view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    sun: [f32; 4],
    cascades: [[f32; 4]; VOXEL_CASCADES],
}

/// One ground dispatch: the columns of one cascade that one tile covers.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GroundUniform {
    /// xy: the first column, zw: how many columns
    columns: [u32; 4],
    /// x: the cascade, y: the tile's texture slot
    into: [u32; 4],
    /// xy: the tile's (-X, -Z) corner in world space
    tile: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ObjectUniform {
    model: [[f32; 4]; 4],
    base_color: [f32; 4],
    emissive: [f32; 4],
    /// x: triangles, y: the cascade to voxelize into, z: the mesh's first index and w its first
    /// vertex in the buffers bound (the arena's; zero for a mesh's own)
    counts: [u32; 4],
    /// x: the widest footprint a triangle's own thread rasterizes (0 for any), y: triangles the
    /// rows pass takes
    rows: [u32; 4],
}

/// What makes a surface the one the settled layer already holds: the mesh, where it is, and
/// what it packs into a voxel. Floats compare by their bits, so a surface that has not moved
/// is one whose transform is the very same numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SurfaceKey {
    mesh: u64,
    model: [u32; 16],
    base_color: [u32; 4],
    emissive: [u32; 3],
}

impl SurfaceKey {
    fn new(mesh: &VoxelMesh, object: &VoxelObject) -> Self {
        Self {
            mesh: mesh.id,
            model: object.model.to_cols_array().map(f32::to_bits),
            base_color: object.base_color.map(f32::to_bits),
            emissive: object.emissive.map(f32::to_bits),
        }
    }
}

/// A cascade's share of the settled layer: where the cascade sat when it was voxelized, and
/// the surfaces it holds.
#[derive(Debug, Default)]
struct SettledCascade {
    /// `None` until it is first built, and whenever what the buffer holds can't be trusted.
    placement: Option<VoxelCascade>,
    surfaces: HashSet<SurfaceKey>,
}

/// One voxelize dispatch: a mesh's bind group, its object entry's offset into
/// [`VoxelClipmap::objects`], and the workgroups it needs.
struct Dispatch {
    group: wgpu::BindGroup,
    offset: u32,
    workgroups: u32,
    /// Whether this is the rows pass over the mesh's large triangles.
    rows: bool,
}

struct Layouts {
    scene: wgpu::BindGroupLayout,
    /// The same with the mesh's longest triangles, for the rows pass.
    rows: wgpu::BindGroupLayout,
    resolve: wgpu::BindGroupLayout,
    /// Group 2 of the ground pass; group 1 is a terrain's own bind group.
    ground: wgpu::BindGroupLayout,
    /// Group 1 of the injection pass; group 0 is the renderer's frame bind group.
    inject: wgpu::BindGroupLayout,
    debug: wgpu::BindGroupLayout,
}

struct Pipelines {
    scene: wgpu::ComputePipeline,
    rows: wgpu::ComputePipeline,
    /// `None` until a terrain exists to build it against (its bind group layout belongs to
    /// the terrain renderer).
    terrain: Option<wgpu::ComputePipeline>,
    resolve: wgpu::ComputePipeline,
    /// `None` while the renderer is on the Downlevel tier, whose frame bind group the
    /// injection shader isn't built against (and which runs no compute anyway).
    inject: Option<wgpu::ComputePipeline>,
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
    /// The settled layer: the same buffer again, holding only the surfaces that stand still.
    /// A frame starts from a copy of it instead of from nothing.
    settled: wgpu::Buffer,
    /// What each cascade's share of the settled layer holds.
    layers: [SettledCascade; VOXEL_CASCADES],
    /// Frames in a row each surface has been given unchanged, as of the last frame.
    stillness: HashMap<SurfaceKey, u32>,
    /// The cascades whose share of the settled layer this frame empties before voxelizing.
    emptied: [bool; VOXEL_CASCADES],
    /// Whether large triangles get a thread per row. On but for a test that compares the two.
    row_threads: bool,
    /// Whether surfaces at rest go into the settled layer. On but for a test that holds the
    /// layer against a full rebuild every frame.
    settles: bool,
    /// Whether the last frame prepared was recorded. A frame that was not has promised the
    /// settled layer surfaces it never voxelized.
    recorded: AtomicBool,
    /// The resolved albedo and the injected radiance, which cascade snapshots read back. The
    /// normal texture stays alive in the bind groups that use it.
    albedo: wgpu::Texture,
    radiance: wgpu::Texture,
    /// The resolved albedo, normals and emissive light.
    views: [wgpu::TextureView; 3],
    layouts: Layouts,
    pipelines: Pipelines,
    resolve_group: wgpu::BindGroup,
    inject_group: wgpu::BindGroup,
    debug_group: wgpu::BindGroup,
    /// This frame's voxelize dispatches into the settled layer: surfaces that came to rest,
    /// and everything at rest in a cascade that is being rebuilt.
    settling: Vec<Dispatch>,
    /// This frame's voxelize dispatches over the copy of it: whatever is not in the layer.
    dispatches: Vec<Dispatch>,
    /// This frame's ground dispatches: a terrain's bind group, its entry's offset into
    /// [`Self::grounds`], and the workgroups its columns need.
    ground_dispatches: Vec<(wgpu::BindGroup, u32, [u32; 2])>,
    grounds: wgpu::Buffer,
    ground_group: wgpu::BindGroup,
}

impl VoxelClipmap {
    /// `layouts` carries the bind group layouts the clipmap's passes borrow from elsewhere.
    pub fn new(
        device: &wgpu::Device,
        shaders: &VoxelShaders<'_>,
        layouts: VoxelPipelineLayouts<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let voxels = (VOXELS_PER_CASCADE * VOXEL_CASCADES) as u64;
        let packed = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee voxels"),
            size: voxels * VOXEL_CHANNELS * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // A cascade's share is emptied with `clear_buffer`, which wants `COPY_DST` as well.
        let settled = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee settled voxels"),
            size: voxels * VOXEL_CHANNELS * 4,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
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
        let grounds = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee voxel ground patches"),
            size: MAX_GROUND_DISPATCHES as u64 * OBJECT_STRIDE,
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
        // The light leaving each voxel. The emissive light a surface carries stays packed in
        // the buffer: the injection pass is the only reader, and it adds it here.
        let radiance = texture("radiance", wgpu::TextureFormat::Rgba16Float);
        let views = [&albedo, &normal, &radiance].map(|t| t.create_view(&Default::default()));
        let own = Layouts::new(device);
        let pipelines = Pipelines::new(device, &own, shaders, layouts, cache);
        let resolve_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee voxel resolve"),
            layout: &own.resolve,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: packed.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&views[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&views[1]),
                },
            ],
        });
        let inject_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee voxel light"),
            layout: &own.inject,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: frame.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: packed.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&views[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&views[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&views[2]),
                },
            ],
        });
        let ground_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee voxel ground"),
            layout: &own.ground,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: frame.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &grounds,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<GroundUniform>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: packed.as_entire_binding(),
                },
            ],
        });
        let debug_group = debug_bind_group(device, &own.debug, &frame, &views);
        Self {
            settings: VoxelSettings::default(),
            cascades: cascades_around(Vec3::ZERO, VoxelSettings::default()),
            frame,
            objects,
            packed,
            settled,
            layers: Default::default(),
            stillness: HashMap::new(),
            emptied: [false; VOXEL_CASCADES],
            // On, unless `ACKEE_VOXEL_ROWS=0` or `ACKEE_VOXEL_SETTLE=0` asks for the clipmap as
            // it was before either (every surface every frame, a thread per triangle), which
            // voxelizes the same and is there to measure what they save (`docs/perf.md`).
            row_threads: !ackee_core::cvar::forced_off("r.voxel_rows"),
            settles: !ackee_core::cvar::forced_off("r.voxel_settle"),
            recorded: AtomicBool::new(true),
            albedo,
            radiance,
            views,
            layouts: own,
            pipelines,
            resolve_group,
            inject_group,
            debug_group,
            settling: Vec::new(),
            dispatches: Vec::new(),
            ground_dispatches: Vec::new(),
            grounds,
            ground_group,
        }
    }

    /// The resolved albedo, which the frame graph imports so that the voxelize passes count
    /// as work whether or not this frame traces the clipmap.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.views[0]
    }

    /// The resolved albedo, normals and radiance, for a pass that traces the clipmap.
    pub fn textures(&self) -> [&wgpu::TextureView; 3] {
        [&self.views[0], &self.views[1], &self.views[2]]
    }

    /// The uniform holding where the cascades sit, which a tracing pass needs as well.
    pub fn frame_buffer(&self) -> &wgpu::Buffer {
        &self.frame
    }

    pub fn settings(&self) -> VoxelSettings {
        self.settings
    }

    pub fn set_settings(&mut self, settings: VoxelSettings) {
        self.settings = settings;
    }

    /// Whether large triangles get a thread per row (`true`) or every triangle rasterizes on
    /// its own thread however large. The settled layer is voxelized again, so that the next
    /// frame is all one or all the other.
    pub fn set_row_threads(&mut self, enabled: bool) {
        self.row_threads = enabled;
        self.forget_settled();
    }

    /// Whether surfaces at rest are kept in the settled layer (`true`) or every surface is
    /// voxelized again every frame, as the clipmap did before the layer. The voxels are the same
    /// either way; this is for testing that they are.
    pub fn set_settling(&mut self, enabled: bool) {
        self.settles = enabled;
        self.forget_settled();
    }

    /// Rebuilds the pipelines from new shaders. The bind groups outlive them: every layout is
    /// spelled out rather than taken from a pipeline.
    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: &VoxelShaders<'_>,
        layouts: VoxelPipelineLayouts<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        self.pipelines = Pipelines::new(device, &self.layouts, shaders, layouts, cache);
        // What the old shaders voxelized is not what the new ones would.
        self.forget_settled();
    }

    /// Empties the settled layer's books, so that the next frame voxelizes every cascade's
    /// share of it again.
    fn forget_settled(&mut self) {
        for layer in &mut self.layers {
            layer.placement = None;
        }
    }

    /// Places the cascades around the camera and works out what to voxelize. Objects are taken
    /// in the order they are given, so a frame's clipmap doesn't depend on timing.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: VoxelView,
        objects: &[VoxelObject],
        grounds: &[VoxelGround<'_>],
        (meshes, arena): (
            crate::frame_meshes::Meshes<'_>,
            Option<&crate::geometry::GeometryArena>,
        ),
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
        // A frame that was prepared and never recorded left the books ahead of the buffer.
        if !self.recorded.swap(false, Ordering::Relaxed) {
            self.forget_settled();
        }
        // Every object's surface, and whether it has stood still long enough to settle.
        let mut stillness = HashMap::with_capacity(objects.len());
        let surfaces: Vec<Option<(SurfaceKey, bool)>> = objects
            .iter()
            .map(|object| {
                let mesh = meshes.get(object.mesh)?.voxels();
                let key = SurfaceKey::new(mesh, object);
                let frames = self
                    .stillness
                    .get(&key)
                    .map_or(1, |frames| frames.saturating_add(1));
                stillness.insert(key, frames);
                Some((
                    key,
                    self.settles && frames >= SETTLE_FRAMES && !mesh.rewritten,
                ))
            })
            .collect();
        self.stillness = stillness;

        self.settling.clear();
        self.dispatches.clear();
        let mut entries: Vec<u8> = Vec::new();
        // A mesh's bind groups this frame, by whether they write the settled layer and whether
        // they are the rows pass's.
        let mut groups: HashMap<(Handle<GpuMesh>, bool, bool), wgpu::BindGroup> = HashMap::new();
        let mut slots = 0;
        for (cascade, placement) in self.cascades.iter().enumerate() {
            let reaching: Vec<(&VoxelObject, SurfaceKey, bool)> = objects
                .iter()
                .zip(&surfaces)
                .filter_map(|(object, surface)| {
                    let (key, at_rest) = (*surface)?;
                    let (min, max) = world_bounds(&object.model, &object.bounds);
                    placement
                        .reaches(min, max)
                        .then_some((object, key, at_rest))
                })
                .collect();
            // The layer stands while the cascade does and everything in it is still here and
            // still at rest. Anything else empties it: a voxel can't be taken back out.
            let layer = &mut self.layers[cascade];
            let at_rest: HashSet<SurfaceKey> = reaching
                .iter()
                .filter(|(.., at_rest)| *at_rest)
                .map(|(_, key, _)| *key)
                .collect();
            let stands = layer.placement == Some(*placement) && layer.surfaces.is_subset(&at_rest);
            self.emptied[cascade] = !stands;
            if !stands {
                layer.placement = Some(*placement);
                layer.surfaces.clear();
            }
            for (object, key, at_rest) in reaching {
                // Already in the layer, or the twin of a surface that just went in.
                if layer.surfaces.contains(&key) {
                    continue;
                }
                // The mesh's own buffers, or the arena's with where the mesh starts in them
                // (Phase 33a): the shader adds those back, as a slice cannot be bound here.
                let Some(buffers) = meshes
                    .get(object.mesh)
                    .and_then(|mesh| mesh.buffers(object.mesh, arena))
                else {
                    continue;
                };
                let triangles = buffers.index_count / 3;
                if triangles == 0 || slots >= MAX_DISPATCHES {
                    continue;
                }
                let Some(mesh) = meshes.get(object.mesh) else {
                    continue;
                };
                let large = mesh
                    .voxels()
                    .large_under(&object.model, placement.voxel_size)
                    .filter(|_| self.row_threads);
                let offset = (slots as u64 * OBJECT_STRIDE) as u32;
                slots += 1;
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
                    counts: [
                        triangles,
                        cascade as u32,
                        buffers.first_index,
                        buffers.first_vertex,
                    ],
                    rows: [
                        large.map_or(0, |_| LARGE_FOOTPRINT),
                        large.map_or(0, |(_, count)| count),
                        0,
                        0,
                    ],
                }));
                let (list, voxels) = match at_rest {
                    true => (&mut self.settling, &self.settled),
                    false => (&mut self.dispatches, &self.packed),
                };
                let mut group = |rows: Option<&wgpu::Buffer>| {
                    groups
                        .entry((object.mesh, at_rest, rows.is_some()))
                        .or_insert_with(|| {
                            voxelize_bind_group(
                                device,
                                &self.layouts,
                                [&self.frame, &self.objects, voxels],
                                [buffers.vertices, buffers.indices],
                                rows,
                            )
                        })
                        .clone()
                };
                list.push(Dispatch {
                    group: group(None),
                    offset,
                    workgroups: triangles.div_ceil(TRIANGLES_PER_GROUP),
                    rows: false,
                });
                if let Some((longest, count)) = large {
                    list.push(Dispatch {
                        group: group(Some(longest)),
                        offset,
                        workgroups: count,
                        rows: true,
                    });
                }
                if at_rest {
                    layer.surfaces.insert(key);
                }
            }
        }
        if !entries.is_empty() {
            queue.write_buffer(&self.objects, 0, &entries);
        }
        self.prepare_ground(queue, grounds);
    }

    /// The ground dispatches of a frame: a tile of a terrain against the columns of a cascade
    /// it covers, at most [`MAX_GROUND_DISPATCHES`] of them.
    fn prepare_ground(&mut self, queue: &wgpu::Queue, grounds: &[VoxelGround<'_>]) {
        self.ground_dispatches.clear();
        if self.pipelines.terrain.is_none() {
            return;
        }
        let mut entries: Vec<u8> = Vec::new();
        let last = VOXEL_RESOLUTION as f32;
        for (cascade, placement) in self.cascades.iter().enumerate() {
            let end = placement.end();
            for ground in grounds {
                // A cascade wholly above or below the terrain holds none of it.
                if ground.heights.1 < placement.origin.y || ground.heights.0 > end.y {
                    continue;
                }
                for &((x, z), slot) in ground.tiles {
                    let tile = ground.origin + Vec2::new(x as f32, z as f32) * ground.tile_size;
                    let first = ((tile - Vec2::new(placement.origin.x, placement.origin.z))
                        / placement.voxel_size)
                        .floor()
                        .max(Vec2::ZERO);
                    let past = ((tile + Vec2::splat(ground.tile_size)
                        - Vec2::new(placement.origin.x, placement.origin.z))
                        / placement.voxel_size)
                        .ceil()
                        .min(Vec2::splat(last));
                    let columns = past - first;
                    if columns.x < 1.0
                        || columns.y < 1.0
                        || self.ground_dispatches.len() >= MAX_GROUND_DISPATCHES
                    {
                        continue;
                    }
                    let offset = (self.ground_dispatches.len() as u64 * OBJECT_STRIDE) as u32;
                    entries.resize(offset as usize, 0);
                    entries.extend_from_slice(bytemuck::bytes_of(&GroundUniform {
                        columns: [
                            first.x as u32,
                            first.y as u32,
                            columns.x as u32,
                            columns.y as u32,
                        ],
                        into: [cascade as u32, slot, 0, 0],
                        tile: [tile.x, tile.y, 0.0, 0.0],
                    }));
                    self.ground_dispatches.push((
                        ground.bind_group.clone(),
                        offset,
                        [
                            (columns.x as u32).div_ceil(GROUND_COLUMNS_PER_GROUP),
                            (columns.y as u32).div_ceil(GROUND_COLUMNS_PER_GROUP),
                        ],
                    ));
                }
            }
        }
        if !entries.is_empty() {
            queue.write_buffer(&self.grounds, 0, &entries);
        }
    }

    /// Records what the settled layer needs, the copy of it the frame starts from, and the
    /// voxelize, ground, resolve and injection passes over that. Runs even with nothing to
    /// voxelize, so that the clipmap holds this frame's scene and not the last one's.
    /// `frame` is the renderer's frame bind group, which the injection pass lights from.
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder, frame: &wgpu::BindGroup) {
        self.recorded.store(true, Ordering::Relaxed);
        // A cascade's share of the settled layer, a channel at a time: the channels follow one
        // another in the buffer, and the cascades follow one another in each.
        let share = VOXELS_PER_CASCADE as u64 * 4;
        for cascade in (0..VOXEL_CASCADES).filter(|cascade| self.emptied[*cascade]) {
            for channel in 0..VOXEL_CHANNELS {
                let offset = (channel * VOXEL_CASCADES as u64 + cascade as u64) * share;
                encoder.clear_buffer(&self.settled, offset, Some(share));
            }
        }
        self.voxelize(encoder, "ackee voxelize settled", &self.settling);
        // The frame's voxels start as the settled layer, which is what clears them.
        encoder.copy_buffer_to_buffer(&self.settled, 0, &self.packed, 0, self.packed.size());
        self.voxelize(encoder, "ackee voxelize", &self.dispatches);
        if let Some(terrain) = self
            .pipelines
            .terrain
            .as_ref()
            .filter(|_| !self.ground_dispatches.is_empty())
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee voxel ground"),
                timestamp_writes: crate::gpu_timing::stamp().compute(),
            });
            pass.set_pipeline(terrain);
            for (group, offset, workgroups) in &self.ground_dispatches {
                pass.set_bind_group(1, group, &[]);
                pass.set_bind_group(2, &self.ground_group, &[*offset]);
                pass.dispatch_workgroups(workgroups[0], workgroups[1], 1);
            }
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee voxel resolve"),
                timestamp_writes: crate::gpu_timing::stamp().compute(),
            });
            pass.set_pipeline(&self.pipelines.resolve);
            pass.set_bind_group(0, &self.resolve_group, &[]);
            let groups = VOXEL_RESOLUTION.div_ceil(4);
            pass.dispatch_workgroups(groups, groups, groups * VOXEL_CASCADES as u32);
        }
        if let Some(inject) = &self.pipelines.inject {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee voxel light"),
                timestamp_writes: crate::gpu_timing::stamp().compute(),
            });
            pass.set_pipeline(inject);
            pass.set_bind_group(0, frame, &[]);
            pass.set_bind_group(1, &self.inject_group, &[]);
            let groups = VOXEL_RESOLUTION.div_ceil(4);
            pass.dispatch_workgroups(groups, groups, groups * VOXEL_CASCADES as u32);
        }
    }

    /// Runs voxelize dispatches: the threads per triangle, then the threads per row of the
    /// large ones. The order is free, since the voxels come out the same in any.
    fn voxelize(&self, encoder: &mut wgpu::CommandEncoder, label: &str, dispatches: &[Dispatch]) {
        if dispatches.is_empty() {
            return;
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(label),
            timestamp_writes: crate::gpu_timing::stamp().compute(),
        });
        for (rows, pipeline) in [(false, &self.pipelines.scene), (true, &self.pipelines.rows)] {
            pass.set_pipeline(pipeline);
            for dispatch in dispatches.iter().filter(|dispatch| dispatch.rows == rows) {
                pass.set_bind_group(0, &dispatch.group, &[dispatch.offset]);
                pass.dispatch_workgroups(dispatch.workgroups, 1, 1);
            }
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
            timestamp_writes: crate::gpu_timing::stamp().render(),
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
        let read = |texture: &wgpu::Texture, texel: u32| -> Vec<u8> {
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee voxel readback"),
                size: (VOXELS_PER_CASCADE * texel as usize) as u64,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture,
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
                        bytes_per_row: Some(VOXEL_RESOLUTION * texel),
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
            staging.get_mapped_range(..).expect("mapped").to_vec()
        };
        let albedo = read(&self.albedo, 4);
        let radiance = read(&self.radiance, 8);
        VoxelSnapshot {
            cascade: self.cascades[cascade],
            albedo: albedo.as_chunks::<4>().0.to_vec(),
            radiance: radiance
                .as_chunks::<8>()
                .0
                .iter()
                .map(|texel| {
                    [0, 1, 2].map(|channel| {
                        let at = channel * 2;
                        from_half(u16::from_le_bytes([texel[at], texel[at + 1]]))
                    })
                })
                .collect(),
        }
    }
}

/// The cascades around a camera, from the finest to the coarsest.
fn cascades_around(camera: Vec3, settings: VoxelSettings) -> [VoxelCascade; VOXEL_CASCADES] {
    std::array::from_fn(|cascade| VoxelCascade::around(camera, settings.voxel_size_of(cascade)))
}

/// A half float as an `f32` (the radiance texture is `Rgba16Float`).
pub(crate) fn from_half(bits: u16) -> f32 {
    let sign = f32::from_bits(u32::from(bits & 0x8000) << 16);
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    let magnitude = match exponent {
        // Subnormals, and zero.
        0 => mantissa * 2f32.powi(-24),
        // Infinities and NaNs, which the injection pass never writes.
        31 => f32::INFINITY,
        _ => (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15),
    };
    magnitude.copysign(sign)
}

/// A mesh's bounds in world space.
fn world_bounds(model: &Mat4, bounds: &Aabb) -> (Vec3, Vec3) {
    let center = model.transform_point3((bounds.min + bounds.max) * 0.5);
    let half = (bounds.max - bounds.min) * 0.5;
    let axes = [model.x_axis, model.y_axis, model.z_axis].map(|a| a.truncate().abs());
    let extent = axes[0] * half.x + axes[1] * half.y + axes[2] * half.z;
    (center - extent, center + extent)
}

/// A mesh's bind group for the voxelize pass, or for the rows pass when `rows` is the mesh's
/// longest triangles. `buffers` are the frame uniform, the object entries and the voxels to
/// write; `geometry` the vertex and index buffers the mesh is in (its own, or the arena's).
fn voxelize_bind_group(
    device: &wgpu::Device,
    layouts: &Layouts,
    [frame, objects, voxels]: [&wgpu::Buffer; 3],
    [vertices, indices]: [&wgpu::Buffer; 2],
    rows: Option<&wgpu::Buffer>,
) -> wgpu::BindGroup {
    let mut entries = vec![
        wgpu::BindGroupEntry {
            binding: 0,
            resource: frame.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 1,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: objects,
                offset: 0,
                size: wgpu::BufferSize::new(size_of::<ObjectUniform>() as u64),
            }),
        },
        wgpu::BindGroupEntry {
            binding: 2,
            resource: vertices.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 3,
            resource: indices.as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 4,
            resource: voxels.as_entire_binding(),
        },
    ];
    if let Some(longest) = rows {
        entries.push(wgpu::BindGroupEntry {
            binding: 5,
            resource: longest.as_entire_binding(),
        });
    }
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ackee voxelize"),
        layout: match rows {
            Some(_) => &layouts.rows,
            None => &layouts.scene,
        },
        entries: &entries,
    })
}

fn debug_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frame: &wgpu::Buffer,
    views: &[wgpu::TextureView; 3],
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ackee voxel debug"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: frame.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&views[0]),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&views[2]),
            },
        ],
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
        let sampled_texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D3,
                multisampled: false,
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
            // The mesh's longest triangles make four storage buffers, which is as many as a
            // compute stage is sure to have.
            rows: layout(
                "ackee voxelize rows",
                &[
                    uniform(0, false, size_of::<FrameUniform>() as u64),
                    uniform(1, true, size_of::<ObjectUniform>() as u64),
                    storage(2, true),
                    storage(3, true),
                    storage(4, false),
                    storage(5, true),
                ],
            ),
            resolve: layout(
                "ackee voxel resolve",
                &[
                    storage(0, true),
                    storage_texture(1, wgpu::TextureFormat::Rgba8Unorm),
                    storage_texture(2, wgpu::TextureFormat::Rgba8Snorm),
                ],
            ),
            ground: layout(
                "ackee voxel ground",
                &[
                    uniform(0, false, size_of::<FrameUniform>() as u64),
                    uniform(1, true, size_of::<GroundUniform>() as u64),
                    storage(2, false),
                ],
            ),
            inject: layout(
                "ackee voxel light",
                &[
                    uniform(0, false, size_of::<FrameUniform>() as u64),
                    storage(1, true),
                    sampled_texture(2),
                    sampled_texture(3),
                    storage_texture(4, wgpu::TextureFormat::Rgba16Float),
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
                    // The albedo says where a surface is, the radiance what it sends back.
                    texture(1),
                    texture(2),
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
        borrowed: VoxelPipelineLayouts<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let module = |label, source: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
            })
        };
        // A `None` group is one the shader leaves empty, as the ground pass does with group 0.
        let compute = |label, source: &str, entry, groups: &[Option<&wgpu::BindGroupLayout>]| {
            let bind_group_layouts = groups.to_vec();
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &bind_group_layouts,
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
            scene: compute(
                "ackee voxelize",
                shaders.scene,
                "cs_voxelize",
                &[Some(&layouts.scene)],
            ),
            rows: compute(
                "ackee voxelize rows",
                shaders.scene,
                "cs_voxelize_rows",
                &[Some(&layouts.rows)],
            ),
            resolve: compute(
                "ackee voxel resolve",
                shaders.resolve,
                "cs_resolve",
                &[Some(&layouts.resolve)],
            ),
            // The injection shader is built for the tier whose frame bind group it lights
            // from, so it waits for the Full tier's layout.
            inject: borrowed.frame.map(|frame| {
                compute(
                    "ackee voxel light",
                    shaders.inject,
                    "cs_inject",
                    &[Some(frame), Some(&layouts.inject)],
                )
            }),
            // The ground shader reads a terrain's heights through the terrain renderer's own
            // bind group, which it keeps at group 1; group 0 goes unused.
            terrain: borrowed.terrain.map(|terrain| {
                compute(
                    "ackee voxel ground",
                    shaders.terrain,
                    "cs_terrain",
                    &[None, Some(terrain), Some(&layouts.ground)],
                )
            }),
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
    fn a_mesh_lists_its_longest_triangles_first() {
        // Three triangles along X: 1 m, 5 m and 1 m again, then one with a corner missing.
        let positions = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.5, 0.0],
            [5.0, 0.0, 0.0],
        ];
        let indices = [0, 1, 2, 0, 3, 2, 2, 1, 0, 0, 1, 9];
        let (order, edges, complete) = longest_triangles(&positions, &indices);
        // Equal edges keep the mesh's order, and a triangle that isn't one goes last.
        assert_eq!(order, [1, 0, 2, 3]);
        assert_eq!(edges[0], 25.25f32.sqrt());
        assert_eq!(edges[3], 0.0);
        assert!(complete);

        // Past the limit the list keeps the longest and says it left some out.
        let many: Vec<[f32; 3]> = (0..=LARGE_TRIANGLES_LISTED as u32 + 10)
            .map(|i| [i as f32, 0.0, 0.0])
            .collect();
        let fan: Vec<u32> = (1..many.len() as u32).flat_map(|i| [0, i, i]).collect();
        let (order, edges, complete) = longest_triangles(&many, &fan);
        assert_eq!(order.len(), LARGE_TRIANGLES_LISTED);
        assert!(!complete);
        assert_eq!(order[0], many.len() as u32 - 2);
        assert!(edges.is_sorted_by(|a, b| a >= b));
    }

    #[test]
    fn large_triangles_are_counted_by_the_voxels_they_may_span() {
        let edges = [40.0, 6.0, 3.5, 0.5];
        let count = |model: &Mat4, voxel_size| large_count(&edges, true, model, voxel_size);
        // At 0.25 m a thread of its own takes 16 voxels, which is 4 m: the 40 m and 6 m edges
        // are over it, and the 3.5 m one is within the margin of it.
        assert_eq!(count(&Mat4::IDENTITY, 0.25), Some(3));
        assert_eq!(count(&Mat4::IDENTITY, 1.0), Some(1));
        assert_eq!(count(&Mat4::IDENTITY, 4.0), None);
        // A scale stretches every edge by its longest axis, however the mesh is turned.
        let turned = Mat4::from_scale_rotation_translation(
            Vec3::new(1.0, 8.0, 1.0),
            ackee_core::math::Quat::from_rotation_z(0.7),
            Vec3::new(3.0, -2.0, 50.0),
        );
        assert_eq!(count(&turned, 0.25), Some(4));
        // A sheared matrix gets the looser bound, never a tighter one.
        let sheared = Mat4::from_cols_array(&[
            1.0, 0.0, 0.0, 0.0, 0.9, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ]);
        assert_eq!(count(&Mat4::IDENTITY, 0.5), Some(1));
        assert_eq!(count(&sheared, 0.5), Some(3));
        // A list that stops short can't vouch for what it left out once all of it counts.
        assert_eq!(large_count(&edges, false, &turned, 0.25), None);
        assert_eq!(large_count(&edges, false, &Mat4::IDENTITY, 1.0), Some(1));
        assert_eq!(large_count(&[], true, &Mat4::IDENTITY, 0.25), None);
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
