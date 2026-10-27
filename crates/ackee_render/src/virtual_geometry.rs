//! Virtual geometry at run time: the resident cluster data, and the pages that stream into it.
//!
//! A cooked `*.ackgeo` ([`ackee_geometry::format`]) is two things. The **header** — cluster
//! descriptors, the groups they expand to, the roots and the page table — is small and stays
//! resident for as long as the asset is loaded: it is what a traversal reads, and a traversal
//! that had to wait for a descriptor to arrive could not decide anything. The **pages** hold
//! the geometry, 128 KiB each, and are what streams.
//!
//! # One buffer, slots and a table
//!
//! Every resident page of every asset lives in one storage buffer, cut into equal slots of
//! [`PAGE_WORDS`] words. A cluster does not know its slot: it names its page, the page table
//! says which slot that page is in (or [`NOT_RESIDENT`]), and the traversal refuses to expand
//! into a cluster whose page is not there. That indirection is what lets a page move — evicted
//! and streamed back into another slot — without a single cluster descriptor being rewritten.
//!
//! Indices are shifted into the shared arrays when an asset is uploaded, as the geometry arena
//! does for meshlets: a cluster's `page` is an index into the whole page table and its `group`
//! into the whole group array, so a shader reads them without knowing which asset it is looking
//! at.
//!
//! # What asks for a page
//!
//! The GPU does. The traversal writes the pages it wanted and could not have into a request
//! buffer, which is copied out and mapped without blocking, so the answer arrives a frame or
//! two later (`crate::gpu_timing`'s readback pattern). `PageStreamer` then reads them on the
//! VFS workers, evicting the least recently needed pages when the budget is full.
//!
//! Two kinds of page never wait. A **root page** loads synchronously when the asset does, so
//! there is always *something* to draw for every cluster and a frame never has a hole in it —
//! and so a replay is frame-exact, which it could not be if what was drawn depended on how
//! quickly a disk answered. And a page a request marks as **required** is waited for rather
//! than deferred, which is how the editor and the tools get a finished picture.

use std::collections::{BTreeMap, BTreeSet};

use ackee_core::Handle;
use ackee_geometry::GeometryHeader;
use ackee_vfs::Pending;
use bytemuck::{Pod, Zeroable};

use crate::gpu_scene::Aabb;
use crate::renderer::Material;

/// Words a page holds, which is also the size of a slot in the resident buffer.
pub const PAGE_WORDS: u32 = ackee_geometry::PAGE_WORDS as u32;
/// Bytes a page holds.
pub const PAGE_BYTES: u64 = PAGE_WORDS as u64 * 4;

/// What the page table holds for a page that is not in the resident buffer. Must match
/// `VG_NOT_RESIDENT` in `common/virtual_geometry.wgsl`.
pub const NOT_RESIDENT: u32 = u32::MAX;

/// Slots the resident buffer starts with, before anything has asked for a page. Small: most
/// scenes have no virtual geometry at all and should not pay a megabyte for the possibility.
const MIN_SLOTS: u32 = 8;

/// Material slots a virtual model has at most (Phase 86a). A cluster whose material index is
/// past the last is drawn with the last; must match `VG_MAX_SLOTS` in
/// `common/virtual_geometry.wgsl`.
pub const MAX_VIRTUAL_MATERIALS: usize = 8;

/// Which page of which asset. The asset is an index into `PageStreamer`'s own list, which is
/// also what a cluster's page index is relative to.
pub type PageId = (u32, u32);

/// A cluster as the GPU reads it. Must match `Cluster` in `common/virtual_geometry.wgsl`.
///
/// The offsets and indices are already shifted into the shared arrays, so nothing has to look
/// an asset up to follow them.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub(crate) struct ClusterGpu {
    pub center: [f32; 3],
    pub radius: f32,
    /// The sphere the error is projected against: the whole group's, so every cluster a group
    /// produced reaches the same answer and the cut has no crack in it.
    pub lod_center: [f32; 3],
    pub lod_radius: f32,
    pub cone_axis: [f32; 3],
    pub cone_cutoff: f32,
    /// How far this cluster's geometry has drifted from the source mesh, in the model's own
    /// units, and the same for the clusters it would be replaced by one level coarser.
    pub error: f32,
    pub parent_error: f32,
    /// Into the whole page table.
    pub page: u32,
    /// Into the whole group array, or [`NO_GROUP`] at level 0.
    pub group: u32,
    /// Where the cluster's vertices and triangle words start inside its page, in words.
    pub vertex_offset: u32,
    pub triangle_offset: u32,
    pub vertex_count: u32,
    pub triangle_count: u32,
    pub level: u32,
    /// The asset's own material index, which the draw maps onto an engine material.
    pub material: u32,
    pub pad: [u32; 2],
}

/// What `ClusterGpu::group` holds for a cluster with nothing to expand to. Must match
/// `VG_NO_GROUP` in `common/virtual_geometry.wgsl`.
pub const NO_GROUP: u32 = u32::MAX;

/// The clusters one simplification replaced. Must match `ClusterGroup` in
/// `common/virtual_geometry.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub(crate) struct GroupGpu {
    /// Into the whole child array.
    pub first_child: u32,
    pub child_count: u32,
    pub error: f32,
    pub pad: u32,
}

/// A loaded virtual geometry asset: a cluster DAG whose descriptors are resident and whose
/// geometry streams.
#[derive(Debug)]
pub struct VirtualMesh {
    /// The DAG's header, kept for the traversal's CPU mirror, the proxy cut and the tools.
    header: GeometryHeader,
    /// Which asset this is in the streamer's list, which is what a page id names.
    asset: u32,
    /// Where it landed in the shared resident arrays.
    placed: InsertedAsset,
    /// Model-space bounds, for culling the whole thing at once.
    bounds: Aabb,
    /// The materials its clusters' material indices select from, from the model the DAG was
    /// built out of. A cluster whose index reaches past this uses the entity's own material.
    materials: Vec<Handle<Material>>,
    /// The material index the entity's own material stands for, whatever `materials` says:
    /// the model's first primitive's, as the vertex path's entity draws that primitive with the
    /// entity's material and the others with the model's (Phase 86a). `None` leaves every
    /// index to `materials`.
    entity_slot: Option<u32>,
    /// Slots its clusters use: one past the highest material index, at most
    /// [`MAX_VIRTUAL_MATERIALS`].
    slots: u32,
    /// The proxy mesh cooked beside the asset: a cut of the DAG as one ordinary mesh.
    ///
    /// A ray has no cluster DAG to walk — an acceleration structure is built from triangles in
    /// the geometry arena and nothing else — so a virtual model reflects as its proxy. Which is
    /// the same answer physics and the light bake get, and for the same reason.
    proxy: Option<Handle<crate::renderer::GpuMesh>>,
}

