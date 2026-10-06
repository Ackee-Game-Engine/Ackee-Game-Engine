//! The ray scene's clusters (Phase 23, [ADR 0063](../../../../../docs/adr/0063-rtx-mega-geometry.md),
//! as built).
//!
//! The frame half keeps one [`ClusterRays`] where the device has
//! `VK_NV_cluster_acceleration_structure`. Each frame that traces with RTX Mega Geometry on,
//! it does four things, all of them recorded into one raw encoder that goes into the frame's
//! submission between the ordinary BLAS builds and the first pass that traces:
//!
//! 1. **CLAS from pages as they land.** Virtual geometry's streamer logs the pages it writes
//!    in and evicts ([`VirtualGeometryRenderer::take_page_log`]). A landed page's clusters get
//!    rows in the cluster table (`ray_clusters` in `common/ray_scene.wgsl`: where the cluster's
//!    vertices and one-byte indices sit in the resident page buffer, and its material), and a
//!    CLAS each, read in place from the page — the page buffer is made with `BLAS_INPUT` for
//!    exactly this. A CLAS is built with its table row as its geometry index, so a hit names
//!    its row. The CLAS are **sized first** (`COMPUTE_SIZES`, read back once the frame is
//!    done: at once under deterministic streaming, whenever the GPU gets there otherwise) and
//!    then built with explicit destinations into a pool of chunks, a page's CLAS side by side:
//!    the implicit build reserves the worst case, three times what they take. An evicted page
//!    gives its table rows and its CLAS space back.
//! 2. **A cluster BLAS per virtual model, from a ray cut.** The raster's cut is screen-space
//!    error inside the frustum; a ray looks behind the camera and into reflections, so the ray
//!    cut is a world-space error that grows with the distance from the camera
//!    ([`RAY_ERROR_PER_METRE`]), capped at the proxy's centimetre so it is never coarser than
//!    what rays hit before, and made of pages whose CLAS are built. It is worked out again
//!    only when the camera has moved a tenth of the way to the model or the model's pages
//!    have changed, and the BLAS is rebuilt only when the cut came out different. A model
//!    whose cut would need a page that is not there traces its proxy, as every model did
//!    before: **the proxy is the floor**.
//! 3. **The TLAS**, which stays the ray scene's `wgpu::Tlas`: built here with raw Vulkan into
//!    its handle (wgpu-hal patched with `raw_handle`, `third_party/PATCHES.md`), from
//!    instances naming ordinary BLAS by their address and cluster BLAS by theirs, then marked
//!    built so wgpu lets the frame's bind groups name it.
//! 4. **Timestamps** around the three parts, read back a few frames later for
//!    [`MegaGeometryStats`].
//!
//! A wgpu 30 encoder is either wgpu's or raw, never both, so this is an encoder of its own,
//! which starts and ends with a global barrier: the queue writes before it (pages, the table,
//! the build arguments) are visible to its builds, and its builds to the passes after it. It
//! depends on nothing else in the frame's recording, which keeps it movable when the frame is
//! split into recording groups.
//!
//! Everything a frame decides is rewound if its commands never reach the GPU (a frame that
//! prepared and then did not submit, or whose graph left the pass out), so the pool never
//! believes in a CLAS that was not built.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ackee_core::math::Vec3;
use ash::vk;
use bytemuck::{Pod, Zeroable};

use super::{
    BuildClustersBottomLevelInfo, BuildTriangleClusterInfo, ClusterCommandsInfo, ClusterInputInfo,
    ClustersBottomLevelInput, Context, GEOMETRY_CULL_DISABLE, INDEX_FORMAT_8BIT,
    OP_MODE_IMPLICIT_DESTINATIONS, OP_TYPE_BUILD_CLUSTERS_BOTTOM_LEVEL,
    OP_TYPE_BUILD_TRIANGLE_CLUSTER, RawBuffer, ST_CLUSTER_COMMANDS_INFO, ST_CLUSTER_INPUT_INFO,
    ST_CLUSTERS_BOTTOM_LEVEL_INPUT, ST_TRIANGLE_CLUSTER_INPUT, TriangleClusterInput, Vulkan,
    barrier, create_buffer, destroy_buffer, structure,
};
use crate::mega_geometry::{ClusterPlacement, MegaGeometryStats, VirtualRay};
use crate::ray_scene::RawTlasInstance;
use crate::shared_pool::PoolSnapshot;
use crate::virtual_geometry::{
    PAGE_BYTES, PAGE_WORDS, PageEvent, PageId, VirtualGeometryRenderer, VirtualMesh,
};
use crate::virtual_geometry_cpu::{ClusterView, select};

const OP_MODE_EXPLICIT_DESTINATIONS: i32 = 1;
const OP_MODE_COMPUTE_SIZES: i32 = 2;

/// The world-space error a ray's cut may have, per metre between the camera and the model: a
/// millimetre at a metre, which is about the angle of a pixel at 1080p — the raster's own
/// budget, carried to where the raster does not look.
pub(crate) const RAY_ERROR_PER_METRE: f32 = 1.0e-3;

/// How far the camera may drift, as a share of its distance to a model, before the model's
/// ray cut is worked out again. A camera drifting by rebuilds nothing.
const REFRESH_SHARE: f32 = 0.1;

/// Frames between two re-cuts of a model the camera has moved away from (its pages unchanged).
/// Working a cut out costs about 50 µs for a statue of 2,000 clusters, so a walk past sixteen
/// statues re-cutting all of them every frame cost 0.8 ms of the render thread.
const RECUT_EVERY: u64 = 4;

/// Pages whose CLAS a frame builds at most (about 0.05 ms each on the RTX 4070); the rest wait
/// for the next frame, and a model under them traces its proxy until then.
const PAGES_PER_FRAME: usize = 64;

/// Pages sized in one batch at most.
const PAGES_PER_SIZING: usize = 512;

/// The pools' chunk size. A chunk is never moved or freed while the renderer lives, so a CLAS
/// or BLAS address stays put until its page or model gives it back.
const CHUNK_BYTES: u64 = 32 << 20;

/// Table rows the geometry index can name (24 bits).
const MAX_ROWS: u32 = 1 << 24;

/// Frames of timestamps in flight, and stamps a frame writes.
const TIMER_SLOTS: u32 = 8;
const STAMPS: u32 = 4;

/// Where build arguments start in the upload buffer, so every array is aligned for the build.
const ARGUMENT_ALIGNMENT: usize = 256;

/// A row of the cluster table. Must match `RayCluster` in `common/ray_scene.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq, Eq)]
struct Row {
    /// The cluster's first vertex float in the resident page buffer (a slot's first word plus
    /// the cluster's vertex offset); a material row keeps its material's slot here.
    vertex: u32,
    /// The cluster's first triangle word in the page buffer: one-byte indices, four a word.
    triangles: u32,
    /// The asset's own material index.
    material: u32,
    pad: u32,
}

/// A span of a pool: a chunk and where in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Region {
    chunk: u32,
    offset: u64,
    size: u64,
}

struct Chunk {
    buffer: RawBuffer,
    /// The first address in the buffer at the pool's alignment.
    base: u64,
    capacity: u64,
    /// Free spans by offset.
    free: BTreeMap<u64, u64>,
}

/// Acceleration-structure storage in chunks of raw memory, handed out first fit and given back
/// with its neighbours merged.
struct Pool {
    label: &'static str,
    alignment: u64,
    chunks: Vec<Chunk>,
    used: u64,
}

impl Pool {
    fn new(label: &'static str, alignment: u64) -> Self {
        Self {
            label,
            alignment: alignment.max(256),
            chunks: Vec::new(),
            used: 0,
        }
    }

    fn reserved(&self) -> u64 {
        self.chunks.iter().map(|chunk| chunk.capacity).sum()
    }

    fn address(&self, region: Region) -> u64 {
        self.chunks[region.chunk as usize].base + region.offset
    }