impl VirtualMesh {
    /// A loaded asset, from its header and where the resident buffers put it.
    pub(crate) fn new(
        header: GeometryHeader,
        placed: InsertedAsset,
        materials: Vec<Handle<Material>>,
        proxy: Option<Handle<crate::renderer::GpuMesh>>,
    ) -> Self {
        let slots = header
            .clusters
            .iter()
            .map(|cluster| cluster.material + 1)
            .max()
            .unwrap_or(1)
            .clamp(1, MAX_VIRTUAL_MATERIALS as u32);
        Self {
            entity_slot: None,
            slots,
            bounds: Aabb {
                min: header.bounds_min.into(),
                max: header.bounds_max.into(),
            },
            header,
            asset: placed.asset,
            placed,
            materials,
            proxy,
        }
    }

    /// The proxy mesh, for the paths that need triangles rather than clusters.
    pub fn proxy(&self) -> Option<Handle<crate::renderer::GpuMesh>> {
        self.proxy
    }

    /// Where the asset's clusters, groups and roots sit in the shared arrays.
    pub(crate) fn placed(&self) -> &InsertedAsset {
        &self.placed
    }

    pub fn bounds(&self) -> Aabb {
        self.bounds
    }

    /// Clusters the DAG holds, which is what `ackee cook` reported and what the inspector
    /// shows.
    pub fn cluster_count(&self) -> usize {
        self.header.clusters.len()
    }

    pub fn levels(&self) -> u32 {
        self.header.levels
    }

    /// Triangles the source mesh had, which is what a virtual model is instead of.
    pub fn source_triangles(&self) -> u32 {
        self.header.source_triangles
    }

    pub fn pages(&self) -> usize {
        self.header.pages.len()
    }

    pub(crate) fn header(&self) -> &GeometryHeader {
        &self.header
    }

    pub(crate) fn asset(&self) -> u32 {
        self.asset
    }

    /// The engine material a cluster of this asset is drawn with, falling back to the one the
    /// entity names for an asset whose materials did not load.
    pub fn material(&self, index: u32, entity: Handle<Material>) -> Handle<Material> {
        if self.entity_slot == Some(index) {
            return entity;
        }
        self.materials
            .get(index as usize)
            .copied()
            .unwrap_or(entity)
    }

    /// Material slots its clusters are drawn with: one past their highest material index, at
    /// most [`MAX_VIRTUAL_MATERIALS`].
    pub fn material_slots(&self) -> u32 {
        self.slots
    }

    /// Says which material index the entity's own material stands for.
    pub(crate) fn set_entity_slot(&mut self, slot: Option<u32>) {
        self.entity_slot = slot;
    }
}

/// How virtual geometry draws, from the scene's `environment`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VirtualSettings {
    /// The screen error in pixels a cluster is allowed before the traversal expands it. One
    /// pixel is as fine as the screen can show.
    pub error: f32,
    /// Whether the clusters that came out small on the screen are rasterized in compute rather
    /// than drawn. Off leaves them to the hardware pipeline as a second indirect draw, which is
    /// what makes the two comparable: the same bin, the same frame, two ways of filling it.
    ///
    /// Off by default, on the only measurement there is. In the gallery at 1080p the small bin
    /// costs 0.06 ms drawn and 0.22 ms in compute (`docs/perf.md`): a cluster there is tens of
    /// pixels across, which is small enough to bin and not small enough to pay back walking it
    /// by hand. It is expected to turn over on a scene whose clusters are a handful of pixels
    /// each, and the setting is how to find out.
    pub software_raster: bool,
    /// How the hardware raster draws its bins: through a mesh shader where the device has one,
    /// or as indirect draws through a vertex shader. Every choice draws the same picture.
    pub raster: VirtualRasterPath,
    pub streaming: StreamingSettings,
}

impl Default for VirtualSettings {
    fn default() -> Self {
        Self {
            error: 1.0,
            software_raster: false,
            raster: VirtualRasterPath::Auto,
            streaming: StreamingSettings::default(),
        }
    }
}

/// Which pipeline draws virtual geometry's clusters into the visibility buffer and the shadow
/// cascades (Phase 28g, ADR 0036).
///
/// The vertex path draws a bin as one indirect draw of a fixed 124 triangles a cluster, fetching
/// every corner of every triangle; the mesh path launches one mesh workgroup a cluster and
/// places each vertex once. Both write the same visibility buffer, so the choice is a cost and
/// never a picture, and a device without mesh shaders ([`crate::RenderCaps::mesh_shaders`])
/// takes the vertex path whatever this says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VirtualRasterPath {
    /// The mesh path where the device has mesh shaders, and the vertex path everywhere else.
    #[default]
    Auto,
    /// Indirect draws through a vertex shader, as every device can.
    Vertex,
    /// A mesh workgroup a cluster, where the device has mesh shaders.
    Mesh,
    /// The mesh path behind a task (amplification) stage that hands each batch of 64 clusters
    /// its view-model matrices. Measured rather than assumed (`docs/perf.md`); a frame that
    /// dithers a virtual model draws through the plain mesh path.
    MeshAmplified,
}

impl VirtualRasterPath {
    /// What a frame draws with on a device that has mesh shaders or not.
    pub fn resolve(self, mesh_shaders: bool) -> RasterPath {
        match (self, mesh_shaders) {
            (_, false) | (Self::Vertex, true) => RasterPath::Vertex,
            (Self::Auto | Self::Mesh, true) => RasterPath::Mesh,
            (Self::MeshAmplified, true) => RasterPath::MeshAmplified,
        }
    }
}

/// [`VirtualRasterPath`] resolved for a device: what a frame actually draws with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RasterPath {
    #[default]
    Vertex,
    Mesh,
    MeshAmplified,
}

/// How virtual geometry streams, from the scene's `environment`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StreamingSettings {
    /// Pages kept resident at most.
    pub page_budget: u32,
    /// Page reads running at once.
    pub max_pending_reads: u32,
}

impl Default for StreamingSettings {
    fn default() -> Self {
        Self {
            // 512 MiB of 128 KiB pages, which is the budget the roadmap's gallery is measured
            // against. The renderer lowers it to what the device will bind.
            page_budget: 4096,
            max_pending_reads: 8,
        }
    }
}

/// One asset's pages, as the streamer sees them.
#[derive(Debug)]
struct StreamedAsset {
    /// The pack name of the header, which the pages are named after ([`page_name`]).
    name: String,
    /// Words each page holds.
    pages: Vec<u32>,
    /// Pages that load with the asset and are never evicted.
    root_pages: u32,
}

/// A page that is in the resident buffer.
#[derive(Debug, Clone, Copy)]
struct Resident {
    slot: u32,
    /// The update that last needed it.
    used: u64,
}

/// A page written into, or taken out of, the resident buffer, as the log RTX Mega Geometry
/// reads keeps it ([`VirtualGeometryRenderer::take_page_log`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) enum PageEvent {
    Loaded(PageId, u32),
    Evicted(PageId, u32),
}

/// What one [`PageStreamer::update`] changed.
#[derive(Debug, Default)]
pub(crate) struct PageUpdate {
    /// Pages that arrived, with the slot they go in and their words.
    pub loaded: Vec<(PageId, u32, Vec<u32>)>,
    /// Pages that left, with the slot they were in.
    pub evicted: Vec<(PageId, u32)>,
}

/// Keeps the pages the GPU asked for in the resident buffer's slots.
///
/// Deliberately free of anything `wgpu`: it deals in slots and words, and the renderer does the
/// writing. That is what lets the budget, the eviction order and the "a required page is waited
/// for" rule be tested without a GPU, which is where the mistakes in a streamer live.
#[derive(Debug)]
pub(crate) struct PageStreamer {
    assets: Vec<StreamedAsset>,
    resident: BTreeMap<PageId, Resident>,
    pending: BTreeMap<PageId, Pending<Result<Vec<u32>, String>>>,
    /// Pages whose read failed. Warned about once and not retried: a missing page is a broken
    /// pack, and asking again every frame would be a log full of it.
    failed: BTreeSet<PageId>,
    /// Slots nothing is in.
    free: Vec<u32>,
    slots: u32,
    settings: StreamingSettings,
    update: u64,
    reads_started: u64,
    requested: u32,
}

impl PageStreamer {
    pub fn new(settings: StreamingSettings) -> Self {
        Self {
            assets: Vec::new(),
            resident: BTreeMap::new(),
            pending: BTreeMap::new(),
            failed: BTreeSet::new(),
            free: Vec::new(),
            slots: 0,
            settings: StreamingSettings {
                page_budget: settings.page_budget.max(1),
                max_pending_reads: settings.max_pending_reads.max(1),
            },
            update: 0,
            reads_started: 0,
            requested: 0,
        }
    }

    /// Registers an asset and returns its index, which is what a [`PageId`] names.
    pub fn add(&mut self, name: &str, header: &GeometryHeader) -> u32 {
        self.assets.push(StreamedAsset {
            name: name.to_owned(),
            pages: header.pages.clone(),
            root_pages: header.root_pages,
        });
        self.assets.len() as u32 - 1
    }

    /// Pages the resident buffer can hold, which the renderer grows towards the budget.
    pub fn slots(&self) -> u32 {
        self.slots
    }

    /// Tells the streamer the buffer has this many slots. Growing adds free ones; the buffer
    /// never shrinks, so nothing resident is ever left pointing outside it.
    pub fn set_slots(&mut self, slots: u32) {
        for slot in self.slots..slots {
            self.free.push(slot);
        }
        // Lowest slot first, so a scene loaded twice fills the buffer the same way.
        self.free.sort_unstable_by(|a, b| b.cmp(a));
        self.slots = self.slots.max(slots);
    }

    /// How many slots a budget and a device limit allow.
    pub fn slot_target(&self, wanted: u32, limit: u32) -> u32 {
        wanted.clamp(
            MIN_SLOTS,
            self.settings.page_budget.min(limit).max(MIN_SLOTS),
        )
    }

    pub fn budget(&self) -> u32 {
        self.settings.page_budget
    }

    /// Takes new settings, keeping everything that is resident.
    pub fn set_settings(&mut self, settings: StreamingSettings) {
        self.settings = StreamingSettings {
            page_budget: settings.page_budget.max(1),
            max_pending_reads: settings.max_pending_reads.max(1),
        };
    }

    /// Lowers the budget to what the device will bind as one storage buffer.
    pub fn cap_budget(&mut self, pages: u32) {
        self.settings.page_budget = self.settings.page_budget.min(pages.max(MIN_SLOTS));
    }

    pub fn resident_count(&self) -> u32 {
        self.resident.len() as u32
    }

    /// Pages the last update was asked for, whether or not they were there.
    pub fn requested_count(&self) -> u32 {
        self.requested
    }

    pub fn reads_started(&self) -> u64 {
        self.reads_started
    }

    /// Where a page is in the resident buffer, or `None`.
    pub fn slot_of(&self, page: PageId) -> Option<u32> {
        self.resident.get(&page).map(|resident| resident.slot)
    }

    /// Every resident page and its slot, in page order.
    pub fn resident_pages(&self) -> Vec<(PageId, u32)> {
        self.resident
            .iter()
            .map(|(page, resident)| (*page, resident.slot))
            .collect()
    }

    /// The pages that load with an asset and are never evicted.
    pub fn root_pages(&self, asset: u32) -> impl Iterator<Item = PageId> + use<> {
        let count = self
            .assets
            .get(asset as usize)
            .map_or(0, |asset| asset.root_pages);
        (0..count).map(move |page| (asset, page))
    }