    fn alloc(&mut self, ctx: &Context, size: u64) -> Result<Region, String> {
        let size = size.max(1).next_multiple_of(self.alignment);
        for (index, chunk) in self.chunks.iter_mut().enumerate() {
            let found = chunk
                .free
                .iter()
                .find(|(_, span)| **span >= size)
                .map(|(offset, span)| (*offset, *span));
            if let Some((offset, span)) = found {
                chunk.free.remove(&offset);
                if span > size {
                    chunk.free.insert(offset + size, span - size);
                }
                self.used += size;
                return Ok(Region {
                    chunk: index as u32,
                    offset,
                    size,
                });
            }
        }
        let capacity = CHUNK_BYTES.max(size);
        let buffer = create_buffer(
            ctx,
            capacity,
            self.alignment,
            vk::BufferUsageFlags::ACCELERATION_STRUCTURE_STORAGE_KHR,
            false,
        )
        .map_err(|error| format!("{}: {error}", self.label))?;
        let mut free = BTreeMap::new();
        if capacity > size {
            free.insert(size, capacity - size);
        }
        self.chunks.push(Chunk {
            base: buffer.aligned(self.alignment),
            buffer,
            capacity,
            free,
        });
        self.used += size;
        Ok(Region {
            chunk: self.chunks.len() as u32 - 1,
            offset: 0,
            size,
        })
    }

    fn free(&mut self, region: Region) {
        let chunk = &mut self.chunks[region.chunk as usize];
        let mut offset = region.offset;
        let mut size = region.size;
        if let Some((&before, &span)) = chunk.free.range(..offset).next_back()
            && before + span == offset
        {
            chunk.free.remove(&before);
            offset = before;
            size += span;
        }
        if let Some(&span) = chunk.free.get(&(region.offset + region.size)) {
            chunk.free.remove(&(region.offset + region.size));
            size += span;
        }
        chunk.free.insert(offset, size);
        self.used -= region.size;
    }
}

/// The cluster table: rows handed out in runs, mirrored on the CPU so a bigger buffer can be
/// filled again, and written to the GPU a changed run at a time.
struct Table {
    buffer: wgpu::Buffer,
    rows: Vec<Row>,
    free: BTreeMap<u32, u32>,
    dirty: Vec<(u32, u32)>,
    grew: bool,
}

impl Table {
    fn new(device: &wgpu::Device) -> Self {
        let capacity = 1024;
        let mut free = BTreeMap::new();
        free.insert(0, capacity);
        Self {
            buffer: table_buffer(device, capacity),
            rows: vec![Row::zeroed(); capacity as usize],
            free,
            dirty: Vec::new(),
            grew: false,
        }
    }

    fn alloc(&mut self, count: u32) -> Option<u32> {
        let count = count.max(1);
        loop {
            let found = self
                .free
                .iter()
                .find(|(_, span)| **span >= count)
                .map(|(start, span)| (*start, *span));
            if let Some((start, span)) = found {
                self.free.remove(&start);
                if span > count {
                    self.free.insert(start + count, span - count);
                }
                return Some(start);
            }
            // Doubled, up to what a geometry index can name.
            let capacity = self.rows.len() as u32;
            if capacity >= MAX_ROWS {
                return None;
            }
            let bigger = (capacity * 2).min(MAX_ROWS);
            self.rows.resize(bigger as usize, Row::zeroed());
            self.release(capacity, bigger - capacity);
            self.grew = true;
        }
    }

    fn release(&mut self, start: u32, count: u32) {
        let count = count.max(1);
        let (mut start_at, mut size) = (start, count);
        if let Some((&before, &span)) = self.free.range(..start).next_back()
            && before + span == start
        {
            self.free.remove(&before);
            start_at = before;
            size += span;
        }
        if let Some(&span) = self.free.get(&(start + count)) {
            self.free.remove(&(start + count));
            size += span;
        }
        self.free.insert(start_at, size);
    }

    fn write(&mut self, start: u32, rows: &[Row]) {
        self.rows[start as usize..start as usize + rows.len()].copy_from_slice(rows);
        self.dirty.push((start, rows.len() as u32));
    }

    fn flush(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.grew {
            self.grew = false;
            self.buffer = table_buffer(device, self.rows.len() as u32);
            queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&self.rows));
            self.dirty.clear();
            return;
        }
        for (start, count) in self.dirty.drain(..) {
            queue.write_buffer(
                &self.buffer,
                u64::from(start) * size_of::<Row>() as u64,
                bytemuck::cast_slice(&self.rows[start as usize..(start + count) as usize]),
            );
        }
    }
}

fn table_buffer(device: &wgpu::Device, rows: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee ray clusters"),
        size: u64::from(rows.max(1)) * size_of::<Row>() as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// A cluster as a CLAS build reads it, out of the asset's header.
#[derive(Debug, Clone, Copy)]
struct Shape {
    vertex_offset: u32,
    triangle_offset: u32,
    vertex_count: u32,
    triangle_count: u32,
    material: u32,
}

/// What the pool needs of an asset: each page's clusters in the order their CLAS lie, and
/// each cluster's place in that order.
struct AssetClusters {
    page_clusters: Vec<Vec<u32>>,
    within_page: Vec<u32>,
    shapes: Vec<Shape>,
    /// Bumped whenever one of its pages gains or loses its CLAS, which is what sends its
    /// models' cuts to be worked out again.
    epoch: u64,
    /// Which of its pages have their CLAS built, which is what a ray cut may use: the
    /// `PageState::Built` pages, kept as a flag a page so a cut asks a vector, not the pool.
    built: Vec<bool>,
}

impl AssetClusters {
    /// A page gained (`true`) or lost its CLAS.
    fn set_built(&mut self, page: u32, built: bool) {
        if let Some(flag) = self.built.get_mut(page as usize) {
            *flag = built;
        }
        self.epoch += 1;
    }

    fn new(header: &ackee_geometry::GeometryHeader) -> Self {
        let mut page_clusters = vec![Vec::new(); header.pages.len()];
        let mut within_page = Vec::with_capacity(header.clusters.len());
        let mut shapes = Vec::with_capacity(header.clusters.len());
        for (index, cluster) in header.clusters.iter().enumerate() {
            let list = &mut page_clusters[cluster.page as usize];
            within_page.push(list.len() as u32);
            list.push(index as u32);
            shapes.push(Shape {
                vertex_offset: cluster.vertex_offset,
                triangle_offset: cluster.triangle_offset,
                vertex_count: cluster.vertex_count,
                triangle_count: cluster.triangle_count,
                material: cluster.material,
            });
        }
        Self {
            page_clusters,
            within_page,
            shapes,
            epoch: 0,
            built: vec![false; header.pages.len()],
        }
    }
}

enum PageState {
    /// Landed; its CLAS sizes are not known.
    Unsized,
    /// In the sizing batch that is out.
    Sizing,
    /// Sized, waiting for a frame's build budget.
    Queued(Vec<u32>),
    /// Its CLAS are built (or are being built by the frame being prepared).
    Built { region: Region, clas: Vec<u64> },
}

struct Page {
    slot: u32,
    /// Its clusters' first row in the table.
    rows: u32,
    count: u32,
    state: PageState,
}

/// A virtual model's cluster BLAS and the cut it was built from.
struct Instance {
    asset: u32,
    /// The asset-local clusters of the cut, in the order the BLAS names them.
    cut: Vec<u32>,
    /// Whether the cut is one the clusters can take (every page built, no coarser than the
    /// proxy). A model whose cut is not traces its proxy.
    usable: bool,
    /// Where the camera was, in the model's own space, and the asset's epoch, when the cut was
    /// worked out.
    camera: Vec3,
    epoch: u64,
    /// The BLAS, the clusters its space was sized for, and whether it holds `cut`.
    blas: Option<Region>,
    blas_clusters: u32,
    built: bool,
    /// The model's materials as table rows.
    materials: Option<(u32, Vec<u32>)>,
    seen: u64,
    triangles: u64,
}

/// One cluster operation's arguments, as offsets into the upload.
#[derive(Debug, Clone, Copy, Default)]
struct Operation {
    infos: u64,
    addresses: u64,
    count: u32,
    total_clusters: u32,
    max_clusters: u32,
}

/// What a frame prepared, for the recording and for rewinding a frame that never ran.
#[derive(Default)]
struct Plan {
    /// Prepared and not yet submitted.
    pending: bool,
    recorded: AtomicBool,
    frame: u64,
    arguments: Vec<u8>,
    sizing: Option<Operation>,
    clas: Option<Operation>,
    blas: Option<Operation>,
    /// Where each BLAS's info points into the upload (offset of its CLAS address list), filled
    /// in with the upload's address once it is known.
    blas_lists: Vec<(u64, u32)>,
    tlas: Option<(u64, u32)>,
    tlas_handle: Option<vk::AccelerationStructureKHR>,
    tlas_scratch: u64,
    scratch: u64,
    timer_slot: Option<u32>,
    /// For rewinding: pages sized, pages built and models built by this frame.
    sized_pages: Vec<PageId>,
    built_pages: Vec<PageId>,
    built_instances: Vec<(u64, u32)>,
}

/// A sizing batch that has gone to the GPU and not come back.
struct Sizing {
    frame: u64,
    pages: Vec<(PageId, u32, u32)>,
}

/// What a finished frame lets go of.
enum Garbage {
    Buffer(RawBuffer),
    /// Held for its drop, which lets wgpu free them once the frame naming them is done.
    Structures(#[allow(dead_code)] Vec<wgpu::Blas>),
}

/// The ray scene's cluster acceleration structures (see the module docs).
pub(crate) struct ClusterRays {
    ctx: Context,
    device: wgpu::Device,
    assets: BTreeMap<u32, AssetClusters>,
    pages: BTreeMap<PageId, Page>,
    slot_owner: BTreeMap<u32, PageId>,
    waiting: VecDeque<PageId>,
    queued: VecDeque<PageId>,
    clas_pool: Pool,
    blas_pool: Pool,
    table: Table,
    instances: BTreeMap<(u64, u32), Instance>,
    /// The page log is only a record of changes; one that was dropped while the path was off
    /// is made good from the streamer's own list.
    resync: bool,
    deterministic: bool,
    uploads: wgpu::Buffer,
    scratch: Option<RawBuffer>,
    /// Where a sizing batch's answers land, read by the CPU once the GPU is done.
    sizes_out: Option<RawBuffer>,
    /// Where explicit builds write the sizes they came to (not read).
    builds_out: Option<RawBuffer>,
    sizing: Option<Sizing>,
    timer: vk::QueryPool,
    timed: VecDeque<(u64, u32)>,
    /// Frames counted as they are submitted; the queue's callback raises `completed`.
    frame: u64,
    completed: Arc<AtomicU64>,
    graveyard: Vec<(u64, Garbage)>,
    plan: Plan,
    stats: MegaGeometryStats,
}

// SAFETY: the raw pointers inside are the mapped host-visible buffers, which are only written
// or read through `&mut self` (a sizing batch's answers, read in `prepare`); `record` takes
// `&self` and touches no mapped memory. The Vulkan handles are plain handles, and the frame half
// that owns this moves between the main and render threads whole, never shared while drawing.
unsafe impl Send for ClusterRays {}
// SAFETY: as above: nothing reachable through `&self` writes through a raw pointer.
unsafe impl Sync for ClusterRays {}

impl std::fmt::Debug for ClusterRays {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClusterRays")
            .field("pages", &self.pages.len())
            .field("instances", &self.instances.len())
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl Drop for ClusterRays {
    fn drop(&mut self) {
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        let ctx = &self.ctx;
        for (_, garbage) in self.graveyard.drain(..) {
            if let Garbage::Buffer(buffer) = garbage {
                destroy_buffer(ctx, &buffer);
            }
        }
        for chunk in self.clas_pool.chunks.iter().chain(&self.blas_pool.chunks) {
            destroy_buffer(ctx, &chunk.buffer);
        }
        for buffer in [&self.scratch, &self.sizes_out, &self.builds_out]
            .into_iter()
            .flatten()
        {
            destroy_buffer(ctx, buffer);
        }
        // SAFETY: the GPU is idle and the pool was made from this device.
        unsafe { ctx.device.destroy_query_pool(self.timer, None) };
    }
}

fn upload_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee mega geometry arguments"),
        size: size.max(ARGUMENT_ALIGNMENT as u64),
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::BLAS_INPUT,
        mapped_at_creation: false,
    })
}