    /// Advances streaming. `requests` are the pages the GPU wanted, nearest need first;
    /// `required` are pages this update must not return without.
    pub fn update(&mut self, requests: &[PageId], required: &[PageId]) -> PageUpdate {
        self.update += 1;
        self.requested = requests.len() as u32;
        let mut changed = PageUpdate::default();
        self.finish_reads(&mut changed);

        // Everything wanted this update, requests first and in order, so the reads that start
        // are the ones the GPU asked for first.
        let mut wanted: Vec<PageId> = Vec::with_capacity(required.len() + requests.len());
        for page in required.iter().chain(requests) {
            if self.exists(*page) && !wanted.contains(page) {
                wanted.push(*page);
            }
        }
        for page in &wanted {
            if let Some(resident) = self.resident.get_mut(page) {
                resident.used = self.update;
            }
        }
        // Root pages are needed for as long as their asset is loaded, whether or not a frame
        // asked: they are what stands in for a cluster whose page has not arrived.
        for asset in 0..self.assets.len() as u32 {
            for page in self.root_pages(asset) {
                if let Some(resident) = self.resident.get_mut(&page) {
                    resident.used = self.update;
                }
            }
        }

        for page in required {
            if !self.exists(*page) || self.resident.contains_key(page) || self.failed.contains(page)
            {
                continue;
            }
            let result = match self.pending.remove(page) {
                Some(pending) => wait(pending),
                None => {
                    self.reads_started += 1;
                    self.read_blocking(*page)
                }
            };
            self.take(*page, result, &mut changed);
        }

        let in_use: BTreeSet<PageId> = wanted
            .iter()
            .copied()
            .chain((0..self.assets.len() as u32).flat_map(|asset| self.root_pages(asset)))
            .collect();
        for page in &wanted {
            if self.pending.len() >= self.settings.max_pending_reads as usize {
                break;
            }
            if self.resident.contains_key(page)
                || self.pending.contains_key(page)
                || self.failed.contains(page)
            {
                continue;
            }
            // Room now, or room once something out of use is evicted. A frame that wants more
            // pages than the budget holds draws the coarser clusters it already has, which is
            // exactly what the budget is for.
            let room = self.resident.len() + self.pending.len()
                < self.settings.page_budget as usize
                && (!self.free.is_empty() || self.resident.keys().any(|at| !in_use.contains(at)));
            if !room {
                break;
            }
            let (asset, index) = *page;
            let name = ackee_geometry::page_name(&self.assets[asset as usize].name, index);
            let words = self.assets[asset as usize].pages[index as usize] as usize;
            self.reads_started += 1;
            self.pending.insert(
                *page,
                ackee_vfs::spawn_blocking(move || read_page(&name, words)),
            );
        }
        self.evict(&in_use, &mut changed);
        changed
    }

    /// Blocks until every read in progress finishes, for tools, tests and loading screens.
    pub fn finish_pending(&mut self) -> PageUpdate {
        let mut changed = PageUpdate::default();
        let pages: Vec<PageId> = self.pending.keys().copied().collect();
        for page in pages {
            if let Some(pending) = self.pending.remove(&page) {
                let result = wait(pending);
                self.take(page, result, &mut changed);
            }
        }
        changed
    }

    /// Whether the asset and page exist at all, so a request the GPU garbled cannot start a
    /// read for a page nothing has.
    fn exists(&self, (asset, page): PageId) -> bool {
        self.assets
            .get(asset as usize)
            .is_some_and(|asset| (page as usize) < asset.pages.len())
    }

    fn read_blocking(&self, (asset, page): PageId) -> Result<Vec<u32>, String> {
        let asset = &self.assets[asset as usize];
        let name = ackee_geometry::page_name(&asset.name, page);
        read_page(&name, asset.pages[page as usize] as usize)
    }

    fn finish_reads(&mut self, changed: &mut PageUpdate) {
        let mut done: Vec<(PageId, Result<Vec<u32>, String>)> = Vec::new();
        for (page, pending) in &mut self.pending {
            if let Some(result) = pending.try_take() {
                done.push((*page, result));
            }
        }
        for (page, result) in done {
            self.pending.remove(&page);
            self.take(page, result, changed);
        }
    }

    /// Takes a finished read, finding it a slot — evicting the least recently needed page when
    /// there is none free.
    fn take(&mut self, page: PageId, result: Result<Vec<u32>, String>, changed: &mut PageUpdate) {
        let words = match result {
            Ok(words) => words,
            Err(error) => {
                ackee_core::log::warn!(%error, asset = page.0, page = page.1, "cannot stream a cluster page");
                self.failed.insert(page);
                return;
            }
        };
        let slot = match self.free.pop() {
            Some(slot) => slot,
            None => match self.evict_one(&BTreeSet::new(), changed) {
                Some(slot) => slot,
                // Nowhere to put it: the page is dropped and the request comes again. The
                // budget is what makes this reachable, and drawing a coarser cluster is the
                // right answer to it.
                None => return,
            },
        };
        self.resident.insert(
            page,
            Resident {
                slot,
                used: self.update,
            },
        );
        changed.loaded.push((page, slot, words));
    }

    /// Evicts pages out of use, least recently needed first, until the budget holds.
    fn evict(&mut self, in_use: &BTreeSet<PageId>, changed: &mut PageUpdate) {
        while self.resident.len() > self.settings.page_budget as usize {
            if self.evict_one(in_use, changed).is_none() {
                break;
            }
        }
    }

    /// Evicts the least recently needed page that is not in use, and returns its slot.
    fn evict_one(&mut self, in_use: &BTreeSet<PageId>, changed: &mut PageUpdate) -> Option<u32> {
        let roots: BTreeSet<PageId> = (0..self.assets.len() as u32)
            .flat_map(|asset| self.root_pages(asset))
            .collect();
        // Ties by page id, so eviction is the same however the map was filled.
        let page = self
            .resident
            .iter()
            .filter(|(page, _)| !in_use.contains(page) && !roots.contains(page))
            .min_by_key(|(page, resident)| (resident.used, **page))
            .map(|(page, _)| *page)?;
        let resident = self.resident.remove(&page).expect("just found");
        changed.evicted.push((page, resident.slot));
        Some(resident.slot)
    }
}

/// The buffers a traversal and a draw bind.
#[derive(Debug, Clone, Copy)]
pub(crate) struct VirtualBuffers<'a> {
    pub pages: &'a wgpu::Buffer,
    pub page_table: &'a wgpu::Buffer,
    pub clusters: &'a wgpu::Buffer,
    pub groups: &'a wgpu::Buffer,
    pub children: &'a wgpu::Buffer,
}

/// Where an asset landed in the resident arrays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InsertedAsset {
    pub asset: u32,
    pub cluster_offset: u32,
    pub group_offset: u32,
    /// Groups the asset has, which is how many claim words an instance of it needs.
    pub group_count: u32,
    /// Its first entry in the page table.
    pub page_offset: u32,
    /// Its roots, in the child array.
    pub root_offset: u32,
    pub root_count: u32,
}

/// How far the resident arrays reach, which is where the next asset's descriptors go.
///
/// Placing an asset is arithmetic on its header: every array is appended to and nothing is
/// reclaimed ([`VirtualGeometryRenderer::insert`]). So the assets half keeps one of these and
/// hands an upload its placement at once, and the frame half's streamer, told of the upload
/// by message, puts the asset exactly there (Phase 23, step 3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct VirtualPlacer {
    assets: u32,
    pages: u32,
    clusters: u32,
    groups: u32,
    children: u32,
}

impl VirtualPlacer {
    /// Where an asset with this header goes: the arrays' ends, which then move past it.
    pub fn place(&mut self, header: &GeometryHeader) -> InsertedAsset {
        let placed = InsertedAsset {
            asset: self.assets,
            cluster_offset: self.clusters,
            group_offset: self.groups,
            group_count: header.groups.len() as u32,
            page_offset: self.pages,
            // The roots ride behind the groups' children in the one array.
            root_offset: self.children + header.group_children.len() as u32,
            root_count: header.roots.len() as u32,
        };
        self.assets += 1;
        self.pages += header.pages.len() as u32;
        self.clusters += header.clusters.len() as u32;
        self.groups += header.groups.len() as u32;
        self.children += (header.group_children.len() + header.roots.len()) as u32;
        placed
    }
}

/// Reads one page through the VFS and checks it is the length the header said.
fn read_page(name: &str, words: usize) -> Result<Vec<u32>, String> {
    let bytes = ackee_vfs::read(name).map_err(|e| format!("cannot read `{name}`: {e}"))?;
    ackee_geometry::decode_page(&bytes, words)
}

/// Waits for a read. On wasm32 reads finish on the calling thread, so they are already done.
fn wait(pending: Pending<Result<Vec<u32>, String>>) -> Result<Vec<u32>, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        pending.wait()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let mut pending = pending;
        pending
            .try_take()
            .unwrap_or_else(|| Err("a page read did not finish".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_geometry::{Mesh, Part, Vertex};

    /// A DAG of enough pages to stream, written into a directory the VFS reads from disk.
    fn asset(dir: &std::path::Path, name: &str) -> GeometryHeader {
        let mut mesh = Mesh::default();
        let n = 96;
        for z in 0..=n {
            for x in 0..=n {
                mesh.vertices.push(Vertex {
                    position: [x as f32, ((x * z) % 7) as f32 * 0.1, z as f32],
                    normal: [0.0, 1.0, 0.0],
                    uv: [0.0, 0.0],
                    tangent: [1.0, 0.0, 0.0, 1.0],
                    uv1: [0.0, 0.0],
                });
            }
        }
        let row = (n + 1) as u32;
        for z in 0..n as u32 {
            for x in 0..n as u32 {
                let a = z * row + x;
                mesh.indices
                    .extend_from_slice(&[a, a + row, a + row + 1, a, a + row + 1, a + 1]);
            }
        }
        let dag = ackee_geometry::build(&[Part { mesh, material: 0 }]).expect("a DAG");
        let header = dag.pages.iter().map(|p| p.words.len()).sum::<usize>();
        assert!(
            dag.pages.len() > 4,
            "{} pages, {header} words",
            dag.pages.len()
        );
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), ackee_geometry::encode(&dag)).unwrap();
        for (index, page) in dag.pages.iter().enumerate() {
            std::fs::write(
                dir.join(ackee_geometry::page_name(name, index as u32)),
                ackee_geometry::encode_page(page),
            )
            .unwrap();
        }
        ackee_geometry::decode(&ackee_geometry::encode(&dag)).expect("a header")
    }

    /// A fresh directory under `target/ackee-test-scratch`, which the VFS reads from disk.
    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/ackee-test-scratch/virtual_geometry")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// A streamer that has read every page it was asked for, with the pages on disk.
    fn streamer(
        dir: &std::path::Path,
        header: &GeometryHeader,
        settings: StreamingSettings,
    ) -> PageStreamer {
        let mut streamer = PageStreamer::new(settings);
        let name = dir.join("statue.ackgeo");
        let asset = streamer.add(&name.to_string_lossy(), header);
        assert_eq!(asset, 0);
        streamer.set_slots(streamer.slot_target(header.pages.len() as u32, 4096));
        streamer
    }

    /// Root pages come in with the asset and stay: they are what a cluster whose page has not
    /// arrived is drawn as, so a frame is never short of something to draw.
    #[test]
    fn root_pages_load_at_once_and_are_never_evicted() {
        let dir = scratch("roots");
        let header = asset(&dir, "statue.ackgeo");
        let mut streamer = streamer(
            &dir,
            &header,
            StreamingSettings {
                page_budget: 3,
                max_pending_reads: 4,
            },
        );
        let roots: Vec<PageId> = streamer.root_pages(0).collect();
        assert!(!roots.is_empty());
        let changed = streamer.update(&[], &roots);
        assert_eq!(changed.loaded.len(), roots.len(), "the roots did not load");
        for page in &roots {
            assert!(streamer.slot_of(*page).is_some());
        }
        // Ask for far more than the budget, again and again; the roots stay.
        let everything: Vec<PageId> = (0..header.pages.len() as u32).map(|p| (0, p)).collect();
        for _ in 0..20 {
            streamer.update(&everything, &[]);
            streamer.finish_pending();
        }
        for page in &roots {
            assert!(
                streamer.slot_of(*page).is_some(),
                "root page {page:?} was evicted"
            );
        }
        assert!(streamer.resident_count() <= 3, "the budget was exceeded");
    }

    /// The budget is a hard ceiling, and what goes when it is full is the page nothing has
    /// wanted for longest.
    #[test]
    fn the_budget_holds_and_eviction_is_least_recently_needed() {
        let dir = scratch("budget");
        let header = asset(&dir, "statue.ackgeo");
        let pages = header.pages.len() as u32;
        let mut streamer = streamer(
            &dir,
            &header,
            StreamingSettings {
                page_budget: 4,
                max_pending_reads: 8,
            },
        );
        // Fill up on the last pages, which are the finest and the ones a root never is.
        let late: Vec<PageId> = (pages - 3..pages).map(|p| (0, p)).collect();
        for _ in 0..4 {
            streamer.update(&late, &late);
        }
        for page in &late {
            assert!(
                streamer.slot_of(*page).is_some(),
                "{page:?} is not resident"
            );
        }
        assert!(streamer.resident_count() <= 4);

        // Now want different ones. The pages nobody asked for this time are the ones that go.
        let other: Vec<PageId> = (pages / 2..pages / 2 + 3).map(|p| (0, p)).collect();
        for _ in 0..6 {
            streamer.update(&other, &other);
        }
        assert!(streamer.resident_count() <= 4, "the budget was exceeded");
        for page in &other {
            assert!(streamer.slot_of(*page).is_some(), "{page:?} did not arrive");
        }
        assert!(
            late.iter().any(|page| streamer.slot_of(*page).is_none()),
            "nothing was evicted to make room"
        );
        // Every resident page has a slot of its own, which is the one thing a slot reuse bug
        // would break and the hardest to see on screen.
        let mut slots: Vec<u32> = (0..pages)
            .filter_map(|page| streamer.slot_of((0, page)))
            .collect();
        let used = slots.len();
        slots.sort_unstable();
        slots.dedup();
        assert_eq!(slots.len(), used, "two pages share a slot");
        assert!(slots.iter().all(|&slot| slot < streamer.slots()));
    }

    /// A page that is not there is warned about once, not asked for every frame.
    #[test]
    fn a_missing_page_is_not_retried() {
        let dir = scratch("missing");
        let header = asset(&dir, "statue.ackgeo");
        let pages = header.pages.len() as u32;
        std::fs::remove_file(dir.join(ackee_geometry::page_name(
            &dir.join("statue.ackgeo").to_string_lossy(),
            pages - 1,
        )))
        .unwrap();
        let mut streamer = streamer(&dir, &header, StreamingSettings::default());
        let missing = vec![(0u32, pages - 1)];
        streamer.update(&missing, &missing);
        let after_first = streamer.reads_started();
        for _ in 0..5 {
            streamer.update(&missing, &missing);
        }
        assert_eq!(
            streamer.reads_started(),
            after_first,
            "the missing page was read again"
        );
        assert!(streamer.slot_of((0, pages - 1)).is_none());
    }

    /// A request for an asset or a page that does not exist starts no read at all: the requests
    /// come from a GPU buffer, and a buffer is not a promise.
    #[test]
    fn nonsense_requests_are_ignored() {
        let dir = scratch("nonsense");
        let header = asset(&dir, "statue.ackgeo");
        let mut streamer = streamer(&dir, &header, StreamingSettings::default());
        let nonsense = [(0, header.pages.len() as u32), (7, 0), (u32::MAX, u32::MAX)];
        streamer.update(&nonsense, &nonsense);
        assert_eq!(streamer.reads_started(), 0);
        assert_eq!(streamer.resident_count(), 0);
    }

    /// The budget cannot promise more than the device will bind as one storage buffer, and the
    /// renderer has to be able to say so.
    #[test]
    fn the_budget_is_capped_by_what_the_device_binds() {
        let mut streamer = PageStreamer::new(StreamingSettings {
            page_budget: 4096,
            max_pending_reads: 4,
        });
        assert_eq!(streamer.budget(), 4096);
        streamer.cap_budget(1024);
        assert_eq!(streamer.budget(), 1024);
        streamer.cap_budget(4096);
        assert_eq!(streamer.budget(), 1024, "a cap never raises the budget");
        // A device that would bind almost nothing still gets the floor, so a scene with
        // virtual geometry draws something rather than nothing.
        streamer.cap_budget(0);
        assert_eq!(streamer.budget(), MIN_SLOTS);
        assert_eq!(streamer.slot_target(1, 4096), MIN_SLOTS);
        assert_eq!(streamer.slot_target(10_000, 4096), MIN_SLOTS);
    }

    #[test]
    fn the_gpu_structs_are_the_size_the_shaders_read() {
        assert_eq!(size_of::<ClusterGpu>(), 96);
        assert_eq!(size_of::<GroupGpu>(), 16);
        assert_eq!(size_of::<ClusterGpu>() % 16, 0, "a storage array's stride");
        assert_eq!(PAGE_BYTES, 128 * 1024);
    }
}