/// Appends `items` to the upload at the next aligned offset and returns that offset.
fn push<T: Pod>(arguments: &mut Vec<u8>, items: &[T]) -> u64 {
    let at = arguments.len().next_multiple_of(ARGUMENT_ALIGNMENT);
    arguments.resize(at, 0);
    arguments.extend_from_slice(bytemuck::cast_slice(items));
    at as u64
}

fn triangle_input(count: u32) -> TriangleClusterInput {
    TriangleClusterInput {
        s_type: structure(ST_TRIANGLE_CLUSTER_INPUT),
        p_next: std::ptr::null_mut(),
        vertex_format: vk::Format::R32G32B32_SFLOAT,
        max_geometry_index_value: MAX_ROWS - 1,
        max_cluster_unique_geometry_count: 1,
        max_cluster_triangle_count: ackee_geometry::dag::MAX_CLUSTER_TRIANGLES as u32,
        max_cluster_vertex_count: ackee_geometry::dag::MAX_CLUSTER_VERTICES as u32,
        max_total_triangle_count: count * ackee_geometry::dag::MAX_CLUSTER_TRIANGLES as u32,
        max_total_vertex_count: count * ackee_geometry::dag::MAX_CLUSTER_VERTICES as u32,
        min_position_truncate_bit_count: 0,
    }
}

fn bottom_input(total: u32, per: u32) -> ClustersBottomLevelInput {
    ClustersBottomLevelInput {
        s_type: structure(ST_CLUSTERS_BOTTOM_LEVEL_INPUT),
        p_next: std::ptr::null_mut(),
        max_total_cluster_count: total.max(1),
        max_cluster_count_per_acceleration_structure: per.max(1),
    }
}

fn input_info(
    count: u32,
    op_type: i32,
    op_mode: i32,
    op_input: *mut std::ffi::c_void,
) -> ClusterInputInfo {
    ClusterInputInfo {
        s_type: structure(ST_CLUSTER_INPUT_INFO),
        p_next: std::ptr::null_mut(),
        max_acceleration_structure_count: count.max(1),
        flags: vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE,
        op_type,
        op_mode,
        op_input,
    }
}

impl ClusterRays {
    /// The pool for `device`, where it was made with the cluster extension.
    pub fn new(device: &wgpu::Device) -> Result<Self, String> {
        let ctx = Context::new(device)?;
        if ctx.cluster.is_none() {
            return Err("the device was made without VK_NV_cluster_acceleration_structure".into());
        }
        let info = vk::QueryPoolCreateInfo::default()
            .query_type(vk::QueryType::TIMESTAMP)
            .query_count(TIMER_SLOTS * STAMPS);
        // SAFETY: a plain query pool creation on a live device.
        let timer = unsafe { ctx.device.create_query_pool(&info, None) }
            .map_err(|error| format!("vkCreateQueryPool: {error}"))?;
        let clas_alignment = u64::from(ctx.properties.cluster_byte_alignment.max(1));
        let blas_alignment = u64::from(ctx.properties.cluster_bottom_level_byte_alignment.max(1));
        Ok(Self {
            clas_pool: Pool::new("the CLAS pool", clas_alignment),
            blas_pool: Pool::new("the cluster BLAS pool", blas_alignment),
            table: Table::new(device),
            uploads: upload_buffer(device, 64 * 1024),
            device: device.clone(),
            ctx,
            assets: BTreeMap::new(),
            pages: BTreeMap::new(),
            slot_owner: BTreeMap::new(),
            waiting: VecDeque::new(),
            queued: VecDeque::new(),
            instances: BTreeMap::new(),
            resync: true,
            deterministic: false,
            scratch: None,
            sizes_out: None,
            builds_out: None,
            sizing: None,
            timer,
            timed: VecDeque::new(),
            frame: 1,
            completed: Arc::new(AtomicU64::new(0)),
            graveyard: Vec::new(),
            plan: Plan::default(),
            stats: MegaGeometryStats::default(),
        })
    }

    /// The cluster table the scene's bind group names as `ray_clusters`.
    pub fn entries(&self) -> &wgpu::Buffer {
        &self.table.buffer
    }

    pub fn stats(&self) -> MegaGeometryStats {
        self.stats
    }

    /// Under deterministic streaming a sizing batch is waited for by the next frame, so what
    /// is built when follows the frame counter as the pages themselves do.
    pub fn set_deterministic(&mut self, deterministic: bool) {
        self.deterministic = deterministic;
    }

    /// A frame that does not trace with the clusters: the page log is dropped (the next frame
    /// that does reads the streamer's own list instead) and nothing is built.
    pub fn idle(&mut self, virtual_geometry: &mut VirtualGeometryRenderer) {
        self.rewind_if_pending();
        let _ = virtual_geometry.take_page_log();
        self.resync = true;
        self.collect();
        self.stats = MegaGeometryStats {
            clas_pool_bytes: self.clas_pool.reserved(),
            blas_pool_bytes: self.blas_pool.reserved(),
            ..MegaGeometryStats::default()
        };
    }

    /// The address of an ordinary BLAS, which a raw TLAS instance names it by.
    pub fn blas_address(&self, blas: &wgpu::Blas) -> u64 {
        let mut blas = blas.clone();
        // SAFETY: the handle is only read for its address, while `blas` keeps it alive.
        let Some(handle) = (unsafe { blas.as_hal::<Vulkan>() }).map(|hal| {
            // SAFETY: the handle is not destroyed here.
            unsafe { hal.raw_handle() }
        }) else {
            return 0;
        };
        // SAFETY: a live acceleration structure of this device.
        unsafe {
            self.ctx.accel.get_acceleration_structure_device_address(
                &vk::AccelerationStructureDeviceAddressInfoKHR::default()
                    .acceleration_structure(handle),
            )
        }
    }

    /// Lets go of what finished frames held.
    fn collect(&mut self) {
        let _ = self.device.poll(wgpu::PollType::Poll);
        let completed = self.completed.load(Ordering::Acquire);
        let ctx = &self.ctx;
        self.graveyard.retain(|(frame, garbage)| {
            if *frame > completed {
                return true;
            }
            if let Garbage::Buffer(buffer) = garbage {
                destroy_buffer(ctx, buffer);
            }
            false
        });
    }

    /// Undoes what a prepared frame decided when its commands never ran.
    fn rewind_if_pending(&mut self) {
        if !self.plan.pending {
            return;
        }
        let plan = std::mem::take(&mut self.plan);
        for page in plan.built_pages.iter().rev() {
            let Some(entry) = self.pages.get_mut(page) else {
                continue;
            };
            match std::mem::replace(&mut entry.state, PageState::Unsized) {
                PageState::Built { region, .. } => {
                    // Its sizes went with the region; it is sized again.
                    self.clas_pool.free(region);
                    self.waiting.push_front(*page);
                    if let Some(asset) = self.assets.get_mut(&page.0) {
                        asset.set_built(page.1, false);
                    }
                }
                other => entry.state = other,
            }
        }
        for page in &plan.sized_pages {
            if let Some(entry) = self.pages.get_mut(page)
                && matches!(entry.state, PageState::Sizing)
            {
                entry.state = PageState::Unsized;
                self.waiting.push_front(*page);
            }
        }
        if plan.sizing.is_some() {
            self.sizing = None;
        }
        for key in &plan.built_instances {
            if let Some(instance) = self.instances.get_mut(key) {
                instance.built = false;
                instance.cut.clear();
            }
        }
        if let Some(slot) = plan.timer_slot {
            self.timed
                .retain(|(frame, used)| !(*frame == plan.frame && *used == slot));
        }
    }

    fn evict(&mut self, page: PageId) {
        let Some(entry) = self.pages.remove(&page) else {
            return;
        };
        if self.slot_owner.get(&entry.slot) == Some(&page) {
            self.slot_owner.remove(&entry.slot);
        }
        self.table.release(entry.rows, entry.count);
        if let PageState::Built { region, .. } = entry.state {
            self.clas_pool.free(region);
            if let Some(asset) = self.assets.get_mut(&page.0) {
                asset.set_built(page.1, false);
            }
        }
    }

    fn land(&mut self, page: PageId, slot: u32) {
        let Some(asset) = self.assets.get(&page.0) else {
            return;
        };
        let Some(clusters) = asset.page_clusters.get(page.1 as usize) else {
            return;
        };
        let count = clusters.len() as u32;
        if count == 0 {
            return;
        }
        let Some(rows) = self.table.alloc(count) else {
            tracing::warn!("the ray scene's cluster table is full; a page traces its proxy");
            return;
        };
        let first_word = slot * PAGE_WORDS;
        let written: Vec<Row> = clusters
            .iter()
            .map(|&cluster| {
                let shape = asset.shapes[cluster as usize];
                Row {
                    vertex: first_word + shape.vertex_offset,
                    triangles: first_word + shape.triangle_offset,
                    material: shape.material,
                    pad: 0,
                }
            })
            .collect();
        self.table.write(rows, &written);
        self.pages.insert(
            page,
            Page {
                slot,
                rows,
                count,
                state: PageState::Unsized,
            },
        );
        self.slot_owner.insert(slot, page);
        self.waiting.push_back(page);
    }

    fn absorb(&mut self, events: Vec<PageEvent>) {
        for event in events {
            match event {
                PageEvent::Evicted(page, _) => self.evict(page),
                PageEvent::Loaded(page, slot) => {
                    // Whatever this pool thought was in the slot is not any more.
                    if let Some(owner) = self.slot_owner.get(&slot).copied() {
                        self.evict(owner);
                    }
                    self.evict(page);
                    self.land(page, slot);
                }
            }
        }
    }

    /// Reads a sizing batch back once the GPU has done it.
    fn take_sizes(&mut self) {
        let Some(sizing) = self.sizing.as_ref() else {
            return;
        };
        if self.deterministic {
            let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        } else {
            let _ = self.device.poll(wgpu::PollType::Poll);
        }
        if self.completed.load(Ordering::Acquire) < sizing.frame {
            return;
        }
        let sizing = self.sizing.take().expect("checked above");
        let total: u32 = sizing.pages.iter().map(|(_, _, count)| count).sum();
        let out = self.sizes_out.as_ref().expect("a batch went out");
        let sizes = out.read::<u32>(total as usize);
        let mut at = 0usize;
        for (page, rows, count) in sizing.pages {
            let page_sizes = sizes[at..at + count as usize].to_vec();
            at += count as usize;
            // A page evicted (or evicted and landed again) while it was being sized is sized
            // again, or not at all.
            if let Some(entry) = self.pages.get_mut(&page)
                && entry.rows == rows
                && matches!(entry.state, PageState::Sizing)
            {
                entry.state = PageState::Queued(page_sizes);
                self.queued.push_back(page);
            }
        }
    }

    /// Reads the timestamps of frames the GPU has finished.
    fn take_times(&mut self) {
        let completed = self.completed.load(Ordering::Acquire);
        while let Some(&(frame, slot)) = self.timed.front() {
            if frame > completed {
                break;
            }
            self.timed.pop_front();
            let mut values = [0u64; STAMPS as usize];
            // SAFETY: every query of the slot was written by a submission that has finished.
            let read = unsafe {
                self.ctx.device.get_query_pool_results(
                    self.timer,
                    slot * STAMPS,
                    &mut values,
                    vk::QueryResultFlags::TYPE_64,
                )
            };
            if read.is_ok() {
                let us = |from: usize, to: usize| {
                    (values[to].saturating_sub(values[from]) as f64 * self.ctx.timestamp_period
                        / 1.0e3)
                        .round() as u32
                };
                self.stats.clas_us = us(0, 1);
                self.stats.blas_us = us(1, 2);
                self.stats.tlas_us = us(2, 3);
            }
        }
    }

    fn ensure_scratch(&mut self, size: u64) -> Result<(), String> {
        let alignment = self.scratch_alignment();
        if self
            .scratch
            .as_ref()
            .is_some_and(|s| s.size >= size + alignment)
        {
            return Ok(());
        }
        let size = size.max(1 << 20).next_power_of_two();
        let buffer = create_buffer(
            &self.ctx,
            size,
            alignment,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            false,
        )?;
        if let Some(old) = self.scratch.replace(buffer) {
            self.graveyard.push((self.frame, Garbage::Buffer(old)));
        }
        Ok(())
    }