/// The resident side of virtual geometry: the buffers a traversal reads, and the streamer that
/// keeps them filled.
///
/// Only built where the device drives itself ([`crate::RenderCaps::gpu_driven`]). A Downlevel
/// GPU draws a virtual model's coarsest resident cut through the vertex path instead, which
/// needs none of this.
#[derive(Debug)]
pub(crate) struct VirtualGeometryRenderer {
    /// Resident pages, [`PAGE_WORDS`] words per slot.
    pages: wgpu::Buffer,
    /// One entry per page of every asset: the slot it is in, or [`NOT_RESIDENT`].
    page_table: wgpu::Buffer,
    page_table_len: u32,
    clusters: wgpu::Buffer,
    cluster_capacity: u32,
    cluster_count: u32,
    groups: wgpu::Buffer,
    group_capacity: u32,
    group_count: u32,
    children: wgpu::Buffer,
    child_capacity: u32,
    child_count: u32,
    streamer: PageStreamer,
    /// Where each asset's block of the page table starts.
    asset_pages: Vec<u32>,
    /// Pages the device will bind as one storage buffer.
    device_pages: u32,
    /// Bumped whenever a buffer is reallocated: every bind group made against the old one is
    /// stale.
    generation: u64,
    /// Whether the page buffer is made with `BLAS_INPUT`, which gives it the device address
    /// RTX Mega Geometry's CLAS builds read pages through ([`Self::enable_cluster_input`]).
    cluster_input: bool,
    /// The pages written in and taken out since the log was last taken, where RTX Mega
    /// Geometry keeps one; `None` everywhere else, so nothing is kept for nobody.
    page_log: Option<Vec<PageEvent>>,
}