    fn scratch_alignment(&self) -> u64 {
        u64::from(self.ctx.properties.cluster_scratch_byte_alignment.max(1))
            .max(self.ctx.scratch_alignment)
            .max(256)
    }

    /// A raw output buffer of at least `size` bytes, replacing a smaller one.
    fn ensure_out(&mut self, sizes: bool, size: u64) -> Result<(), String> {
        let slot = if sizes {
            &mut self.sizes_out
        } else {
            &mut self.builds_out
        };
        if slot.as_ref().is_some_and(|out| out.size >= size) {
            return Ok(());
        }
        let size = size.max(64 * 1024).next_power_of_two();
        let buffer = create_buffer(
            &self.ctx,
            size,
            0,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            sizes,
        )?;
        if let Some(old) = slot.replace(buffer) {
            self.graveyard.push((self.frame, Garbage::Buffer(old)));
        }
        Ok(())
    }

    fn cluster_sizes(
        &self,
        input: &ClusterInputInfo,
    ) -> vk::AccelerationStructureBuildSizesInfoKHR<'static> {
        let fns = self.ctx.cluster.as_ref().expect("checked when made");
        let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
        // SAFETY: the input and what its `op_input` points to live for the call.
        unsafe { (fns.get_sizes)(self.ctx.device.handle(), input, &mut sizes) };
        sizes
    }

    /// Plans this frame's CLAS and cluster BLAS builds and answers, for each model in
    /// `offered`, where its cluster BLAS is — or `None`, where it traces its proxy. `None` for
    /// the whole frame where the clusters cannot be reached at all, which leaves the frame to
    /// the ordinary ray scene.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        virtual_geometry: &mut VirtualGeometryRenderer,
        meshes: &PoolSnapshot<VirtualMesh>,
        offered: &[VirtualRay<'_>],
        camera: Vec3,
    ) -> Option<Vec<Option<ClusterPlacement>>> {
        ackee_core::profile_scope!("mega geometry pages");
        self.rewind_if_pending();
        self.collect();
        self.take_times();
        let previous = self.stats;
        self.stats = MegaGeometryStats {
            clas_us: previous.clas_us,
            blas_us: previous.blas_us,
            tlas_us: previous.tlas_us,
            ..MegaGeometryStats::default()
        };
        self.plan = Plan {
            pending: true,
            frame: self.frame,
            ..Plan::default()
        };

        // Every asset the pool may be told about.
        for (_, mesh) in meshes.iter() {
            self.assets
                .entry(mesh.asset())
                .or_insert_with(|| AssetClusters::new(mesh.header()));
        }
        let events = virtual_geometry.take_page_log();
        if std::mem::take(&mut self.resync) {
            // What the pool believes against what is resident: whatever differs is evicted
            // and landed again.
            let resident: BTreeMap<PageId, u32> =
                virtual_geometry.resident_pages().into_iter().collect();
            let stale: Vec<PageId> = self
                .pages
                .iter()
                .filter(|(page, entry)| resident.get(page) != Some(&entry.slot))
                .map(|(page, _)| *page)
                .collect();
            for page in stale {
                self.evict(page);
            }
            for (page, slot) in resident {
                if !self.pages.contains_key(&page) {
                    self.land(page, slot);
                }
            }
        } else {
            self.absorb(events);
        }
        self.take_sizes();

        let pages_address = self
            .ctx
            .wgpu_buffer_address(virtual_geometry.buffers().pages);
        let pages_address = match pages_address {
            Ok(address) => address,
            Err(error) => {
                tracing::error!(%error, "RTX Mega Geometry cannot reach the page buffer");
                self.plan.pending = false;
                return None;
            }
        };

        self.plan_sizing(pages_address);
        self.plan_clas(pages_address);
        let placements = {
            ackee_core::profile_scope!("mega geometry ray cuts");
            self.plan_instances(offered, camera)
        };

        self.table.flush(device, queue);
        let (built, waiting) =
            self.pages
                .values()
                .fold((0, 0), |(built, waiting), page| match page.state {
                    PageState::Built { .. } => (built + 1, waiting),
                    _ => (built, waiting + 1),
                });
        self.stats.pages_built = built;
        self.stats.pages_waiting = waiting;
        self.stats.clas = self
            .pages
            .values()
            .filter(|page| matches!(page.state, PageState::Built { .. }))
            .map(|page| page.count)
            .sum();
        self.stats.clas_bytes = self.clas_pool.used;
        self.stats.clas_pool_bytes = self.clas_pool.reserved();
        self.stats.blas = self
            .instances
            .values()
            .filter(|instance| instance.blas.is_some())
            .count() as u32;
        self.stats.blas_bytes = self.blas_pool.used;
        self.stats.blas_pool_bytes = self.blas_pool.reserved();
        Some(placements)
    }

    /// The frame's sizing batch: pages whose sizes are not known, while no batch is out.
    fn plan_sizing(&mut self, pages_address: u64) {
        if self.sizing.is_some() {
            return;
        }
        let mut infos: Vec<BuildTriangleClusterInfo> = Vec::new();
        let mut batch = Vec::new();
        while let Some(page) = self.waiting.pop_front() {
            if batch.len() >= PAGES_PER_SIZING {
                self.waiting.push_front(page);
                break;
            }
            let Some(entry) = self.pages.get_mut(&page) else {
                continue;
            };
            if !matches!(entry.state, PageState::Unsized) {
                continue;
            }
            let asset = &self.assets[&page.0];
            push_infos(&mut infos, asset, page.1, entry, pages_address);
            entry.state = PageState::Sizing;
            batch.push((page, entry.rows, entry.count));
        }
        if batch.is_empty() {
            return;
        }
        let count = infos.len() as u32;
        if let Err(error) = self.ensure_out(true, u64::from(count) * 4) {
            tracing::error!(%error, "RTX Mega Geometry cannot size its CLAS");
            for (page, _, _) in &batch {
                if let Some(entry) = self.pages.get_mut(page) {
                    entry.state = PageState::Unsized;
                }
            }
            self.waiting.extend(batch.iter().map(|(page, _, _)| *page));
            return;
        }
        let infos_at = push(&mut self.plan.arguments, &infos);
        self.plan.sizing = Some(Operation {
            infos: infos_at,
            count,
            ..Operation::default()
        });
        let mut triangles = triangle_input(count);
        let input = input_info(
            count,
            OP_TYPE_BUILD_TRIANGLE_CLUSTER,
            OP_MODE_COMPUTE_SIZES,
            (&raw mut triangles).cast(),
        );
        self.plan.scratch = self
            .plan
            .scratch
            .max(self.cluster_sizes(&input).build_scratch_size);
        self.plan.sized_pages = batch.iter().map(|(page, _, _)| *page).collect();
        self.stats.pages_sized_now = batch.len() as u32;
        self.sizing = Some(Sizing {
            frame: self.frame,
            pages: batch,
        });
    }

    /// The frame's CLAS builds: sized pages, as many as the budget holds, into the pool.
    fn plan_clas(&mut self, pages_address: u64) {
        let mut infos: Vec<BuildTriangleClusterInfo> = Vec::new();
        let mut addresses: Vec<u64> = Vec::new();
        let mut built = Vec::new();
        while built.len() < PAGES_PER_FRAME {
            let Some(page) = self.queued.pop_front() else {
                break;
            };
            let Some(entry) = self.pages.get(&page) else {
                continue;
            };
            let PageState::Queued(sizes) = &entry.state else {
                continue;
            };
            let alignment = self.clas_pool.alignment;
            let offsets: Vec<u64> = sizes
                .iter()
                .scan(0u64, |at, &size| {
                    let here = *at;
                    *at += u64::from(size).max(1).next_multiple_of(alignment);
                    Some(here)
                })
                .collect();
            let total = sizes
                .iter()
                .map(|&size| u64::from(size).max(1).next_multiple_of(alignment))
                .sum::<u64>();
            let region = match self.clas_pool.alloc(&self.ctx, total) {
                Ok(region) => region,
                Err(error) => {
                    tracing::error!(%error, "RTX Mega Geometry has no room for a page's CLAS");
                    self.queued.push_front(page);
                    break;
                }
            };
            let base = self.clas_pool.address(region);
            let clas: Vec<u64> = offsets.iter().map(|offset| base + offset).collect();
            let entry = self.pages.get_mut(&page).expect("found above");
            push_infos(
                &mut infos,
                &self.assets[&page.0],
                page.1,
                entry,
                pages_address,
            );
            addresses.extend_from_slice(&clas);
            entry.state = PageState::Built { region, clas };
            if let Some(asset) = self.assets.get_mut(&page.0) {
                asset.set_built(page.1, true);
            }
            built.push(page);
        }
        if built.is_empty() {
            return;
        }
        let count = infos.len() as u32;
        let infos_at = push(&mut self.plan.arguments, &infos);
        let addresses_at = push(&mut self.plan.arguments, &addresses);
        self.plan.clas = Some(Operation {
            infos: infos_at,
            addresses: addresses_at,
            count,
            ..Operation::default()
        });
        let mut triangles = triangle_input(count);
        let input = input_info(
            count,
            OP_TYPE_BUILD_TRIANGLE_CLUSTER,
            OP_MODE_EXPLICIT_DESTINATIONS,
            (&raw mut triangles).cast(),
        );
        self.plan.scratch = self
            .plan
            .scratch
            .max(self.cluster_sizes(&input).build_scratch_size);
        self.stats.pages_built_now = built.len() as u32;
        self.stats.clas_built_now = count;
        self.plan.built_pages = built;
    }

    /// Each offered model's ray cut, and the BLAS builds for those whose cut changed.
    fn plan_instances(
        &mut self,
        offered: &[VirtualRay<'_>],
        camera: Vec3,
    ) -> Vec<Option<ClusterPlacement>> {
        let frame = self.frame;
        let mut placements = Vec::with_capacity(offered.len());
        let mut lists: Vec<u64> = Vec::new();
        let mut builds: Vec<(u64, u32, u64)> = Vec::new();
        let mut destinations: Vec<u64> = Vec::new();
        let mut max_clusters = 0u32;
        for (index, ray) in offered.iter().enumerate() {
            let asset_index = ray.mesh.asset();
            let header = ray.mesh.header();
            let Some(asset) = self.assets.get(&asset_index) else {
                placements.push(None);
                continue;
            };
            let epoch = asset.epoch;
            // The camera in the model's own space, where the DAG's errors are measured.
            let inverse = ray.model.inverse();
            let local_camera = inverse.transform_point3(camera);
            let bounds = ray.mesh.bounds();
            let centre = (bounds.min + bounds.max) * 0.5;
            let radius = (bounds.max - bounds.min).length() * 0.5;
            let reach = (local_camera.distance(centre) - radius).max(0.0);

            let instance = self.instances.entry(ray.key).or_insert_with(|| Instance {
                asset: asset_index,
                cut: Vec::new(),
                usable: false,
                camera: local_camera,
                epoch: u64::MAX,
                blas: None,
                blas_clusters: 0,
                built: false,
                materials: None,
                seen: frame,
                triangles: 0,
            });
            if instance.asset != asset_index {
                // The model now shows another asset: its old cut means nothing.
                instance.asset = asset_index;
                instance.cut.clear();
                instance.epoch = u64::MAX;
                instance.built = false;
            }
            instance.seen = frame;

            // A model whose pages changed is cut again now: a page that left must leave its
            // BLAS this frame. One the camera merely moved away from waits for its turn, a
            // frame in `RECUT_EVERY`, so a walking camera re-cuts a share of the models a frame
            // rather than all of them.
            let moved = instance.camera.distance(local_camera) > REFRESH_SHARE * reach.max(0.05);
            let turn = (frame + index as u64).is_multiple_of(RECUT_EVERY);
            let stale = instance.epoch != epoch || instance.cut.is_empty() || (moved && turn);
            if stale {
                let built = &asset.built;
                let resident = |page: u32| built.get(page as usize).copied().unwrap_or(false);
                let view = ClusterView {
                    camera: local_camera,
                    // An error of `e` at distance `d` is allowed where `e <= k d`: the
                    // projection the raster makes, with `1 / k` for its scale and a threshold of
                    // one.
                    scale: 1.0 / RAY_ERROR_PER_METRE,
                    error: 1.0,
                    frustum: None,
                    cone_culling: false,
                    perspective: true,
                    max_error: ackee_geometry::PROXY_ERROR,
                };
                let selection = select(header, &view, &resident);
                let proxy_or_better = selection.drawn.iter().all(|&cluster| {
                    let cluster = &header.clusters[cluster as usize];
                    resident(cluster.page) && cluster.error <= ackee_geometry::PROXY_ERROR
                });
                instance.usable = proxy_or_better && !selection.drawn.is_empty();
                if selection.drawn != instance.cut {
                    instance.cut = selection.drawn;
                    instance.built = false;
                }
                instance.camera = local_camera;
                instance.epoch = epoch;
                instance.triangles = instance
                    .cut
                    .iter()
                    .map(|&c| u64::from(header.clusters[c as usize].triangle_count))
                    .sum();
            }
            if !instance.usable {
                placements.push(None);
                continue;
            }

            // The model's materials as table rows: the asset's own list, falling back on the
            // entity's where one did not load.
            let slots: Vec<u32> = (0..header.materials.max(1))
                .map(|index| ray.mesh.material(index, ray.material).index())
                .collect();
            if instance.materials.as_ref().map(|(_, s)| s) != Some(&slots) {
                if let Some((rows, old)) = instance.materials.take() {
                    self.table.release(rows, old.len() as u32);
                }
                let Some(rows) = self.table.alloc(slots.len() as u32) else {
                    placements.push(None);
                    continue;
                };
                let written: Vec<Row> = slots
                    .iter()
                    .map(|&slot| Row {
                        vertex: slot,
                        ..Row::zeroed()
                    })
                    .collect();
                self.table.write(rows, &written);
                instance.materials = Some((rows, slots));
            }

            if !instance.built {
                let clusters = instance.cut.len() as u32;
                if instance.blas.is_none() || instance.blas_clusters < clusters {
                    if let Some(old) = instance.blas.take() {
                        self.blas_pool.free(old);
                    }
                    let room = clusters.next_power_of_two();
                    let bound = {
                        let mut bottom = bottom_input(room, room);
                        let input = input_info(
                            1,
                            OP_TYPE_BUILD_CLUSTERS_BOTTOM_LEVEL,
                            OP_MODE_IMPLICIT_DESTINATIONS,
                            (&raw mut bottom).cast(),
                        );
                        let fns = self.ctx.cluster.as_ref().expect("checked when made");
                        let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
                        // SAFETY: the input and its `op_input` live for the call.
                        unsafe { (fns.get_sizes)(self.ctx.device.handle(), &input, &mut sizes) };
                        sizes.acceleration_structure_size
                    };
                    match self.blas_pool.alloc(&self.ctx, bound) {
                        Ok(region) => {
                            instance.blas = Some(region);
                            instance.blas_clusters = room;
                        }
                        Err(error) => {
                            tracing::error!(%error, "RTX Mega Geometry has no room for a BLAS");
                            placements.push(None);
                            continue;
                        }
                    }
                }
                let asset = &self.assets[&asset_index];
                let list_at = lists.len() as u64;
                for &cluster in &instance.cut {
                    let page = (asset_index, header.clusters[cluster as usize].page);
                    let within = asset.within_page[cluster as usize] as usize;
                    let Some(Page {
                        state: PageState::Built { clas, .. },
                        ..
                    }) = self.pages.get(&page)
                    else {
                        unreachable!("the cut is made of built pages");
                    };
                    lists.push(clas[within]);
                }
                let address = self
                    .blas_pool
                    .address(instance.blas.expect("allocated above"));
                builds.push((list_at, clusters, address));
                destinations.push(address);
                max_clusters = max_clusters.max(clusters);
                instance.built = true;
                self.plan.built_instances.push(ray.key);
            }
            self.stats.clustered_instances += 1;
            self.stats.traced_clusters += instance.cut.len() as u32;
            self.stats.traced_triangles += instance.triangles;
            let (rows, slots) = instance.materials.as_ref().expect("written above");
            placements.push(Some(ClusterPlacement {
                blas_address: self
                    .blas_pool
                    .address(instance.blas.expect("allocated above")),
                materials_base: *rows,
                materials_count: slots.len() as u32,
            }));
        }
        self.stats.proxy_instances = placements.iter().filter(|p| p.is_none()).count() as u32;

        // Models not offered this frame give their BLAS and rows back.
        let gone: Vec<(u64, u32)> = self
            .instances
            .iter()
            .filter(|(_, instance)| instance.seen != frame)
            .map(|(key, _)| *key)
            .collect();
        for key in gone {
            let instance = self.instances.remove(&key).expect("listed above");
            if let Some(region) = instance.blas {
                self.blas_pool.free(region);
            }
            if let Some((rows, slots)) = instance.materials {
                self.table.release(rows, slots.len() as u32);
            }
        }

        if !builds.is_empty() {
            let count = builds.len() as u32;
            let total = lists.len() as u32;
            let lists_at = push(&mut self.plan.arguments, &lists);
            // The infos name their lists by address, which is only known once the upload's
            // size is: they are written in `prepare_tlas`.
            self.plan.blas_lists = builds
                .iter()
                .map(|(at, clusters, _)| (lists_at + at * 8, *clusters))
                .collect();
            let infos_at = push(
                &mut self.plan.arguments,
                &vec![BuildClustersBottomLevelInfo::zeroed(); builds.len()],
            );
            let addresses_at = push(&mut self.plan.arguments, &destinations);
            self.plan.blas = Some(Operation {
                infos: infos_at,
                addresses: addresses_at,
                count,
                total_clusters: total,
                max_clusters,
            });
            let mut bottom = bottom_input(total, max_clusters);
            let input = input_info(
                count,
                OP_TYPE_BUILD_CLUSTERS_BOTTOM_LEVEL,
                OP_MODE_EXPLICIT_DESTINATIONS,
                (&raw mut bottom).cast(),
            );
            self.plan.scratch = self
                .plan
                .scratch
                .max(self.cluster_sizes(&input).build_scratch_size);
            self.stats.blas_built_now = count;
        }
        placements
    }

    /// The TLAS's instances, the BLAS they name (held until the frame is done), and the upload
    /// of everything the frame's raw encoder reads.
    pub fn prepare_tlas(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tlas: &wgpu::Tlas,
        instances: &[RawTlasInstance],
        keep: Vec<wgpu::Blas>,
    ) {
        if !self.plan.pending {
            return;
        }
        ackee_core::profile_scope!("mega geometry TLAS");
        let count = instances.len() as u32;
        let at = push(&mut self.plan.arguments, instances);
        self.plan.tlas = Some((at, count));
        let mut tlas = tlas.clone();
        // SAFETY: the handle is read, and used only by this frame's recording while the scene
        // keeps the TLAS.
        self.plan.tlas_handle = (unsafe { tlas.as_hal::<Vulkan>() }).map(|hal| {
            // SAFETY: the handle is not destroyed here.
            unsafe { hal.raw_handle() }
        });
        self.stats.tlas_instances = count;
        // The TLAS's scratch.
        let geometries = [vk::AccelerationStructureGeometryKHR::default()
            .geometry_type(vk::GeometryTypeKHR::INSTANCES)
            .geometry(vk::AccelerationStructureGeometryDataKHR {
                instances: vk::AccelerationStructureGeometryInstancesDataKHR::default(),
            })];
        let build = vk::AccelerationStructureBuildGeometryInfoKHR::default()
            .ty(vk::AccelerationStructureTypeKHR::TOP_LEVEL)
            .flags(vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_BUILD)
            .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
            .geometries(&geometries);
        let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
        // SAFETY: one instance geometry, counted.
        unsafe {
            self.ctx.accel.get_acceleration_structure_build_sizes(
                vk::AccelerationStructureBuildTypeKHR::DEVICE,
                &build,
                &[count.max(1)],
                &mut sizes,
            )
        };
        self.plan.tlas_scratch = sizes.build_scratch_size;
        self.plan.scratch = self.plan.scratch.max(sizes.build_scratch_size);
        if !keep.is_empty() {
            self.graveyard.push((self.frame, Garbage::Structures(keep)));
        }

        // Scratch, and the explicit builds' size outputs.
        if let Err(error) = self.ensure_scratch(self.plan.scratch) {
            tracing::error!(%error, "RTX Mega Geometry has no scratch");
        }
        let outputs = self
            .plan
            .clas
            .map_or(0, |op| op.count)
            .max(self.plan.blas.map_or(0, |op| op.count));
        if let Err(error) = self.ensure_out(false, u64::from(outputs.max(1)) * 4) {
            tracing::error!(%error, "RTX Mega Geometry has no build output");
        }

        // The upload, now that its size is known, and the BLAS infos that name it.
        let size = (self.plan.arguments.len() as u64).next_power_of_two();
        if self.uploads.size() < size {
            self.uploads = upload_buffer(device, size);
        }
        match self.ctx.wgpu_buffer_address(&self.uploads) {
            Ok(address) => {
                if let Some(op) = self.plan.blas {
                    let infos: Vec<BuildClustersBottomLevelInfo> = self
                        .plan
                        .blas_lists
                        .iter()
                        .map(|&(at, clusters)| BuildClustersBottomLevelInfo {
                            cluster_references_count: clusters,
                            cluster_references_stride: 8,
                            cluster_references: address + at,
                        })
                        .collect();
                    let bytes: &[u8] = bytemuck::cast_slice(&infos);
                    let start = op.infos as usize;
                    self.plan.arguments[start..start + bytes.len()].copy_from_slice(bytes);
                }
            }
            Err(error) => tracing::error!(%error, "RTX Mega Geometry cannot reach its upload"),
        }
        if !self.plan.arguments.is_empty() {
            queue.write_buffer(&self.uploads, 0, &self.plan.arguments);
        }
        self.stats.argument_bytes = self.plan.arguments.len() as u64;
        self.stats.scratch_bytes = self.scratch.as_ref().map_or(0, |s| s.size);
        self.stats.active = true;
    }

    /// The frame's raw encoder: sizing, CLAS, cluster BLAS and the TLAS, between two global
    /// barriers, with the TLAS marked built for wgpu.
    pub fn record(
        &self,
        device: &wgpu::Device,
        tlas: &wgpu::Tlas,
    ) -> Result<wgpu::CommandBuffer, String> {
        ackee_core::profile_scope!("mega geometry record");
        let plan = &self.plan;
        let (Some((tlas_at, tlas_count)), Some(tlas_handle), Some(scratch)) =
            (plan.tlas, plan.tlas_handle, self.scratch.as_ref())
        else {
            return Err("the frame's TLAS was not prepared".into());
        };
        let ctx = &self.ctx;
        let fns = ctx.cluster.as_ref().expect("checked when made");
        let uploads = ctx.wgpu_buffer_address(&self.uploads)?;
        let scratch_address = scratch.aligned(self.scratch_alignment());
        let timer_slot = (self.timed.len() < TIMER_SLOTS as usize)
            .then_some((plan.frame % u64::from(TIMER_SLOTS)) as u32)
            .filter(|slot| !self.timed.iter().any(|(_, used)| used == slot));
        let builds_out = self.builds_out.as_ref().map_or(0, |out| out.address);
        let region = |address: u64, stride: u64, count: u32| vk::StridedDeviceAddressRegionKHR {
            device_address: address,
            stride,
            size: stride * u64::from(count),
        };

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ackee mega geometry"),
        });
        let record = |cmd: vk::CommandBuffer| {
            let stamp = |index: u32| {
                if let Some(slot) = timer_slot {
                    // SAFETY: recording into an open command buffer; the query was reset in it.
                    unsafe {
                        ctx.device.cmd_write_timestamp(
                            cmd,
                            vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                            self.timer,
                            slot * STAMPS + index,
                        )
                    };
                }
            };
            barrier(ctx, cmd);
            if let Some(slot) = timer_slot {
                // SAFETY: as above, outside any pass.
                unsafe {
                    ctx.device
                        .cmd_reset_query_pool(cmd, self.timer, slot * STAMPS, STAMPS)
                };
            }
            stamp(0);
            if let (Some(op), Some(out)) = (plan.sizing, self.sizes_out.as_ref()) {
                let mut triangles = triangle_input(op.count);
                let info = ClusterCommandsInfo {
                    s_type: structure(ST_CLUSTER_COMMANDS_INFO),
                    p_next: std::ptr::null_mut(),
                    input: input_info(
                        op.count,
                        OP_TYPE_BUILD_TRIANGLE_CLUSTER,
                        OP_MODE_COMPUTE_SIZES,
                        (&raw mut triangles).cast(),
                    ),
                    dst_implicit_data: 0,
                    scratch_data: scratch_address,
                    dst_addresses_array: region(0, 0, 0),
                    dst_sizes_array: region(out.address, 4, op.count),
                    src_infos_array: region(uploads + op.infos, 64, op.count),
                    src_infos_count: 0,
                    address_resolution_flags: 0,
                };
                // SAFETY: every address is a live buffer of the size and usage the operation
                // reads or writes, and the chained input outlives the call.
                unsafe { (fns.build)(cmd, &info) };
                barrier(ctx, cmd);
            }
            if let Some(op) = plan.clas {
                let mut triangles = triangle_input(op.count);
                let info = ClusterCommandsInfo {
                    s_type: structure(ST_CLUSTER_COMMANDS_INFO),
                    p_next: std::ptr::null_mut(),
                    input: input_info(
                        op.count,
                        OP_TYPE_BUILD_TRIANGLE_CLUSTER,
                        OP_MODE_EXPLICIT_DESTINATIONS,
                        (&raw mut triangles).cast(),
                    ),
                    dst_implicit_data: 0,
                    scratch_data: scratch_address,
                    dst_addresses_array: region(uploads + op.addresses, 8, op.count),
                    dst_sizes_array: region(builds_out, 4, op.count),
                    src_infos_array: region(uploads + op.infos, 64, op.count),
                    src_infos_count: 0,
                    address_resolution_flags: 0,
                };
                // SAFETY: as above; the destinations were sized by the sizing pass.
                unsafe { (fns.build)(cmd, &info) };
                barrier(ctx, cmd);
            }
            stamp(1);
            if let Some(op) = plan.blas {
                let mut bottom = bottom_input(op.total_clusters, op.max_clusters);
                let info = ClusterCommandsInfo {
                    s_type: structure(ST_CLUSTER_COMMANDS_INFO),
                    p_next: std::ptr::null_mut(),
                    input: input_info(
                        op.count,
                        OP_TYPE_BUILD_CLUSTERS_BOTTOM_LEVEL,
                        OP_MODE_EXPLICIT_DESTINATIONS,
                        (&raw mut bottom).cast(),
                    ),
                    dst_implicit_data: 0,
                    scratch_data: scratch_address,
                    dst_addresses_array: region(uploads + op.addresses, 8, op.count),
                    dst_sizes_array: region(builds_out, 4, op.count),
                    src_infos_array: region(uploads + op.infos, 16, op.count),
                    src_infos_count: 0,
                    address_resolution_flags: 0,
                };
                // SAFETY: as above; the CLAS each BLAS names were built before the barrier.
                unsafe { (fns.build)(cmd, &info) };
                barrier(ctx, cmd);
            }
            stamp(2);
            let geometries = [vk::AccelerationStructureGeometryKHR::default()
                .geometry_type(vk::GeometryTypeKHR::INSTANCES)
                .geometry(vk::AccelerationStructureGeometryDataKHR {
                    instances: vk::AccelerationStructureGeometryInstancesDataKHR::default()
                        .array_of_pointers(false)
                        .data(vk::DeviceOrHostAddressConstKHR {
                            device_address: uploads + tlas_at,
                        }),
                })];
            let build = vk::AccelerationStructureBuildGeometryInfoKHR::default()
                .ty(vk::AccelerationStructureTypeKHR::TOP_LEVEL)
                .flags(vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_BUILD)
                .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
                .geometries(&geometries)
                .dst_acceleration_structure(tlas_handle)
                .scratch_data(vk::DeviceOrHostAddressKHR {
                    device_address: scratch_address,
                });
            let ranges = [
                vk::AccelerationStructureBuildRangeInfoKHR::default().primitive_count(tlas_count)
            ];
            // SAFETY: the instances, the destination (the scene's TLAS, made by wgpu for at
            // least this many instances with the same flags) and the scratch are live; every
            // BLAS an instance names was built before the barrier above or in an earlier frame.
            unsafe {
                ctx.accel
                    .cmd_build_acceleration_structures(cmd, &[build], &[&ranges])
            };
            barrier(ctx, cmd);
            stamp(3);
            if plan.sizing.is_some() {
                // The sizes, visible to the host that reads them once the frame is done.
                let memory = vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::MEMORY_WRITE)
                    .dst_access_mask(vk::AccessFlags::HOST_READ);
                // SAFETY: recording into an open command buffer, outside any pass.
                unsafe {
                    ctx.device.cmd_pipeline_barrier(
                        cmd,
                        vk::PipelineStageFlags::ALL_COMMANDS,
                        vk::PipelineStageFlags::HOST,
                        vk::DependencyFlags::empty(),
                        &[memory],
                        &[],
                        &[],
                    )
                };
            }
        };
        // SAFETY: the encoder is fresh and used only raw; the commands name objects that live
        // until the frame is done (the pools and scratch are only destroyed once a finished
        // frame lets them go, and the BLAS the TLAS names are held as long).
        let recorded = unsafe {
            encoder.as_hal_mut::<Vulkan, _, _>(|encoder| encoder.map(|e| record(e.raw_handle())))
        };
        recorded.ok_or_else(|| "the encoder is not a Vulkan encoder".to_owned())?;
        // SAFETY: the TLAS was built in this encoder, after every BLAS it names.
        unsafe { encoder.mark_acceleration_structures_built(std::iter::empty(), [tlas]) };
        plan.recorded.store(true, Ordering::Release);
        Ok(encoder.finish())
    }

    /// After the frame's submission: counts the frame, and has the queue say when it is done.
    pub fn submitted(&mut self, queue: &wgpu::Queue) {
        if self.plan.pending {
            if self.plan.recorded.load(Ordering::Acquire) {
                self.plan.pending = false;
                let slot = (self.plan.frame % u64::from(TIMER_SLOTS)) as u32;
                if self.timed.len() < TIMER_SLOTS as usize
                    && !self.timed.iter().any(|(_, used)| *used == slot)
                {
                    self.timed.push_back((self.plan.frame, slot));
                }
            } else {
                self.rewind_if_pending();
            }
        }
        let frame = self.frame;
        let completed = Arc::clone(&self.completed);
        queue.on_submitted_work_done(move || {
            completed.fetch_max(frame, Ordering::AcqRel);
        });
        self.frame += 1;
    }
}