impl VirtualGeometryRenderer {
    pub fn new(device: &wgpu::Device, settings: StreamingSettings) -> Self {
        let mut streamer = PageStreamer::new(settings);
        // A 512 MiB budget is a wish on a device that binds 128 MiB as one storage buffer, and
        // wgpu refuses a binding past its limit rather than splitting it. The budget is lowered
        // here instead of failing later, and `budget` reports what it came to, so the profiler
        // and `docs/perf.md` say what is true of the machine they ran on.
        // The WebGPU-class binding, whatever larger one the device was given for the geometry
        // arena (ADR 0065): the pool, and so what streams, stays what it was.
        let binding = device
            .limits()
            .max_storage_buffer_binding_size
            .min(crate::renderer::CLASSIC_STORAGE_BINDING);
        let device_pages = (binding / PAGE_BYTES) as u32;
        streamer.cap_budget(device_pages);
        let slots = streamer.slot_target(MIN_SLOTS, device_pages);
        streamer.set_slots(slots);
        Self {
            pages: storage(device, "ackee cluster pages", PAGE_BYTES * u64::from(slots)),
            page_table: storage(device, "ackee cluster page table", 4),
            page_table_len: 0,
            clusters: storage(
                device,
                "ackee clusters",
                size_of::<ClusterGpu>() as u64 * 64,
            ),
            cluster_capacity: 64,
            cluster_count: 0,
            groups: storage(
                device,
                "ackee cluster groups",
                size_of::<GroupGpu>() as u64 * 64,
            ),
            group_capacity: 64,
            group_count: 0,
            children: storage(device, "ackee cluster children", 256),
            child_capacity: 64,
            child_count: 0,
            streamer,
            asset_pages: Vec::new(),
            device_pages,
            generation: 0,
            cluster_input: false,
            page_log: None,
        }
    }

    /// Makes the page buffer an acceleration-structure build input (`BLAS_INPUT`, which is
    /// what gives it a device address), keeping what it holds, and starts the page log RTX Mega
    /// Geometry builds its CLAS from. Its layout does not change.
    pub fn enable_cluster_input(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.cluster_input {
            return;
        }
        self.cluster_input = true;
        self.page_log = Some(Vec::new());
        let slots = self.streamer.slots();
        let input = page_storage(device, PAGE_BYTES * u64::from(slots), true);
        copy(device, queue, &self.pages, &input);
        self.pages = input;
        self.generation += 1;
    }

    /// The pages written in and taken out since the last call, in the order they were.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn take_page_log(&mut self) -> Vec<PageEvent> {
        self.page_log
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// Every resident page and its slot.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn resident_pages(&self) -> Vec<(PageId, u32)> {
        self.streamer.resident_pages()
    }

    /// Takes new streaming settings, lowered again to what the device will bind. The buffer
    /// is never shrunk: pages already resident stay where they are, and a lowered budget takes
    /// effect as pages are evicted.
    pub fn set_streaming(&mut self, settings: StreamingSettings) {
        self.streamer.set_settings(settings);
        self.streamer.cap_budget(self.device_pages);
    }

    /// Pages the budget came to once the device's binding limit was taken into account.
    pub fn budget(&self) -> u32 {
        self.streamer.budget()
    }

    pub fn resident(&self) -> u32 {
        self.streamer.resident_count()
    }

    pub fn requested(&self) -> u32 {
        self.streamer.requested_count()
    }

    /// Page reads started since the renderer was made. A count that stops climbing is
    /// streaming that has caught up.
    pub fn reads_started(&self) -> u64 {
        self.streamer.reads_started()
    }

    /// Blocks until every page read in progress finishes, and writes them in.
    pub fn finish_streaming(&mut self, queue: &wgpu::Queue) {
        let changed = self.streamer.finish_pending();
        self.apply(queue, &changed);
    }

    /// Takes a DAG's header into the resident buffers and returns which asset it became.
    ///
    /// The clusters, groups and children are appended with their indices shifted into the
    /// shared arrays, so a shader follows them without knowing which asset it is in. Space is
    /// never reclaimed: an asset replaced by a hot reload appends again and the old descriptors
    /// are left behind, which costs a few megabytes on a reload and keeps every index a shader
    /// holds valid for as long as the frame it was written for.
    pub fn insert(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        name: &str,
        header: &GeometryHeader,
    ) -> InsertedAsset {
        let asset = self.streamer.add(name, header);
        let first_page = self.page_table_len;
        self.asset_pages.push(first_page);
        let cluster_offset = self.cluster_count;
        let group_offset = self.group_count;
        let child_offset = self.child_count;

        let clusters: Vec<ClusterGpu> = header
            .clusters
            .iter()
            .map(|cluster| ClusterGpu {
                center: cluster.center,
                radius: cluster.radius,
                lod_center: cluster.lod_center,
                lod_radius: cluster.lod_radius,
                cone_axis: cluster.cone_axis,
                cone_cutoff: cluster.cone_cutoff,
                error: cluster.error,
                parent_error: cluster.parent_error,
                page: first_page + cluster.page,
                group: if cluster.group == ackee_geometry::dag::NO_GROUP {
                    NO_GROUP
                } else {
                    group_offset + cluster.group
                },
                vertex_offset: cluster.vertex_offset,
                triangle_offset: cluster.triangle_offset,
                vertex_count: cluster.vertex_count,
                triangle_count: cluster.triangle_count,
                level: cluster.level,
                material: cluster.material,
                pad: [0; 2],
            })
            .collect();
        let groups: Vec<GroupGpu> = header
            .groups
            .iter()
            .map(|group| GroupGpu {
                first_child: child_offset + group.first_child,
                child_count: group.child_count,
                error: group.error,
                pad: 0,
            })
            .collect();
        // The groups' children, and then the asset's roots, in the same array: the traversal
        // is only promised eight storage buffers and needs every one of them, so the roots
        // ride along behind the children rather than taking a binding of their own.
        let children: Vec<u32> = header
            .group_children
            .iter()
            .chain(&header.roots)
            .map(|&child| cluster_offset + child)
            .collect();
        let root_offset = child_offset + header.group_children.len() as u32;

        self.reserve(device, queue, clusters.len(), groups.len(), children.len());
        // A fresh page table block, with every page not resident yet.
        let table = vec![NOT_RESIDENT; header.pages.len()];
        self.page_table_len += header.pages.len() as u32;
        self.grow_page_table(device, queue);
        write(queue, &self.page_table, first_page, &table);
        write(queue, &self.clusters, cluster_offset, &clusters);
        write(queue, &self.groups, group_offset, &groups);
        write(queue, &self.children, child_offset, &children);
        self.cluster_count += clusters.len() as u32;
        self.group_count += groups.len() as u32;
        self.child_count += children.len() as u32;

        // The roots load now, not eventually: a frame must always have something to draw for
        // every cluster, and a replay must not depend on how fast a disk answered.
        let roots: Vec<PageId> = self.streamer.root_pages(asset).collect();
        let changed = self.streamer.update(&[], &roots);
        self.apply(queue, &changed);

        InsertedAsset {
            asset,
            cluster_offset,
            group_offset,
            group_count: groups.len() as u32,
            page_offset: first_page,
            root_offset,
            root_count: header.roots.len() as u32,
        }
    }

    /// The buffers a traversal and a draw bind.
    pub fn buffers(&self) -> VirtualBuffers<'_> {
        VirtualBuffers {
            pages: &self.pages,
            page_table: &self.page_table,
            clusters: &self.clusters,
            groups: &self.groups,
            children: &self.children,
        }
    }

    /// Bumped when a buffer moves; bind groups older than this are stale.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Whether a page of an asset is in the resident buffer, which is what a traversal asks
    /// before it expands into a cluster.
    pub fn resident_page(&self, asset: u32, page: u32) -> bool {
        self.streamer.slot_of((asset, page)).is_some()
    }

    /// Advances streaming and writes what arrived into the resident buffer.
    ///
    /// `requests` are what the traversal wanted and could not have, read back from the GPU a
    /// frame or two ago ([`crate::virtual_cull`]).
    pub fn stream(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, requests: &[PageId]) {
        // Room for what is wanted, up to the budget and what the device will bind.
        let slots = self.streamer.slot_target(
            (self.streamer.resident_count() + requests.len() as u32).next_power_of_two(),
            self.device_pages,
        );
        if slots > self.streamer.slots() {
            self.grow_pages(device, queue, slots);
        }
        let changed = self.streamer.update(requests, &[]);
        self.apply(queue, &changed);
    }

    /// Writes an update's pages into their slots and the page table.
    fn apply(&mut self, queue: &wgpu::Queue, changed: &PageUpdate) {
        for &(page, _) in &changed.evicted {
            self.write_table(queue, page, NOT_RESIDENT);
        }
        for (page, slot, words) in &changed.loaded {
            queue.write_buffer(
                &self.pages,
                u64::from(*slot) * PAGE_BYTES,
                bytemuck::cast_slice(words),
            );
            self.write_table(queue, *page, *slot);
        }
        if let Some(log) = self.page_log.as_mut() {
            log.extend(
                changed
                    .evicted
                    .iter()
                    .map(|&(page, slot)| PageEvent::Evicted(page, slot)),
            );
            log.extend(
                changed
                    .loaded
                    .iter()
                    .map(|(page, slot, _)| PageEvent::Loaded(*page, *slot)),
            );
        }
    }

    fn write_table(&self, queue: &wgpu::Queue, (asset, page): PageId, slot: u32) {
        let at = self.asset_pages[asset as usize] + page;
        queue.write_buffer(&self.page_table, u64::from(at) * 4, &slot.to_le_bytes());
    }

    /// Grows the resident page buffer, keeping the slots that are filled.
    fn grow_pages(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, slots: u32) {
        let bigger = page_storage(device, PAGE_BYTES * u64::from(slots), self.cluster_input);
        copy(device, queue, &self.pages, &bigger);
        self.pages = bigger;
        self.streamer.set_slots(slots);
        self.generation += 1;
    }

    fn grow_page_table(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let wanted = u64::from(self.page_table_len.max(1)) * 4;
        if wanted <= self.page_table.size() {
            return;
        }
        let bigger = storage(
            device,
            "ackee cluster page table",
            wanted.next_power_of_two(),
        );
        copy(device, queue, &self.page_table, &bigger);
        self.page_table = bigger;
        self.generation += 1;
    }

    /// Makes room for an asset's descriptors, growing the arrays that are too small.
    fn reserve(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        clusters: usize,
        groups: usize,
        children: usize,
    ) {
        let mut moved = grow(
            device,
            queue,
            &mut self.clusters,
            &mut self.cluster_capacity,
            self.cluster_count,
            clusters,
            size_of::<ClusterGpu>() as u64,
            "ackee clusters",
        );
        moved |= grow(
            device,
            queue,
            &mut self.groups,
            &mut self.group_capacity,
            self.group_count,
            groups,
            size_of::<GroupGpu>() as u64,
            "ackee cluster groups",
        );
        moved |= grow(
            device,
            queue,
            &mut self.children,
            &mut self.child_capacity,
            self.child_count,
            children,
            4,
            "ackee cluster children",
        );
        if moved {
            self.generation += 1;
        }
    }
}