/// A build description per cluster of `page`, reading its vertices and indices in place from
/// the page's slot and naming its table row as its geometry index.
fn push_infos(
    infos: &mut Vec<BuildTriangleClusterInfo>,
    asset: &AssetClusters,
    page: u32,
    entry: &Page,
    pages_address: u64,
) {
    let slot_address = pages_address + u64::from(entry.slot) * PAGE_BYTES;
    for (index, &cluster) in asset.page_clusters[page as usize].iter().enumerate() {
        let shape = asset.shapes[cluster as usize];
        let row = entry.rows + index as u32;
        infos.push(BuildTriangleClusterInfo {
            cluster_id: row,
            cluster_flags: 0,
            packed: shape.triangle_count | (shape.vertex_count << 9) | (INDEX_FORMAT_8BIT << 24),
            // Not opaque: a masked material is alpha tested at the candidate, as on the
            // triangle path. Two-sided, as a triangle BLAS's geometry is.
            geometry: (row & 0x00ff_ffff) | (GEOMETRY_CULL_DISABLE << 29),
            index_buffer_stride: 0,
            vertex_buffer_stride: (ackee_geometry::VERTEX_FLOATS * 4) as u16,
            geometry_index_and_flags_buffer_stride: 0,
            opacity_micromap_index_buffer_stride: 0,
            index_buffer: slot_address + u64::from(shape.triangle_offset) * 4,
            vertex_buffer: slot_address + u64::from(shape.vertex_offset) * 4,
            geometry_index_and_flags_buffer: 0,
            opacity_micromap_array: 0,
            opacity_micromap_index_buffer: 0,
        });
    }
}