/// Reallocates one of the descriptor arrays when what is being added does not fit, keeping
/// what is there. Returns whether the buffer moved.
#[allow(clippy::too_many_arguments)]
fn grow(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    buffer: &mut wgpu::Buffer,
    capacity: &mut u32,
    used: u32,
    added: usize,
    stride: u64,
    label: &'static str,
) -> bool {
    let wanted = used + added as u32;
    if wanted <= *capacity {
        return false;
    }
    let bigger_capacity = wanted.next_power_of_two();
    let bigger = storage(device, label, stride * u64::from(bigger_capacity));
    copy(device, queue, buffer, &bigger);
    *buffer = bigger;
    *capacity = bigger_capacity;
    true
}

/// The resident page buffer: storage, plus `BLAS_INPUT` where RTX Mega Geometry builds CLAS
/// from it.
fn page_storage(device: &wgpu::Device, size: u64, cluster_input: bool) -> wgpu::Buffer {
    let mut usage =
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC;
    if cluster_input {
        usage |= wgpu::BufferUsages::BLAS_INPUT;
    }
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee cluster pages"),
        size: size.max(4),
        usage,
        mapped_at_creation: false,
    })
}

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

/// Copies a buffer's contents into a larger one, on its own submission: the growth happens
/// between frames, and nothing is recorded against either buffer yet.
fn copy(device: &wgpu::Device, queue: &wgpu::Queue, from: &wgpu::Buffer, into: &wgpu::Buffer) {
    let kept = from.size().min(into.size());
    if kept == 0 {
        return;
    }
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("ackee virtual geometry growth"),
    });
    encoder.copy_buffer_to_buffer(from, 0, into, 0, kept);
    queue.submit([encoder.finish()]);
}

fn write<T: Pod>(queue: &wgpu::Queue, buffer: &wgpu::Buffer, offset: u32, values: &[T]) {
    if !values.is_empty() {
        queue.write_buffer(
            buffer,
            u64::from(offset) * size_of::<T>() as u64,
            bytemuck::cast_slice(values),
        );
    }
}
