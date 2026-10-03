//! RTX Mega Geometry: acceleration structures built from virtual geometry's clusters (Phase 23,
//! [ADR 0063](../../../docs/adr/0063-rtx-mega-geometry.md)).
//!
//! The ray scene ([ADR 0033](../../../docs/adr/0033-ray-scene.md)) builds one BLAS per mesh from
//! its triangles, and a virtual mesh's from the proxy cooked beside it, so a ray hits a
//! centimetre-accurate stand-in for what the raster draws. NVIDIA's cluster acceleration
//! structures (`VK_NV_cluster_acceleration_structure`) build a small acceleration structure per
//! cluster — a **CLAS** — and a BLAS out of references to them, which is exactly the shape of
//! Phase 18's data: a cluster of at most 64 vertices and 124 triangles, its vertices and its
//! packed one-byte indices already sitting in a page. `VK_NV_partitioned_acceleration_structure`
//! adds a TLAS whose instances live in partitions that rebuild on their own.
//!
//! What is here:
//!
//! - **Detection** ([`probe`]): whether the adapter offers both extensions and their features,
//!   and their limits, read from raw Vulkan under wgpu-hal.
//! - **Device creation** ([`allow_mega_geometry`] or `ACKEE_MEGA_GEOMETRY=on`): the renderer's
//!   own device, with the extensions and their features enabled where the driver has them.
//!   Asked for, never assumed, as DLSS is ([`crate::allow_dlss`]): a renderer that did not ask
//!   is created exactly as before, and one that asked on a machine without the extensions gets
//!   the plain device. NGX's device extensions are carried along when DLSS was asked for too.
//! - **A prototype trace** ([`trace_clusters`], [`trace_triangles`]): CLAS built straight from a
//!   [`VirtualGeometry`]'s pages (uploaded the way the streamer keeps them, with no reformatting),
//!   a cluster BLAS over them, a TLAS or partitioned TLAS on top, and a compute ray query against
//!   it — with GPU timestamps and byte counts, so it can be set against a triangle BLAS of the
//!   same mesh and of its proxy. [`reference_trace`] is the CPU answer on the full-resolution
//!   clusters that the hits are checked against.
//!
//! - **The ray scene's clusters** (`ClusterRays`, in the frame half): a CLAS for every
//!   cluster of every resident page, sized first and built into a pool as its page lands; a
//!   cluster BLAS per virtual model from a ray cut of the pages that are there; and the ray
//!   scene's TLAS built with raw Vulkan in an encoder of its own, naming ordinary BLAS and
//!   cluster BLAS alike. `common/ray_scene.wgsl` finds a cluster hit's vertices in the page
//!   they came from. Built where the device has the extension ([`crate::RenderCaps::mega_geometry`])
//!   and switched by [`crate::Renderer::set_mega_geometry`].
//!
//! Vulkan only, and compiled for Windows only for now (where `ash` is already in the build for
//! DLSS); everywhere else every function here answers "not available" and `ClusterRays`
//! cannot be made.

use std::sync::atomic::{AtomicBool, Ordering};

use ackee_geometry::{Mesh, VirtualGeometry};
use bytemuck::{Pod, Zeroable};

static ALLOWED: AtomicBool = AtomicBool::new(false);

/// Lets renderers created from now on enable RTX Mega Geometry's Vulkan extensions where the
/// driver has them (`true`), or makes them as if it had not (`false`, the default). Read when a
/// renderer's device is created. `ACKEE_MEGA_GEOMETRY=on` asks for any process and
/// `ACKEE_MEGA_GEOMETRY=off` refuses whatever was asked.
///
/// Off by default because the device is made differently when it is on (through wgpu-hal's
/// creation callback rather than `request_device`), and a renderer that did not ask — a test,
/// a screenshot, a parity run — must be made the same way on every machine.
pub fn allow_mega_geometry(allowed: bool) {
    ALLOWED.store(allowed, Ordering::Relaxed);
}

/// Whether a renderer created now should ask for the extensions.
pub(crate) fn asked_for() -> bool {
    match std::env::var("ACKEE_MEGA_GEOMETRY")
        .map(|value| value.to_ascii_lowercase())
        .as_deref()
    {
        Ok("off" | "0" | "false") => false,
        Ok("on" | "1" | "true") => true,
        _ => ALLOWED.load(Ordering::Relaxed),
    }
}

/// `VK_NV_cluster_acceleration_structure`'s limits
/// (`VkPhysicalDeviceClusterAccelerationStructurePropertiesNV`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClusterProperties {
    pub max_vertices_per_cluster: u32,
    pub max_triangles_per_cluster: u32,
    pub cluster_scratch_byte_alignment: u32,
    pub cluster_byte_alignment: u32,
    pub cluster_template_byte_alignment: u32,
    pub cluster_bottom_level_byte_alignment: u32,
    pub cluster_template_bounds_byte_alignment: u32,
    pub max_cluster_geometry_index: u32,
}

/// What an adapter offers of RTX Mega Geometry.
#[derive(Debug, Clone, Default)]
pub struct Support {
    /// The adapter's name, backend and driver as wgpu reports them.
    pub adapter: String,
    pub backend: String,
    pub driver: String,
    /// The Vulkan API version the physical device reports.
    pub api_version: String,
    /// `VK_NV_cluster_acceleration_structure`: offered (with its spec version), and whether the
    /// `clusterAccelerationStructure` feature is on.
    pub cluster_extension: Option<u32>,
    pub cluster_feature: bool,
    pub cluster: ClusterProperties,
    /// `VK_NV_partitioned_acceleration_structure`: offered (with its spec version), whether the
    /// `partitionedAccelerationStructure` feature is on, and `maxPartitionCount`.
    pub partitioned_extension: Option<u32>,
    pub partitioned_feature: bool,
    pub max_partition_count: u32,
    /// Why nothing could be read, where nothing could (not Vulkan, not Windows).
    pub reason: Option<String>,
}

impl Support {
    /// Whether cluster acceleration structures can be enabled on this adapter.
    pub fn clusters(&self) -> bool {
        self.cluster_extension.is_some() && self.cluster_feature
    }

    /// Whether partitioned TLAS can be enabled on this adapter.
    pub fn partitioned(&self) -> bool {
        self.partitioned_extension.is_some() && self.partitioned_feature
    }
}

/// What a device was created with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Enabled {
    pub clusters: bool,
    pub partitioned: bool,
}

/// What `adapter` offers. Reads the physical device through wgpu-hal; creates nothing.
pub fn probe(adapter: &wgpu::Adapter) -> Support {
    #[cfg(windows)]
    {
        vulkan::probe(adapter)
    }
    #[cfg(not(windows))]
    {
        let info = adapter.get_info();
        Support {
            adapter: info.name,
            backend: format!("{:?}", info.backend),
            driver: format!("{} {}", info.driver, info.driver_info),
            reason: Some("RTX Mega Geometry is only reached on Windows for now".into()),
            ..Support::default()
        }
    }
}

/// Which of the extensions `device` was created with.
pub fn enabled(device: &wgpu::Device) -> Enabled {
    #[cfg(windows)]
    {
        vulkan::enabled(device)
    }
    #[cfg(not(windows))]
    {
        let _ = device;
        Enabled::default()
    }
}

/// The renderer's device with the extensions enabled, where they were asked for
/// ([`allow_mega_geometry`]), the device descriptor asks for ray queries, and the adapter has
/// them. `None` asks for the device the usual way, which is what every other case gets.
pub(crate) fn request_device(
    adapter: &wgpu::Adapter,
    descriptor: &wgpu::DeviceDescriptor<'_>,
) -> Option<(wgpu::Device, wgpu::Queue)> {
    if !asked_for()
        || !descriptor
            .required_features
            .contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY)
    {
        return None;
    }
    #[cfg(windows)]
    {
        vulkan::request_device(adapter, descriptor)
    }
    #[cfg(not(windows))]
    {
        let _ = adapter;
        None
    }
}

/// Storage buffers a compute stage binds on a device made for RTX Mega Geometry: the traced
/// passes' ten (the frame's, the scene's seven with the page buffer and the cluster table, and
/// the pass's own), with room for two more.
#[cfg_attr(not(windows), allow(dead_code))]
const TRACED_STORAGE_BUFFERS: u32 = 12;

/// What the ray scene's clusters came to in a frame ([`crate::RenderStats::mega_geometry`]).
///
/// Counts are this frame's; memory is what is held now; the GPU times are the raw encoder's
/// three parts on the most recent frame the GPU has finished, in microseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MegaGeometryStats {
    /// Virtual models traced through their clusters this frame. Zero when RTX Mega Geometry is
    /// off, unavailable, or nothing traced.
    pub active: bool,
    /// Virtual models in the ray scene traced through a cluster BLAS.
    pub clustered_instances: u32,
    /// Virtual models that traced their proxy instead: the pages under their ray cut had not
    /// arrived, or had not had their CLAS built yet.
    pub proxy_instances: u32,
    /// Clusters under the clustered models' ray cuts, summed.
    pub traced_clusters: u32,
    /// Triangles under them.
    pub traced_triangles: u64,
    /// Resident pages whose CLAS are built, and those still waiting (for their sizes or for a
    /// frame's build budget).
    pub pages_built: u32,
    pub pages_waiting: u32,
    /// CLAS held, and what they take: the sum of their sizes, and the pool's chunks.
    pub clas: u32,
    pub clas_bytes: u64,
    pub clas_pool_bytes: u64,
    /// Cluster BLAS held and the space kept for them, and their pool's chunks.
    pub blas: u32,
    pub blas_bytes: u64,
    pub blas_pool_bytes: u64,
    /// The scratch every build shares, and the build arguments uploaded this frame.
    pub scratch_bytes: u64,
    pub argument_bytes: u64,
    /// This frame's work: pages sized, pages whose CLAS were built (and how many CLAS), cluster
    /// BLAS built, TLAS instances.
    pub pages_sized_now: u32,
    pub pages_built_now: u32,
    pub clas_built_now: u32,
    pub blas_built_now: u32,
    pub tlas_instances: u32,
    /// GPU microseconds of the sizing and CLAS builds, the cluster BLAS builds and the TLAS
    /// build, measured on a recent frame (0 until one has been read back).
    pub clas_us: u32,
    pub blas_us: u32,
    pub tlas_us: u32,
}

/// A virtual model the ray scene is offered this frame, for [`ClusterRays::prepare`].
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct VirtualRay<'a> {
    /// Stable while the model lives: its entity, or its place among models without one.
    pub key: (u64, u32),
    pub mesh: &'a crate::virtual_geometry::VirtualMesh,
    pub model: ackee_core::math::Mat4,
    /// The entity's material, which clusters whose own material did not load fall back on.
    pub material: ackee_core::Handle<crate::renderer::Material>,
}

/// Where a virtual model's cluster BLAS is, and the material table its clusters read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct ClusterPlacement {
    pub blas_address: u64,
    /// The model's materials, as entries of the cluster table (`ray_clusters`).
    pub materials_base: u32,
    pub materials_count: u32,
}

#[cfg(windows)]
pub(crate) use vulkan::ClusterRays;

/// Never made off Windows: the cluster path is Vulkan through `ash`, which is only in the
/// build there.
#[cfg(not(windows))]
#[derive(Debug)]
pub(crate) enum ClusterRays {}

#[cfg(not(windows))]
#[allow(dead_code, clippy::unused_self)]
impl ClusterRays {
    pub fn new(_: &wgpu::Device) -> Result<Self, String> {
        Err("RTX Mega Geometry is only reached on Windows for now".into())
    }

    pub fn entries(&self) -> &wgpu::Buffer {
        match *self {}
    }

    pub fn stats(&self) -> MegaGeometryStats {
        match *self {}
    }

    pub fn set_deterministic(&mut self, _: bool) {
        match *self {}
    }

    pub fn idle(&mut self, _: &mut crate::virtual_geometry::VirtualGeometryRenderer) {
        match *self {}
    }

    pub fn prepare(
        &mut self,
        _: &wgpu::Device,
        _: &wgpu::Queue,
        _: &mut crate::virtual_geometry::VirtualGeometryRenderer,
        _: &crate::shared_pool::PoolSnapshot<crate::virtual_geometry::VirtualMesh>,
        _: &[VirtualRay<'_>],
        _: ackee_core::math::Vec3,
    ) -> Option<Vec<Option<ClusterPlacement>>> {
        match *self {}
    }

    pub fn blas_address(&self, _: &wgpu::Blas) -> u64 {
        match *self {}
    }

    pub fn prepare_tlas(
        &mut self,
        _: &wgpu::Device,
        _: &wgpu::Queue,
        _: &wgpu::Tlas,
        _: &[crate::ray_scene::RawTlasInstance],
        _: Vec<wgpu::Blas>,
    ) {
        match *self {}
    }

    pub fn record(&self, _: &wgpu::Device, _: &wgpu::Tlas) -> Result<wgpu::CommandBuffer, String> {
        match *self {}
    }

    pub fn submitted(&mut self, _: &wgpu::Queue) {
        match *self {}
    }
}

/// What a ray met in the ray scene, as [`crate::Renderer::trace_rays`] reads it back. Must match
/// `TracedHit` in `trace_rays.wgsl`.
///
/// `geometry` is the hit's geometry index where the renderer traces virtual models through
/// their clusters (a cluster's row in the cluster table on a cluster BLAS, 0 on an ordinary
/// one), and `u32::MAX` on every other device. `position` and `normal` are worked out from the
/// triangle's own vertices, wherever they were read from, so a hit point that agrees with
/// `origin + t · direction` is a triangle found where the structure said it was.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub struct TracedHit {
    pub t: f32,
    pub object: u32,
    pub primitive: u32,
    pub geometry: u32,
    pub position: [f32; 3],
    /// The candidate hits the trace gave the shader's alpha test: hits on geometry that is not
    /// marked opaque, less what an opacity micromap decided in the traversal (Phase 28h).
    pub candidates: u32,
    pub normal: [f32; 3],
    pub pad1: f32,
}

impl TracedHit {
    pub fn is_hit(&self) -> bool {
        self.t >= 0.0
    }
}

/// A ray as the prototype's trace reads it. Must match `TraceRay` in the trace shader.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub struct Ray {
    pub origin: [f32; 3],
    pub tmin: f32,
    pub direction: [f32; 3],
    pub tmax: f32,
}

/// What a ray hit. Must match `TraceHit` in the trace shader.
///
/// `geometry` is the geometry index the hit reports. A CLAS is built with its position in the
/// cluster list as its geometry index, so on the cluster path it names the cluster and
/// `primitive` the triangle within it; on the triangle path it is 0 and `primitive` is the
/// mesh's triangle.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub struct Hit {
    pub t: f32,
    pub geometry: u32,
    pub primitive: u32,
    pub instance: u32,
}

impl Hit {
    /// What a ray that hit nothing reports.
    pub const MISS: Self = Self {
        t: -1.0,
        geometry: u32::MAX,
        primitive: u32::MAX,
        instance: u32::MAX,
    };

    pub fn is_hit(&self) -> bool {
        self.t >= 0.0
    }
}

/// The top of the prototype's scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopLevel {
    /// An ordinary `VK_KHR_acceleration_structure` TLAS, which is what the ray scene builds.
    Tlas,
    /// A partitioned TLAS (`VK_NV_partitioned_acceleration_structure`), one partition.
    Partitioned,
}

/// What a prototype trace built, what it cost and what it hit. Times are GPU milliseconds from
/// timestamps around each step, each measured on its second run (the first warms the driver);
/// sizes are bytes.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// Which path this was.
    pub path: String,
    pub triangles: u64,
    /// CLAS built (0 on the triangle path).
    pub clusters: u32,
    /// Building every CLAS in one indirect call (0 on the triangle path).
    pub clas_build_ms: f64,
    /// Building the BLAS: from the CLAS references, or from the triangles.
    pub blas_build_ms: f64,
    /// Building the TLAS or partitioned TLAS over the one instance.
    pub top_build_ms: f64,
    /// One dispatch tracing every ray.
    pub trace_ms: f64,
    /// What the CLAS take once built (the sum of the sizes the build reports), and what the
    /// implicit build reserved for them (the worst case the size query answers).
    pub clas_bytes: u64,
    pub clas_reserved_bytes: u64,
    /// The BLAS: its reported size on the cluster path, the size query's on the triangle path
    /// (which is what the ray scene allocates; it does not compact).
    pub blas_bytes: u64,
    pub top_bytes: u64,
    /// The largest scratch any build asked for.
    pub scratch_bytes: u64,
    pub hits: Vec<Hit>,
}

impl Report {
    /// The acceleration-structure memory the mesh holds once built: CLAS and BLAS.
    pub fn bottom_bytes(&self) -> u64 {
        self.clas_bytes + self.blas_bytes
    }
}

/// Builds a CLAS for each of `clusters` (indices into `geometry.clusters`) straight from
/// `geometry`'s pages, a cluster BLAS over them, `top` over that, and traces `rays` against it
/// with a compute ray query. Needs a device created with the extensions ([`enabled`]).
pub fn trace_clusters(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    geometry: &VirtualGeometry,
    clusters: &[u32],
    rays: &[Ray],
    top: TopLevel,
) -> Result<Report, String> {
    #[cfg(windows)]
    {
        vulkan::trace_clusters(device, queue, geometry, clusters, rays, top)
    }
    #[cfg(not(windows))]
    {
        let _ = (device, queue, geometry, clusters, rays, top);
        Err("RTX Mega Geometry is only reached on Windows for now".into())
    }
}

/// The same trace over an ordinary triangle BLAS of `mesh`, laid out as the geometry arena lays
/// a mesh (56-byte vertices, 32-bit indices) and built as the ray scene builds one
/// (`PREFER_FAST_TRACE`, not compacted): the path every mesh takes today. `top` may be
/// [`TopLevel::Partitioned`] only on a device with that extension.
pub fn trace_triangles(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mesh: &Mesh,
    rays: &[Ray],
    top: TopLevel,
) -> Result<Report, String> {
    #[cfg(windows)]
    {
        vulkan::trace_triangles(device, queue, mesh, rays, top)
    }
    #[cfg(not(windows))]
    {
        let _ = (device, queue, mesh, rays, top);
        Err("RTX Mega Geometry is only reached on Windows for now".into())
    }
}

/// The nearest hit of each ray against `clusters` of `geometry`, on the CPU in `f64`, reported
/// as the cluster path reports it (`geometry` the position in `clusters`, `primitive` the
/// triangle within the cluster). Each cluster's bounding sphere is tested first, so it is quick
/// enough for a test's few thousand rays against a million triangles.
pub fn reference_trace(geometry: &VirtualGeometry, clusters: &[u32], rays: &[Ray]) -> Vec<Hit> {
    // Each cluster's slot, bounding sphere and triangles.
    type Prepared = (usize, [f64; 3], f64, Vec<[[f64; 3]; 3]>);
    let prepared: Vec<Prepared> = clusters
        .iter()
        .enumerate()
        .map(|(slot, &index)| {
            let cluster = &geometry.clusters[index as usize];
            let triangles = geometry
                .world_triangles(cluster)
                .into_iter()
                .map(|t| t.map(|p| p.map(f64::from)))
                .collect();
            (
                slot,
                cluster.center.map(f64::from),
                f64::from(cluster.radius) * 1.0001 + 1e-6,
                triangles,
            )
        })
        .collect();
    rays.iter()
        .map(|ray| {
            let origin = ray.origin.map(f64::from);
            let direction = ray.direction.map(f64::from);
            let mut best = Hit::MISS;
            let mut best_t = f64::from(ray.tmax);
            for (slot, center, radius, triangles) in &prepared {
                let Some(near) = sphere_entry(origin, direction, *center, *radius) else {
                    continue;
                };
                if near > best_t {
                    continue;
                }
                for (primitive, triangle) in triangles.iter().enumerate() {
                    if let Some(t) = intersect(origin, direction, triangle)
                        && t >= f64::from(ray.tmin)
                        && t < best_t
                    {
                        best_t = t;
                        best = Hit {
                            t: t as f32,
                            geometry: *slot as u32,
                            primitive: primitive as u32,
                            instance: 0,
                        };
                    }
                }
            }
            best
        })
        .collect()
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Where a ray enters a sphere (0 if it starts inside), or `None` if it misses it.
fn sphere_entry(
    origin: [f64; 3],
    direction: [f64; 3],
    center: [f64; 3],
    radius: f64,
) -> Option<f64> {
    let to_center = sub(center, origin);
    let a = dot(direction, direction);
    let b = dot(to_center, direction);
    let c = dot(to_center, to_center) - radius * radius;
    let discriminant = b * b - a * c;
    if discriminant < 0.0 {
        return None;
    }
    let root = discriminant.sqrt();
    let far = (b + root) / a;
    if far < 0.0 {
        return None;
    }
    Some(((b - root) / a).max(0.0))
}

/// Möller–Trumbore, two-sided.
fn intersect(origin: [f64; 3], direction: [f64; 3], triangle: &[[f64; 3]; 3]) -> Option<f64> {
    let edge1 = sub(triangle[1], triangle[0]);
    let edge2 = sub(triangle[2], triangle[0]);
    let p = cross(direction, edge2);
    let determinant = dot(edge1, p);
    if determinant.abs() < 1e-18 {
        return None;
    }
    let inverse = 1.0 / determinant;
    let s = sub(origin, triangle[0]);
    let u = dot(s, p) * inverse;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = cross(s, edge1);
    let v = dot(direction, q) * inverse;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    Some(dot(edge2, q) * inverse)
}

/// The prototype's test mesh: a unit sphere whose surface carries bumps up to `amplitude` high,
/// with `frequency` radians of phase per unit along each axis — detail finer than the proxy's centimetre
/// ([`ackee_geometry::PROXY_ERROR`]) when `amplitude` is a few millimetres, so the proxy is a
/// smooth ball where the full-resolution clusters are not. `rings` × `segments` quads.
pub fn bumpy_sphere(rings: usize, segments: usize, amplitude: f32, frequency: f32) -> Mesh {
    let mut mesh = Mesh::default();
    for ring in 0..=rings {
        let phi = ring as f32 / rings as f32 * std::f32::consts::PI;
        for segment in 0..segments {
            let theta = segment as f32 / segments as f32 * std::f32::consts::TAU;
            let normal = [phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin()];
            // A product of waves along each axis, phased so that no great circle is flat.
            let radius = 1.0
                + amplitude
                    * (frequency * normal[0] + 0.3).cos()
                    * (frequency * normal[1] + 1.1).cos()
                    * (frequency * normal[2] + 0.5).cos();
            mesh.vertices.push(ackee_geometry::Vertex {
                position: normal.map(|n| n * radius),
                normal,
                uv: [segment as f32 / segments as f32, ring as f32 / rings as f32],
                tangent: [1.0, 0.0, 0.0, 1.0],
                uv1: [0.0, 0.0],
            });
        }
    }
    let row = segments as u32;
    for ring in 0..rings as u32 {
        for segment in 0..row {
            let next = (segment + 1) % row;
            let (a, b) = (ring * row + segment, ring * row + next);
            let (c, d) = ((ring + 1) * row + segment, (ring + 1) * row + next);
            mesh.indices.extend_from_slice(&[a, c, d, a, d, b]);
        }
    }
    mesh
}

/// Rays at [`bumpy_sphere`] from +Z: a `grid` × `grid` pinhole view of the whole ball from
/// 3 m, then `rim` rays straight down -Z through a ring of radii from `1 - 2 amplitude` to
/// `1 + 2 amplitude` around the silhouette, where a ray either clips a bump or passes it —
/// the rays a smoothed stand-in answers differently.
pub fn test_rays(grid: u32, rim: u32, amplitude: f32) -> Vec<Ray> {
    let mut rays = Vec::with_capacity((grid * grid + rim) as usize);
    let eye = [0.0f32, 0.0, 3.0];
    for y in 0..grid {
        for x in 0..grid {
            let target = [
                ((x as f32 + 0.5) / grid as f32 * 2.0 - 1.0) * 1.1,
                ((y as f32 + 0.5) / grid as f32 * 2.0 - 1.0) * 1.1,
                0.0,
            ];
            let d = [target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]];
            let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            rays.push(Ray {
                origin: eye,
                tmin: 0.0,
                direction: d.map(|c| c / length),
                tmax: 100.0,
            });
        }
    }
    for i in 0..rim {
        // A golden-angle walk round the rim, so neighbouring rays sample different bumps.
        let angle = i as f32 * 2.399_963;
        let t = (i as f32 + 0.5) / rim as f32;
        let radius = 1.0 + (t * 4.0 - 2.0) * amplitude;
        rays.push(Ray {
            origin: [radius * angle.cos(), radius * angle.sin(), 3.0],
            tmin: 0.0,
            direction: [0.0, 0.0, -1.0],
            tmax: 100.0,
        });
    }
    rays
}

/// The prototype's trace shader: one ray query per ray, opaque, nearest hit.
#[cfg_attr(not(windows), allow(dead_code))]
const TRACE_WGSL: &str = r#"
enable wgpu_ray_query;

struct TraceRay {
    origin: vec3<f32>,
    tmin: f32,
    direction: vec3<f32>,
    tmax: f32,
}

struct TraceHit {
    t: f32,
    geometry: u32,
    primitive: u32,
    instance: u32,
}

@group(0) @binding(0) var scene: acceleration_structure;
@group(0) @binding(1) var<storage, read> rays: array<TraceRay>;
@group(0) @binding(2) var<storage, read_write> hits: array<TraceHit>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if index >= arrayLength(&rays) {
        return;
    }
    let ray = rays[index];
    var rq: ray_query;
    // 1 = RAY_FLAG_FORCE_OPAQUE: nothing here is alpha tested.
    rayQueryInitialize(&rq, scene, RayDesc(1u, 0xffu, ray.tmin, ray.tmax, ray.origin, ray.direction));
    loop {
        if !rayQueryProceed(&rq) {
            break;
        }
    }
    let hit = rayQueryGetCommittedIntersection(&rq);
    if hit.kind == RAY_QUERY_INTERSECTION_TRIANGLE {
        hits[index] = TraceHit(hit.t, hit.geometry_index, hit.primitive_index, hit.instance_index);
    } else {
        hits[index] = TraceHit(-1.0, 0xffffffffu, 0xffffffffu, 0xffffffffu);
    }
}
"#;

#[cfg(windows)]
mod vulkan {
    //! The raw Vulkan under wgpu-hal: the NVIDIA structures `ash` 0.38 predates, written from
    //! the Vulkan headers (1.4.309 and later), and the prototype's builds and trace.

    use std::ffi::{CStr, c_void};
    use std::sync::{Mutex, OnceLock};

    use ash::vk;
    use bytemuck::{Pod, Zeroable};

    use super::{ClusterProperties, Enabled, Hit, Ray, Report, Support, TopLevel};
    use ackee_geometry::{Mesh, VirtualGeometry};

    type Vulkan = wgpu::hal::api::Vulkan;

    // The ray scene's clusters: a child of this module, so it reaches the structures above
    // without their being public.
    mod scene;
    pub(crate) use scene::ClusterRays;

    pub(super) const CLUSTER_EXTENSION: &CStr = c"VK_NV_cluster_acceleration_structure";
    pub(super) const PARTITIONED_EXTENSION: &CStr = c"VK_NV_partitioned_acceleration_structure";

    // VK_NV_cluster_acceleration_structure (extension 570).
    const ST_CLUSTER_FEATURES: i32 = 1_000_569_000;
    const ST_CLUSTER_PROPERTIES: i32 = 1_000_569_001;
    const ST_CLUSTERS_BOTTOM_LEVEL_INPUT: i32 = 1_000_569_002;
    const ST_TRIANGLE_CLUSTER_INPUT: i32 = 1_000_569_003;
    const ST_CLUSTER_INPUT_INFO: i32 = 1_000_569_005;
    const ST_CLUSTER_COMMANDS_INFO: i32 = 1_000_569_006;
    // VK_NV_partitioned_acceleration_structure (extension 571).
    const ST_PARTITIONED_FEATURES: i32 = 1_000_570_000;
    const ST_PARTITIONED_PROPERTIES: i32 = 1_000_570_001;
    const ST_WRITE_DESCRIPTOR_SET_PARTITIONED: i32 = 1_000_570_002;
    const ST_PARTITIONED_INSTANCES_INPUT: i32 = 1_000_570_003;
    const ST_BUILD_PARTITIONED_INFO: i32 = 1_000_570_004;
    const DESCRIPTOR_TYPE_PARTITIONED: i32 = 1_000_570_000;

    const OP_TYPE_BUILD_CLUSTERS_BOTTOM_LEVEL: i32 = 1;
    const OP_TYPE_BUILD_TRIANGLE_CLUSTER: i32 = 2;
    const OP_MODE_IMPLICIT_DESTINATIONS: i32 = 0;
    const INDEX_FORMAT_8BIT: u32 = 1;
    const GEOMETRY_CULL_DISABLE: u32 = 1;
    const GEOMETRY_OPAQUE: u32 = 4;
    const PARTITIONED_OP_WRITE_INSTANCE: u32 = 0;
    const PARTITIONED_INSTANCE_CULL_DISABLE: u32 = 1;
    /// `VkPartitionedAccelerationStructure*` addresses and scratch must be aligned to 256.
    const PARTITIONED_ALIGNMENT: u64 = 256;

    #[repr(C)]
    struct ClusterFeatures {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        cluster_acceleration_structure: vk::Bool32,
    }

    #[repr(C)]
    struct ClusterPropertiesRaw {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        max_vertices_per_cluster: u32,
        max_triangles_per_cluster: u32,
        cluster_scratch_byte_alignment: u32,
        cluster_byte_alignment: u32,
        cluster_template_byte_alignment: u32,
        cluster_bottom_level_byte_alignment: u32,
        cluster_template_bounds_byte_alignment: u32,
        max_cluster_geometry_index: u32,
    }

    #[repr(C)]
    struct PartitionedFeatures {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        partitioned_acceleration_structure: vk::Bool32,
    }

    #[repr(C)]
    struct PartitionedPropertiesRaw {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        max_partition_count: u32,
    }

    #[repr(C)]
    struct ClustersBottomLevelInput {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        max_total_cluster_count: u32,
        max_cluster_count_per_acceleration_structure: u32,
    }

    #[repr(C)]
    struct TriangleClusterInput {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        vertex_format: vk::Format,
        max_geometry_index_value: u32,
        max_cluster_unique_geometry_count: u32,
        max_cluster_triangle_count: u32,
        max_cluster_vertex_count: u32,
        max_total_triangle_count: u32,
        max_total_vertex_count: u32,
        min_position_truncate_bit_count: u32,
    }

    /// `VkClusterAccelerationStructureInputInfoNV`. `op_input` is the union of three pointers,
    /// which is one pointer.
    #[repr(C)]
    struct ClusterInputInfo {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        max_acceleration_structure_count: u32,
        flags: vk::BuildAccelerationStructureFlagsKHR,
        op_type: i32,
        op_mode: i32,
        op_input: *mut c_void,
    }

    #[repr(C)]
    struct ClusterCommandsInfo {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        input: ClusterInputInfo,
        dst_implicit_data: vk::DeviceAddress,
        scratch_data: vk::DeviceAddress,
        dst_addresses_array: vk::StridedDeviceAddressRegionKHR,
        dst_sizes_array: vk::StridedDeviceAddressRegionKHR,
        src_infos_array: vk::StridedDeviceAddressRegionKHR,
        src_infos_count: vk::DeviceAddress,
        address_resolution_flags: u32,
    }

    /// `VkClusterAccelerationStructureBuildTriangleClusterInfoNV`, as the GPU reads it. The
    /// C bit-fields are packed by hand: `packed` is triangleCount:9 | vertexCount:9 |
    /// positionTruncateBitCount:6 | indexType:4 | opacityMicromapIndexType:4 from the least
    /// significant bit, and `geometry` is geometryIndex:24 | reserved:5 | geometryFlags:3.
    #[repr(C)]
    #[derive(Debug, Clone, Copy, Pod, Zeroable)]
    struct BuildTriangleClusterInfo {
        cluster_id: u32,
        cluster_flags: u32,
        packed: u32,
        geometry: u32,
        index_buffer_stride: u16,
        vertex_buffer_stride: u16,
        geometry_index_and_flags_buffer_stride: u16,
        opacity_micromap_index_buffer_stride: u16,
        index_buffer: u64,
        vertex_buffer: u64,
        geometry_index_and_flags_buffer: u64,
        opacity_micromap_array: u64,
        opacity_micromap_index_buffer: u64,
    }

    /// `VkClusterAccelerationStructureBuildClustersBottomLevelInfoNV`.
    #[repr(C)]
    #[derive(Debug, Clone, Copy, Pod, Zeroable)]
    struct BuildClustersBottomLevelInfo {
        cluster_references_count: u32,
        cluster_references_stride: u32,
        cluster_references: u64,
    }

    #[repr(C)]
    struct PartitionedInstancesInput {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        flags: vk::BuildAccelerationStructureFlagsKHR,
        instance_count: u32,
        max_instance_per_partition_count: u32,
        partition_count: u32,
        max_instance_in_global_partition_count: u32,
    }

    #[repr(C)]
    struct BuildPartitionedInfo {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        input: PartitionedInstancesInput,
        src_acceleration_structure_data: vk::DeviceAddress,
        dst_acceleration_structure_data: vk::DeviceAddress,
        scratch_data: vk::DeviceAddress,
        src_infos: vk::DeviceAddress,
        src_infos_count: vk::DeviceAddress,
    }

    /// `VkBuildPartitionedAccelerationStructureIndirectCommandNV`.
    #[repr(C)]
    #[derive(Debug, Clone, Copy, Pod, Zeroable)]
    struct PartitionedCommand {
        op_type: u32,
        arg_count: u32,
        arg_data_start: u64,
        arg_data_stride: u64,
    }

    /// `VkPartitionedAccelerationStructureWriteInstanceDataNV`.
    #[repr(C)]
    #[derive(Debug, Clone, Copy, Pod, Zeroable)]
    struct PartitionedWriteInstance {
        transform: [f32; 12],
        explicit_aabb: [f32; 6],
        instance_id: u32,
        instance_mask: u32,
        instance_contribution_to_hit_group_index: u32,
        instance_flags: u32,
        instance_index: u32,
        partition_index: u32,
        acceleration_structure: u64,
    }

    #[repr(C)]
    struct WriteDescriptorSetPartitioned {
        s_type: vk::StructureType,
        p_next: *mut c_void,
        acceleration_structure_count: u32,
        p_acceleration_structures: *const vk::DeviceAddress,
    }

    /// `VkAccelerationStructureInstanceKHR`, bit-fields packed by hand.
    #[repr(C)]
    #[derive(Debug, Clone, Copy, Pod, Zeroable)]
    struct Instance {
        transform: [f32; 12],
        custom_index_and_mask: u32,
        sbt_offset_and_flags: u32,
        acceleration_structure_reference: u64,
    }

    const _: () = {
        assert!(size_of::<ClusterInputInfo>() == 40);
        assert!(size_of::<ClusterCommandsInfo>() == 160);
        assert!(size_of::<BuildTriangleClusterInfo>() == 64);
        assert!(size_of::<BuildClustersBottomLevelInfo>() == 16);
        assert!(size_of::<PartitionedCommand>() == 24);
        assert!(size_of::<PartitionedWriteInstance>() == 104);
        assert!(size_of::<BuildPartitionedInfo>() == 96);
        assert!(size_of::<Instance>() == 64);
    };

    const IDENTITY: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];

    type GetClusterSizes = unsafe extern "system" fn(
        vk::Device,
        *const ClusterInputInfo,
        *mut vk::AccelerationStructureBuildSizesInfoKHR<'static>,
    );
    type CmdBuildClusters =
        unsafe extern "system" fn(vk::CommandBuffer, *const ClusterCommandsInfo);
    type GetPartitionedSizes = unsafe extern "system" fn(
        vk::Device,
        *const PartitionedInstancesInput,
        *mut vk::AccelerationStructureBuildSizesInfoKHR<'static>,
    );
    type CmdBuildPartitioned =
        unsafe extern "system" fn(vk::CommandBuffer, *const BuildPartitionedInfo);

    fn structure(raw: i32) -> vk::StructureType {
        vk::StructureType::from_raw(raw)
    }

    // --- Detection ---------------------------------------------------------------------------

    pub(super) fn probe(adapter: &wgpu::Adapter) -> Support {
        let info = adapter.get_info();
        let mut support = Support {
            adapter: info.name.clone(),
            backend: format!("{:?}", info.backend),
            driver: format!("{} {}", info.driver, info.driver_info),
            ..Support::default()
        };
        if info.backend != wgpu::Backend::Vulkan {
            support.reason = Some(format!(
                "the adapter is on {:?}; the cluster extensions are Vulkan's (D3D12 would need \
                 NVAPI or DXR's cluster operations)",
                info.backend
            ));
            return support;
        }
        // SAFETY: the adapter is only read for its instance and physical device, within this
        // call, while it is alive.
        let Some(hal) = (unsafe { adapter.as_hal::<Vulkan>() }) else {
            support.reason = Some("the adapter is not a wgpu-hal Vulkan adapter".into());
            return support;
        };
        let instance = hal.shared_instance().raw_instance();
        let physical = hal.raw_physical_device();
        // SAFETY: the physical device belongs to the instance.
        let extensions =
            unsafe { instance.enumerate_device_extension_properties(physical) }.unwrap_or_default();
        let offered = |name: &CStr| {
            extensions
                .iter()
                .find(|e| e.extension_name_as_c_str() == Ok(name))
                .map(|e| e.spec_version)
        };
        support.cluster_extension = offered(CLUSTER_EXTENSION);
        support.partitioned_extension = offered(PARTITIONED_EXTENSION);

        let mut cluster_properties = ClusterPropertiesRaw {
            s_type: structure(ST_CLUSTER_PROPERTIES),
            p_next: std::ptr::null_mut(),
            max_vertices_per_cluster: 0,
            max_triangles_per_cluster: 0,
            cluster_scratch_byte_alignment: 0,
            cluster_byte_alignment: 0,
            cluster_template_byte_alignment: 0,
            cluster_bottom_level_byte_alignment: 0,
            cluster_template_bounds_byte_alignment: 0,
            max_cluster_geometry_index: 0,
        };
        let mut partitioned_properties = PartitionedPropertiesRaw {
            s_type: structure(ST_PARTITIONED_PROPERTIES),
            p_next: std::ptr::null_mut(),
            max_partition_count: 0,
        };
        let mut properties = vk::PhysicalDeviceProperties2::default();
        // Only structures of extensions the device offers go into the chains.
        if support.cluster_extension.is_some() {
            cluster_properties.p_next = properties.p_next;
            properties.p_next = (&raw mut cluster_properties).cast();
        }
        if support.partitioned_extension.is_some() {
            partitioned_properties.p_next = properties.p_next;
            properties.p_next = (&raw mut partitioned_properties).cast();
        }
        // SAFETY: every structure in the chain is live, correctly typed and of an extension the
        // physical device offers.
        unsafe { instance.get_physical_device_properties2(physical, &mut properties) };
        let version = properties.properties.api_version;
        support.api_version = format!(
            "{}.{}.{}",
            vk::api_version_major(version),
            vk::api_version_minor(version),
            vk::api_version_patch(version)
        );
        support.cluster = ClusterProperties {
            max_vertices_per_cluster: cluster_properties.max_vertices_per_cluster,
            max_triangles_per_cluster: cluster_properties.max_triangles_per_cluster,
            cluster_scratch_byte_alignment: cluster_properties.cluster_scratch_byte_alignment,
            cluster_byte_alignment: cluster_properties.cluster_byte_alignment,
            cluster_template_byte_alignment: cluster_properties.cluster_template_byte_alignment,
            cluster_bottom_level_byte_alignment: cluster_properties
                .cluster_bottom_level_byte_alignment,
            cluster_template_bounds_byte_alignment: cluster_properties
                .cluster_template_bounds_byte_alignment,
            max_cluster_geometry_index: cluster_properties.max_cluster_geometry_index,
        };
        support.max_partition_count = partitioned_properties.max_partition_count;

        let mut cluster_features = ClusterFeatures {
            s_type: structure(ST_CLUSTER_FEATURES),
            p_next: std::ptr::null_mut(),
            cluster_acceleration_structure: vk::FALSE,
        };
        let mut partitioned_features = PartitionedFeatures {
            s_type: structure(ST_PARTITIONED_FEATURES),
            p_next: std::ptr::null_mut(),
            partitioned_acceleration_structure: vk::FALSE,
        };
        let mut features = vk::PhysicalDeviceFeatures2::default();
        if support.cluster_extension.is_some() {
            cluster_features.p_next = features.p_next;
            features.p_next = (&raw mut cluster_features).cast();
        }
        if support.partitioned_extension.is_some() {
            partitioned_features.p_next = features.p_next;
            features.p_next = (&raw mut partitioned_features).cast();
        }
        // SAFETY: as for the properties above.
        unsafe { instance.get_physical_device_features2(physical, &mut features) };
        support.cluster_feature = cluster_features.cluster_acceleration_structure == vk::TRUE;
        support.partitioned_feature =
            partitioned_features.partitioned_acceleration_structure == vk::TRUE;
        if !support.clusters() {
            support.reason = Some(format!(
                "{} is not offered by this driver",
                CLUSTER_EXTENSION.to_string_lossy()
            ));
        }
        support
    }

    pub(super) fn enabled(device: &wgpu::Device) -> Enabled {
        // SAFETY: the device is only read for its extension list, within this call.
        let Some(hal) = (unsafe { device.as_hal::<Vulkan>() }) else {
            return Enabled::default();
        };
        let extensions = hal.enabled_device_extensions();
        Enabled {
            clusters: extensions.contains(&CLUSTER_EXTENSION),
            partitioned: extensions.contains(&PARTITIONED_EXTENSION),
        }
    }

    /// wgpu-hal takes extension names as `&'static CStr`; NGX's arrive as `CString`s.
    fn intern(name: &CStr) -> &'static CStr {
        static NAMES: OnceLock<Mutex<Vec<&'static CStr>>> = OnceLock::new();
        let mut names = NAMES
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(interned) = names.iter().find(|interned| **interned == name) {
            return interned;
        }
        let interned: &'static CStr = Box::leak(name.to_owned().into_boxed_c_str());
        names.push(interned);
        interned
    }

    pub(super) fn request_device(
        adapter: &wgpu::Adapter,
        desc: &wgpu::DeviceDescriptor<'_>,
    ) -> Option<(wgpu::Device, wgpu::Queue)> {
        let support = probe(adapter);
        if !support.clusters() {
            tracing::info!(
                reason = support.reason.as_deref().unwrap_or("unavailable"),
                "RTX Mega Geometry was asked for; creating the usual device"
            );
            return None;
        }
        // The ray scene's two cluster bindings put the traced passes at ten storage buffers a
        // compute stage, past the eight the renderer asks for everywhere else; every adapter
        // with the extension has far more.
        let wanted = super::TRACED_STORAGE_BUFFERS;
        if adapter.limits().max_storage_buffers_per_shader_stage < wanted {
            tracing::info!(
                "RTX Mega Geometry was asked for; the adapter binds too few storage buffers, \
                 creating the usual device"
            );
            return None;
        }
        let mut raised = desc.clone();
        raised.required_limits.max_storage_buffers_per_shader_stage = raised
            .required_limits
            .max_storage_buffers_per_shader_stage
            .max(wanted);
        let desc = &raised;
        let partitioned = support.partitioned();
        // Where DLSS was asked for too, NGX's device extensions come along, or the device made
        // here would leave DLSS without them.
        let ngx: Vec<&'static CStr> = crate::dlss_device::ngx_device_extensions(adapter)
            .iter()
            .map(|name| intern(name))
            .collect();
        // The feature structures are chained into the device's create info by the callback and
        // read by `vkCreateDevice` after it returns, so they live here, outside it.
        let mut cluster_features = ClusterFeatures {
            s_type: structure(ST_CLUSTER_FEATURES),
            p_next: std::ptr::null_mut(),
            cluster_acceleration_structure: vk::TRUE,
        };
        let mut partitioned_features = PartitionedFeatures {
            s_type: structure(ST_PARTITIONED_FEATURES),
            p_next: std::ptr::null_mut(),
            partitioned_acceleration_structure: vk::TRUE,
        };
        let cluster_pointer: *mut ClusterFeatures = &raw mut cluster_features;
        let partitioned_pointer: *mut PartitionedFeatures = &raw mut partitioned_features;
        let features = desc.required_features;
        let open = {
            // SAFETY: the adapter opens a device that is handed straight back to wgpu (below),
            // as `create_device_from_hal` expects.
            let hal = unsafe { adapter.as_hal::<Vulkan>() }?;
            // Only the NGX extensions the device offers, as the DLSS path does.
            // SAFETY: the physical device belongs to the instance.
            let available = unsafe {
                hal.shared_instance()
                    .raw_instance()
                    .enumerate_device_extension_properties(hal.raw_physical_device())
            }
            .unwrap_or_default();
            let ngx: Vec<&'static CStr> = ngx
                .into_iter()
                .filter(|name| {
                    available
                        .iter()
                        .any(|extension| extension.extension_name_as_c_str() == Ok(*name))
                })
                .collect();
            let adapter_hal = &*hal;
            let callback = move |args: wgpu::hal::vulkan::CreateDeviceCallbackArgs<'_, '_, '_>| {
                let mut wanted = vec![CLUSTER_EXTENSION];
                if partitioned {
                    wanted.push(PARTITIONED_EXTENSION);
                }
                let ngx_added = !ngx.is_empty();
                wanted.extend(ngx);
                for name in wanted {
                    if !args.extensions.contains(&name) {
                        args.extensions.push(name);
                    }
                }
                if ngx_added {
                    // As the DLSS path does: wgpu chose the features from its own extensions,
                    // and NGX's bring buffer device address's.
                    *args.device_features =
                        adapter_hal.physical_device_features(args.extensions, features);
                }
                // SAFETY: both structures outlive `vkCreateDevice` (they are the caller's
                // locals) and are the features of extensions just enabled.
                unsafe {
                    if partitioned {
                        (*partitioned_pointer).p_next = args.create_info.p_next.cast_mut();
                        (*cluster_pointer).p_next = partitioned_pointer.cast();
                    } else {
                        (*cluster_pointer).p_next = args.create_info.p_next.cast_mut();
                    }
                }
                args.create_info.p_next = cluster_pointer.cast_const().cast();
            };
            // SAFETY: the callback only adds extensions the physical device offers and their
            // feature structures; the features and limits are the caller's.
            unsafe {
                hal.open_with_callback(
                    desc.required_features,
                    &desc.required_limits,
                    &desc.memory_hints,
                    Some(Box::new(callback)),
                )
            }
            .map_err(|error| {
                tracing::warn!(%error, "no device for RTX Mega Geometry; creating the usual one");
            })
            .ok()?
        };
        // SAFETY: the device was opened from this adapter with `desc`'s features.
        match unsafe { adapter.create_device_from_hal::<Vulkan>(open, desc) } {
            Ok(device) => {
                tracing::info!(
                    partitioned,
                    "the Vulkan device carries RTX Mega Geometry's extensions"
                );
                Some(device)
            }
            Err(error) => {
                tracing::warn!(%error, "wgpu could not adopt the RTX Mega Geometry device");
                None
            }
        }
    }

    // --- The prototype -----------------------------------------------------------------------

    struct ClusterFns {
        get_sizes: GetClusterSizes,
        build: CmdBuildClusters,
    }

    struct PartitionedFns {
        get_sizes: GetPartitionedSizes,
        build: CmdBuildPartitioned,
    }

    /// Everything the prototype reaches of the device.
    struct Context {
        device: ash::Device,
        memory: vk::PhysicalDeviceMemoryProperties,
        timestamp_period: f64,
        scratch_alignment: u64,
        accel: ash::khr::acceleration_structure::Device,
        address: ash::khr::buffer_device_address::Device,
        cluster: Option<ClusterFns>,
        partitioned: Option<PartitionedFns>,
        properties: ClusterProperties,
    }

    impl Context {
        fn new(device: &wgpu::Device) -> Result<Self, String> {
            // SAFETY: the handles are cloned out and used only while the caller holds the
            // device, which keeps the Vulkan device alive.
            let hal = unsafe { device.as_hal::<Vulkan>() }
                .ok_or_else(|| "the device is not a Vulkan device".to_owned())?;
            let instance = hal.shared_instance().raw_instance().clone();
            let physical = hal.raw_physical_device();
            let raw = hal.raw_device().clone();
            let extensions = hal.enabled_device_extensions();
            let has = |name: &CStr| extensions.contains(&name);
            if !has(ash::khr::acceleration_structure::NAME)
                || !has(ash::khr::buffer_device_address::NAME)
            {
                return Err("the device was created without ray queries".into());
            }
            // SAFETY: the physical device belongs to the instance.
            let memory = unsafe { instance.get_physical_device_memory_properties(physical) };
            let mut accel_properties =
                vk::PhysicalDeviceAccelerationStructurePropertiesKHR::default();
            let mut properties =
                vk::PhysicalDeviceProperties2::default().push_next(&mut accel_properties);
            // SAFETY: the chain holds one live structure of an enabled extension.
            unsafe { instance.get_physical_device_properties2(physical, &mut properties) };
            let timestamp_period = f64::from(properties.properties.limits.timestamp_period);
            let scratch_alignment = u64::from(
                accel_properties
                    .min_acceleration_structure_scratch_offset_alignment
                    .max(1),
            );
            let load = |name: &CStr| {
                // SAFETY: the device is live and the name is a NUL-terminated command name.
                unsafe { instance.get_device_proc_addr(raw.handle(), name.as_ptr()) }
            };
            let cluster = if has(CLUSTER_EXTENSION) {
                match (
                    load(c"vkGetClusterAccelerationStructureBuildSizesNV"),
                    load(c"vkCmdBuildClusterAccelerationStructureIndirectNV"),
                ) {
                    // SAFETY: the loader returned these entry points for exactly these
                    // commands, whose signatures the types spell out.
                    (Some(get_sizes), Some(build)) => Some(unsafe {
                        ClusterFns {
                            get_sizes: std::mem::transmute::<
                                unsafe extern "system" fn(),
                                GetClusterSizes,
                            >(get_sizes),
                            build: std::mem::transmute::<
                                unsafe extern "system" fn(),
                                CmdBuildClusters,
                            >(build),
                        }
                    }),
                    _ => None,
                }
            } else {
                None
            };
            let partitioned = if has(PARTITIONED_EXTENSION) {
                match (
                    load(c"vkGetPartitionedAccelerationStructuresBuildSizesNV"),
                    load(c"vkCmdBuildPartitionedAccelerationStructuresNV"),
                ) {
                    // SAFETY: as above.
                    (Some(get_sizes), Some(build)) => Some(unsafe {
                        PartitionedFns {
                            get_sizes: std::mem::transmute::<
                                unsafe extern "system" fn(),
                                GetPartitionedSizes,
                            >(get_sizes),
                            build: std::mem::transmute::<
                                unsafe extern "system" fn(),
                                CmdBuildPartitioned,
                            >(build),
                        }
                    }),
                    _ => None,
                }
            } else {
                None
            };
            let properties = if cluster.is_some() {
                cluster_properties(&instance, physical)
            } else {
                ClusterProperties::default()
            };
            let accel = ash::khr::acceleration_structure::Device::new(&instance, &raw);
            let address = ash::khr::buffer_device_address::Device::new(&instance, &raw);
            drop(hal);
            Ok(Self {
                device: raw,
                memory,
                timestamp_period,
                scratch_alignment,
                accel,
                address,
                cluster,
                partitioned,
                properties,
            })
        }

        fn memory_type(&self, bits: u32, wanted: vk::MemoryPropertyFlags) -> Option<u32> {
            (0..self.memory.memory_type_count).find(|&index| {
                bits & (1 << index) != 0
                    && self.memory.memory_types[index as usize]
                        .property_flags
                        .contains(wanted)
            })
        }

        fn wgpu_buffer_address(&self, buffer: &wgpu::Buffer) -> Result<vk::DeviceAddress, String> {
            // SAFETY: the buffer is only read for its handle, which is used while the caller
            // holds the buffer.
            let hal = unsafe { buffer.as_hal::<Vulkan>() }
                .ok_or_else(|| "the buffer is not a Vulkan buffer".to_owned())?;
            // SAFETY: the handle is not destroyed here.
            let raw = unsafe { hal.raw_handle() };
            // SAFETY: the buffer was created with SHADER_DEVICE_ADDRESS (wgpu gives it to
            // every BLAS input buffer).
            Ok(unsafe {
                self.address
                    .get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(raw))
            })
        }
    }

    #[derive(Clone, Copy)]
    struct RawBuffer {
        buffer: vk::Buffer,
        memory: vk::DeviceMemory,
        size: u64,
        address: vk::DeviceAddress,
        mapped: *mut u8,
    }

    impl RawBuffer {
        /// The first address at or past the buffer's start aligned to `alignment`.
        fn aligned(&self, alignment: u64) -> vk::DeviceAddress {
            self.address.next_multiple_of(alignment.max(1))
        }

        fn write<T: Pod>(&self, data: &[T]) {
            let bytes: &[u8] = bytemuck::cast_slice(data);
            assert!(!self.mapped.is_null() && bytes.len() as u64 <= self.size);
            // SAFETY: the buffer is host-visible, coherent and mapped whole, and no GPU work
            // is using it while the host writes.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.mapped, bytes.len()) };
        }

        fn read<T: Pod>(&self, count: usize) -> Vec<T> {
            assert!(!self.mapped.is_null());
            let mut out = vec![T::zeroed(); count];
            let bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut out);
            assert!(bytes.len() as u64 <= self.size);
            // SAFETY: as for `write`, after the GPU work writing it has finished.
            unsafe { std::ptr::copy_nonoverlapping(self.mapped, bytes.as_mut_ptr(), bytes.len()) };
            out
        }
    }

    /// A buffer of `size` bytes (plus `slack` for aligning an address inside it) with a device
    /// address and its own dedicated allocation; host-visible, coherent and mapped whole where
    /// `host` asks, device-local otherwise. Nothing is left behind when it fails.
    fn create_buffer(
        ctx: &Context,
        size: u64,
        slack: u64,
        usage: vk::BufferUsageFlags,
        host: bool,
    ) -> Result<RawBuffer, String> {
        let device = &ctx.device;
        let size = (size + slack).max(16);
        let info = vk::BufferCreateInfo::default()
            .size(size)
            .usage(usage | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        // SAFETY: a plain buffer creation on a live device.
        let buffer = unsafe { device.create_buffer(&info, None) }
            .map_err(|error| format!("vkCreateBuffer({size}): {error}"))?;
        // SAFETY: the buffer was just created from this device.
        let requirements = unsafe { device.get_buffer_memory_requirements(buffer) };
        let wanted = if host {
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT
        } else {
            vk::MemoryPropertyFlags::DEVICE_LOCAL
        };
        let Some(memory_type) = ctx.memory_type(requirements.memory_type_bits, wanted) else {
            // SAFETY: nothing else holds the buffer.
            unsafe { device.destroy_buffer(buffer, None) };
            return Err(format!("no memory type with {wanted:?}"));
        };
        let mut flags =
            vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
        let allocate = vk::MemoryAllocateInfo::default()
            .allocation_size(requirements.size)
            .memory_type_index(memory_type)
            .push_next(&mut flags);
        // SAFETY: a dedicated allocation of a type the buffer accepts.
        let memory = match unsafe { device.allocate_memory(&allocate, None) } {
            Ok(memory) => memory,
            Err(error) => {
                // SAFETY: nothing else holds the buffer.
                unsafe { device.destroy_buffer(buffer, None) };
                return Err(format!("vkAllocateMemory({}): {error}", requirements.size));
            }
        };
        let fail = |message: String| {
            // SAFETY: nothing else holds the buffer or its memory yet.
            unsafe {
                device.destroy_buffer(buffer, None);
                device.free_memory(memory, None);
            }
            Err(message)
        };
        // SAFETY: the memory is fresh, large enough and of an accepted type.
        if let Err(error) = unsafe { device.bind_buffer_memory(buffer, memory, 0) } {
            return fail(format!("vkBindBufferMemory: {error}"));
        }
        let mapped = if host {
            // SAFETY: host-visible memory mapped whole, once.
            match unsafe {
                device.map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
            } {
                Ok(pointer) => pointer.cast::<u8>(),
                Err(error) => return fail(format!("vkMapMemory: {error}")),
            }
        } else {
            std::ptr::null_mut()
        };
        // SAFETY: the buffer is bound to memory allocated with DEVICE_ADDRESS.
        let address = unsafe {
            ctx.address
                .get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(buffer))
        };
        Ok(RawBuffer {
            buffer,
            memory,
            size,
            address,
            mapped,
        })
    }

    /// Destroys a buffer [`create_buffer`] made, once nothing on the GPU uses it any more.
    fn destroy_buffer(ctx: &Context, buffer: &RawBuffer) {
        // SAFETY: the caller has waited for every submission that used the buffer, and it was
        // made by `create_buffer` on this device and is destroyed once.
        unsafe {
            if !buffer.mapped.is_null() {
                ctx.device.unmap_memory(buffer.memory);
            }
            ctx.device.destroy_buffer(buffer.buffer, None);
            ctx.device.free_memory(buffer.memory, None);
        }
    }

    /// Every raw object a prototype run makes, destroyed together once the GPU is idle —
    /// including when a step fails part-way.
    struct Scope<'a> {
        ctx: &'a Context,
        wgpu_device: &'a wgpu::Device,
        buffers: Vec<RawBuffer>,
        structures: Vec<vk::AccelerationStructureKHR>,
        query_pools: Vec<vk::QueryPool>,
        pipelines: Vec<vk::Pipeline>,
        pipeline_layouts: Vec<vk::PipelineLayout>,
        set_layouts: Vec<vk::DescriptorSetLayout>,
        descriptor_pools: Vec<vk::DescriptorPool>,
        modules: Vec<vk::ShaderModule>,
    }

    impl Drop for Scope<'_> {
        fn drop(&mut self) {
            let _ = self.wgpu_device.poll(wgpu::PollType::wait_indefinitely());
            let device = &self.ctx.device;
            // SAFETY: the GPU has finished every submission that used these, and each was
            // created from this device and is destroyed once.
            unsafe {
                for &pool in &self.descriptor_pools {
                    device.destroy_descriptor_pool(pool, None);
                }
                for &pipeline in &self.pipelines {
                    device.destroy_pipeline(pipeline, None);
                }
                for &layout in &self.pipeline_layouts {
                    device.destroy_pipeline_layout(layout, None);
                }
                for &layout in &self.set_layouts {
                    device.destroy_descriptor_set_layout(layout, None);
                }
                for &module in &self.modules {
                    device.destroy_shader_module(module, None);
                }
                for &pool in &self.query_pools {
                    device.destroy_query_pool(pool, None);
                }
                for &structure in &self.structures {
                    self.ctx
                        .accel
                        .destroy_acceleration_structure(structure, None);
                }
            }
            for buffer in &self.buffers {
                destroy_buffer(self.ctx, buffer);
            }
        }
    }

    impl<'a> Scope<'a> {
        fn new(ctx: &'a Context, wgpu_device: &'a wgpu::Device) -> Self {
            Self {
                ctx,
                wgpu_device,
                buffers: Vec::new(),
                structures: Vec::new(),
                query_pools: Vec::new(),
                pipelines: Vec::new(),
                pipeline_layouts: Vec::new(),
                set_layouts: Vec::new(),
                descriptor_pools: Vec::new(),
                modules: Vec::new(),
            }
        }

        /// A buffer of `size` bytes (plus `slack` for aligning an address inside it) with a
        /// device address; host-visible and mapped where `host` asks, device-local otherwise.
        fn buffer(
            &mut self,
            size: u64,
            slack: u64,
            usage: vk::BufferUsageFlags,
            host: bool,
        ) -> Result<RawBuffer, String> {
            let raw = create_buffer(self.ctx, size, slack, usage, host)?;
            self.buffers.push(raw);
            Ok(raw)
        }

        fn timer(&mut self, count: u32) -> Result<Timer, String> {
            let info = vk::QueryPoolCreateInfo::default()
                .query_type(vk::QueryType::TIMESTAMP)
                .query_count(count);
            // SAFETY: a plain query pool creation.
            let pool = unsafe { self.ctx.device.create_query_pool(&info, None) }
                .map_err(|error| format!("vkCreateQueryPool: {error}"))?;
            self.query_pools.push(pool);
            Ok(Timer { pool, count })
        }

        /// The trace pipeline, its layout and a descriptor set binding `scene` (a TLAS handle,
        /// or a partitioned TLAS address), `rays` and `hits`.
        fn trace_pipeline(
            &mut self,
            scene: SceneBinding,
            rays: &RawBuffer,
            hits: &RawBuffer,
            ray_bytes: u64,
            hit_bytes: u64,
        ) -> Result<(vk::Pipeline, vk::PipelineLayout, vk::DescriptorSet), String> {
            let device = &self.ctx.device;
            let words = trace_spirv()?;
            // SAFETY: SPIR-V naga wrote and validated for this compute stage.
            let module = unsafe {
                device
                    .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)
            }
            .map_err(|error| format!("vkCreateShaderModule: {error}"))?;
            self.modules.push(module);
            let scene_type = match scene {
                SceneBinding::Tlas(_) => vk::DescriptorType::ACCELERATION_STRUCTURE_KHR,
                SceneBinding::Partitioned(_) => {
                    vk::DescriptorType::from_raw(DESCRIPTOR_TYPE_PARTITIONED)
                }
            };
            let bindings = [
                vk::DescriptorSetLayoutBinding::default()
                    .binding(0)
                    .descriptor_type(scene_type)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::COMPUTE),
                vk::DescriptorSetLayoutBinding::default()
                    .binding(1)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::COMPUTE),
                vk::DescriptorSetLayoutBinding::default()
                    .binding(2)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::COMPUTE),
            ];
            // SAFETY: plain object creation on a live device, each destroyed by the scope.
            let set_layout = unsafe {
                device.create_descriptor_set_layout(
                    &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                    None,
                )
            }
            .map_err(|error| format!("vkCreateDescriptorSetLayout: {error}"))?;
            self.set_layouts.push(set_layout);
            let set_layouts = [set_layout];
            // SAFETY: as above.
            let layout = unsafe {
                device.create_pipeline_layout(
                    &vk::PipelineLayoutCreateInfo::default().set_layouts(&set_layouts),
                    None,
                )
            }
            .map_err(|error| format!("vkCreatePipelineLayout: {error}"))?;
            self.pipeline_layouts.push(layout);
            let stage = vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::COMPUTE)
                .module(module)
                .name(c"main");
            let info = vk::ComputePipelineCreateInfo::default()
                .stage(stage)
                .layout(layout);
            // SAFETY: as above.
            let pipeline = unsafe {
                device.create_compute_pipelines(vk::PipelineCache::null(), &[info], None)
            }
            .map_err(|(_, error)| format!("vkCreateComputePipelines: {error}"))?[0];
            self.pipelines.push(pipeline);
            let sizes = [
                vk::DescriptorPoolSize::default()
                    .ty(scene_type)
                    .descriptor_count(1),
                vk::DescriptorPoolSize::default()
                    .ty(vk::DescriptorType::STORAGE_BUFFER)
                    .descriptor_count(2),
            ];
            // SAFETY: as above.
            let pool = unsafe {
                device.create_descriptor_pool(
                    &vk::DescriptorPoolCreateInfo::default()
                        .max_sets(1)
                        .pool_sizes(&sizes),
                    None,
                )
            }
            .map_err(|error| format!("vkCreateDescriptorPool: {error}"))?;
            self.descriptor_pools.push(pool);
            // SAFETY: one set from a pool made for exactly one.
            let set = unsafe {
                device.allocate_descriptor_sets(
                    &vk::DescriptorSetAllocateInfo::default()
                        .descriptor_pool(pool)
                        .set_layouts(&set_layouts),
                )
            }
            .map_err(|error| format!("vkAllocateDescriptorSets: {error}"))?[0];

            let ray_info = [vk::DescriptorBufferInfo::default()
                .buffer(rays.buffer)
                .offset(0)
                .range(ray_bytes)];
            let hit_info = [vk::DescriptorBufferInfo::default()
                .buffer(hits.buffer)
                .offset(0)
                .range(hit_bytes)];
            let tlas_handles;
            let mut tlas_write = vk::WriteDescriptorSetAccelerationStructureKHR::default();
            let partitioned_addresses;
            let mut partitioned_write = WriteDescriptorSetPartitioned {
                s_type: structure(ST_WRITE_DESCRIPTOR_SET_PARTITIONED),
                p_next: std::ptr::null_mut(),
                acceleration_structure_count: 1,
                p_acceleration_structures: std::ptr::null(),
            };
            let mut scene_write = vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(0)
                .descriptor_type(scene_type);
            match scene {
                SceneBinding::Tlas(handle) => {
                    tlas_handles = [handle];
                    tlas_write = tlas_write.acceleration_structures(&tlas_handles);
                    scene_write.p_next = (&raw const tlas_write).cast();
                }
                SceneBinding::Partitioned(address) => {
                    partitioned_addresses = [address];
                    partitioned_write.p_acceleration_structures = partitioned_addresses.as_ptr();
                    scene_write.p_next = (&raw const partitioned_write).cast();
                }
            }
            scene_write.descriptor_count = 1;
            let writes = [
                scene_write,
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(1)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&ray_info),
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(2)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(&hit_info),
            ];
            // SAFETY: every write names live objects, and the scene write's chained structure
            // outlives the call.
            unsafe { device.update_descriptor_sets(&writes, &[]) };
            Ok((pipeline, layout, set))
        }
    }

    #[derive(Clone, Copy)]
    enum SceneBinding {
        Tlas(vk::AccelerationStructureKHR),
        Partitioned(vk::DeviceAddress),
    }

    struct Timer {
        pool: vk::QueryPool,
        count: u32,
    }

    impl Timer {
        fn reset(&self, ctx: &Context, cmd: vk::CommandBuffer) {
            // SAFETY: recording into an open command buffer, outside any pass.
            unsafe {
                ctx.device
                    .cmd_reset_query_pool(cmd, self.pool, 0, self.count)
            };
        }

        /// A timestamp once everything recorded before it has finished.
        fn stamp(&self, ctx: &Context, cmd: vk::CommandBuffer, index: u32) {
            barrier(ctx, cmd);
            // SAFETY: as above; the query was reset in this command buffer.
            unsafe {
                ctx.device.cmd_write_timestamp(
                    cmd,
                    vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                    self.pool,
                    index,
                )
            };
        }

        fn read(&self, ctx: &Context) -> Result<Vec<u64>, String> {
            let mut values = vec![0u64; self.count as usize];
            // SAFETY: every query was written by work that has finished.
            unsafe {
                ctx.device.get_query_pool_results(
                    self.pool,
                    0,
                    &mut values,
                    vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
                )
            }
            .map_err(|error| format!("vkGetQueryPoolResults: {error}"))?;
            Ok(values)
        }

        fn ms(ctx: &Context, values: &[u64], from: usize, to: usize) -> f64 {
            values[to].saturating_sub(values[from]) as f64 * ctx.timestamp_period / 1.0e6
        }
    }

    /// Every write before it visible to every read and write after it, in any stage. Heavy, and
    /// what a prototype that measures one step at a time wants.
    fn barrier(ctx: &Context, cmd: vk::CommandBuffer) {
        let memory = vk::MemoryBarrier::default()
            .src_access_mask(vk::AccessFlags::MEMORY_WRITE)
            .dst_access_mask(vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE);
        // SAFETY: recording into an open command buffer, outside any pass.
        unsafe {
            ctx.device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::ALL_COMMANDS,
                vk::PipelineStageFlags::ALL_COMMANDS,
                vk::DependencyFlags::empty(),
                &[memory],
                &[],
                &[],
            )
        };
    }

    /// Device writes made visible to the host, for the readbacks.
    fn host_barrier(ctx: &Context, cmd: vk::CommandBuffer) {
        let memory = vk::MemoryBarrier::default()
            .src_access_mask(vk::AccessFlags::MEMORY_WRITE)
            .dst_access_mask(vk::AccessFlags::HOST_READ);
        // SAFETY: as for `barrier`.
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

    /// Records `record` into a fresh wgpu encoder's Vulkan command buffer (the encoder used
    /// only raw, as wgpu 30 requires), submits it and waits for it.
    fn submit(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        record: impl FnOnce(vk::CommandBuffer),
    ) -> Result<(), String> {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ackee mega geometry"),
        });
        // SAFETY: the encoder is fresh and used only raw; its command buffer is open, is not
        // ended here, and the recorded commands name objects that outlive the submission (the
        // caller's scope waits for the GPU before freeing them).
        let recorded = unsafe {
            encoder.as_hal_mut::<Vulkan, _, _>(|encoder| {
                encoder.map(|encoder| record(encoder.raw_handle()))
            })
        };
        recorded.ok_or_else(|| "the encoder is not a Vulkan encoder".to_owned())?;
        queue.submit([encoder.finish()]);
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| format!("waiting for the GPU: {error}"))?;
        Ok(())
    }

    fn trace_spirv() -> Result<Vec<u32>, String> {
        use wgpu::naga;
        let module = naga::front::wgsl::parse_str(super::TRACE_WGSL)
            .map_err(|error| format!("the trace shader: {error}"))?;
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .map_err(|error| format!("the trace shader: {error:?}"))?;
        let options = naga::back::spv::Options::default();
        let pipeline = naga::back::spv::PipelineOptions {
            shader_stage: naga::ShaderStage::Compute,
            entry_point: "main".into(),
        };
        naga::back::spv::write_vec(&module, &info, &options, Some(&pipeline))
            .map_err(|error| format!("the trace shader's SPIR-V: {error}"))
    }

    fn get_cluster_sizes(
        ctx: &Context,
        fns: &ClusterFns,
        input: &ClusterInputInfo,
    ) -> vk::AccelerationStructureBuildSizesInfoKHR<'static> {
        let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
        // SAFETY: the input and whatever its `op_input` points to are live for the call.
        unsafe { (fns.get_sizes)(ctx.device.handle(), input, &mut sizes) };
        sizes
    }

    /// What building the BLAS produced, before a top level is put over it.
    struct Bottom {
        blas_address: vk::DeviceAddress,
        report: Report,
    }

    pub(super) fn trace_clusters(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        geometry: &VirtualGeometry,
        clusters: &[u32],
        rays: &[Ray],
        top: TopLevel,
    ) -> Result<Report, String> {
        let ctx = Context::new(device)?;
        let fns = ctx.cluster.as_ref().ok_or_else(|| {
            format!(
                "{} is not enabled on this device (allow_mega_geometry before creating it?)",
                CLUSTER_EXTENSION.to_string_lossy()
            )
        })?;
        if clusters.is_empty() {
            return Err("no clusters to build".into());
        }
        let mut scope = Scope::new(&ctx, device);
        let bottom = build_cluster_blas(&mut scope, device, queue, fns, geometry, clusters)?;
        finish_trace(&mut scope, device, queue, bottom, rays, top)
    }

    fn build_cluster_blas(
        scope: &mut Scope<'_>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        fns: &ClusterFns,
        geometry: &VirtualGeometry,
        clusters: &[u32],
    ) -> Result<Bottom, String> {
        let ctx = scope.ctx;
        let properties = ctx.properties;
        let count = clusters.len() as u32;
        if u64::from(count) > u64::from(properties.max_cluster_geometry_index) + 1 {
            return Err(format!(
                "{count} clusters is past the geometry index limit ({})",
                properties.max_cluster_geometry_index
            ));
        }

        // The pages, laid into one buffer as virtual geometry's resident buffer lays them (a
        // page to a slot of PAGE_BYTES), in a wgpu buffer: BLAS_INPUT is what gives it a device
        // address, which is all the streamer's buffer would need to feed these builds.
        let page_bytes = crate::virtual_geometry::PAGE_BYTES;
        let pages = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee mega geometry pages"),
            size: (geometry.pages.len() as u64 * page_bytes).max(page_bytes),
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::BLAS_INPUT,
            mapped_at_creation: false,
        });
        for (index, page) in geometry.pages.iter().enumerate() {
            queue.write_buffer(
                &pages,
                index as u64 * page_bytes,
                bytemuck::cast_slice(&page.words),
            );
        }
        let pages_address = ctx.wgpu_buffer_address(&pages)?;

        // One build description per cluster, pointing straight into its page: 56-byte vertices
        // (position first) and one-byte local indices packed four to a word, which is the
        // layout the CLAS build reads as an 8-bit index buffer.
        let mut infos = Vec::with_capacity(clusters.len());
        let (mut total_triangles, mut total_vertices) = (0u32, 0u32);
        let (mut max_triangles, mut max_vertices) = (0u32, 0u32);
        for (slot, &index) in clusters.iter().enumerate() {
            let cluster = geometry
                .clusters
                .get(index as usize)
                .ok_or_else(|| format!("cluster {index} is not in the DAG"))?;
            if cluster.triangle_count > properties.max_triangles_per_cluster
                || cluster.vertex_count > properties.max_vertices_per_cluster
            {
                return Err(format!(
                    "cluster {index} ({} triangles, {} vertices) is past the driver's limits",
                    cluster.triangle_count, cluster.vertex_count
                ));
            }
            let page = pages_address + u64::from(cluster.page) * page_bytes;
            infos.push(BuildTriangleClusterInfo {
                cluster_id: index,
                cluster_flags: 0,
                packed: cluster.triangle_count
                    | (cluster.vertex_count << 9)
                    | (INDEX_FORMAT_8BIT << 24),
                geometry: (slot as u32 & 0x00ff_ffff)
                    | ((GEOMETRY_OPAQUE | GEOMETRY_CULL_DISABLE) << 29),
                index_buffer_stride: 0,
                vertex_buffer_stride: (ackee_geometry::VERTEX_FLOATS * 4) as u16,
                geometry_index_and_flags_buffer_stride: 0,
                opacity_micromap_index_buffer_stride: 0,
                index_buffer: page + u64::from(cluster.triangle_offset) * 4,
                vertex_buffer: page + u64::from(cluster.vertex_offset) * 4,
                geometry_index_and_flags_buffer: 0,
                opacity_micromap_array: 0,
                opacity_micromap_index_buffer: 0,
            });
            total_triangles += cluster.triangle_count;
            total_vertices += cluster.vertex_count;
            max_triangles = max_triangles.max(cluster.triangle_count);
            max_vertices = max_vertices.max(cluster.vertex_count);
        }

        let mut triangle_input = TriangleClusterInput {
            s_type: structure(ST_TRIANGLE_CLUSTER_INPUT),
            p_next: std::ptr::null_mut(),
            vertex_format: vk::Format::R32G32B32_SFLOAT,
            max_geometry_index_value: count - 1,
            max_cluster_unique_geometry_count: 1,
            max_cluster_triangle_count: max_triangles,
            max_cluster_vertex_count: max_vertices,
            max_total_triangle_count: total_triangles,
            max_total_vertex_count: total_vertices,
            min_position_truncate_bit_count: 0,
        };
        let clas_input = ClusterInputInfo {
            s_type: structure(ST_CLUSTER_INPUT_INFO),
            p_next: std::ptr::null_mut(),
            max_acceleration_structure_count: count,
            flags: vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE,
            op_type: OP_TYPE_BUILD_TRIANGLE_CLUSTER,
            op_mode: OP_MODE_IMPLICIT_DESTINATIONS,
            op_input: (&raw mut triangle_input).cast(),
        };
        let clas_sizes = get_cluster_sizes(ctx, fns, &clas_input);

        let mut bottom_input = ClustersBottomLevelInput {
            s_type: structure(ST_CLUSTERS_BOTTOM_LEVEL_INPUT),
            p_next: std::ptr::null_mut(),
            max_total_cluster_count: count,
            max_cluster_count_per_acceleration_structure: count,
        };
        let blas_input = ClusterInputInfo {
            s_type: structure(ST_CLUSTER_INPUT_INFO),
            p_next: std::ptr::null_mut(),
            max_acceleration_structure_count: 1,
            flags: vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE,
            op_type: OP_TYPE_BUILD_CLUSTERS_BOTTOM_LEVEL,
            op_mode: OP_MODE_IMPLICIT_DESTINATIONS,
            op_input: (&raw mut bottom_input).cast(),
        };
        let blas_sizes = get_cluster_sizes(ctx, fns, &blas_input);

        let storage = vk::BufferUsageFlags::ACCELERATION_STRUCTURE_STORAGE_KHR;
        let input = vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR
            | vk::BufferUsageFlags::STORAGE_BUFFER;
        let clas_alignment = u64::from(properties.cluster_byte_alignment.max(1));
        let blas_alignment = u64::from(properties.cluster_bottom_level_byte_alignment.max(1));
        let scratch_alignment = u64::from(properties.cluster_scratch_byte_alignment.max(1));
        let scratch_size = clas_sizes
            .build_scratch_size
            .max(blas_sizes.build_scratch_size);

        let clas_data = scope.buffer(
            clas_sizes.acceleration_structure_size,
            clas_alignment,
            storage,
            false,
        )?;
        let blas_data = scope.buffer(
            blas_sizes.acceleration_structure_size,
            blas_alignment,
            storage,
            false,
        )?;
        let scratch = scope.buffer(
            scratch_size,
            scratch_alignment,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            false,
        )?;
        let src_infos = scope.buffer(u64::from(count) * 64, 0, input, true)?;
        src_infos.write(&infos);
        // The CLAS addresses the build writes, which the BLAS build reads as its references.
        let clas_addresses = scope.buffer(u64::from(count) * 8, 0, input, true)?;
        let clas_sizes_out = scope.buffer(u64::from(count) * 4, 0, input, true)?;
        let blas_info = scope.buffer(16, 0, input, true)?;
        blas_info.write(&[BuildClustersBottomLevelInfo {
            cluster_references_count: count,
            cluster_references_stride: 8,
            cluster_references: clas_addresses.address,
        }]);
        let blas_address_out = scope.buffer(8, 0, input, true)?;
        let blas_size_out = scope.buffer(4, 0, input, true)?;

        let clas_commands = ClusterCommandsInfo {
            s_type: structure(ST_CLUSTER_COMMANDS_INFO),
            p_next: std::ptr::null_mut(),
            input: ClusterInputInfo { ..clas_input },
            dst_implicit_data: clas_data.aligned(clas_alignment),
            scratch_data: scratch.aligned(scratch_alignment),
            dst_addresses_array: vk::StridedDeviceAddressRegionKHR {
                device_address: clas_addresses.address,
                stride: 8,
                size: u64::from(count) * 8,
            },
            dst_sizes_array: vk::StridedDeviceAddressRegionKHR {
                device_address: clas_sizes_out.address,
                stride: 4,
                size: u64::from(count) * 4,
            },
            src_infos_array: vk::StridedDeviceAddressRegionKHR {
                device_address: src_infos.address,
                stride: 64,
                size: u64::from(count) * 64,
            },
            src_infos_count: 0,
            address_resolution_flags: 0,
        };
        let blas_commands = ClusterCommandsInfo {
            s_type: structure(ST_CLUSTER_COMMANDS_INFO),
            p_next: std::ptr::null_mut(),
            input: ClusterInputInfo { ..blas_input },
            dst_implicit_data: blas_data.aligned(blas_alignment),
            scratch_data: scratch.aligned(scratch_alignment),
            dst_addresses_array: vk::StridedDeviceAddressRegionKHR {
                device_address: blas_address_out.address,
                stride: 8,
                size: 8,
            },
            dst_sizes_array: vk::StridedDeviceAddressRegionKHR {
                device_address: blas_size_out.address,
                stride: 4,
                size: 4,
            },
            src_infos_array: vk::StridedDeviceAddressRegionKHR {
                device_address: blas_info.address,
                stride: 16,
                size: 16,
            },
            src_infos_count: 0,
            address_resolution_flags: 0,
        };

        // Built twice, and the second one timed: the first pays for whatever the driver does
        // the first time it sees a build.
        let timer = scope.timer(6)?;
        submit(device, queue, |cmd| {
            timer.reset(ctx, cmd);
            for run in 0..2u32 {
                timer.stamp(ctx, cmd, run * 3);
                // SAFETY: every address in the command info is a live buffer of the usage
                // and size the build asks for, and the chained inputs outlive the call.
                unsafe { (fns.build)(cmd, &clas_commands) };
                timer.stamp(ctx, cmd, run * 3 + 1);
                // SAFETY: as above; the CLAS it references were built just before, with a
                // barrier between.
                unsafe { (fns.build)(cmd, &blas_commands) };
                timer.stamp(ctx, cmd, run * 3 + 2);
            }
            host_barrier(ctx, cmd);
        })?;
        drop(pages);
        let stamps = timer.read(ctx)?;
        let blas_address = blas_address_out.read::<u64>(1)[0];
        if blas_address == 0 {
            return Err("the cluster BLAS build reported no address".into());
        }
        let clas_bytes: u64 = clas_sizes_out
            .read::<u32>(count as usize)
            .iter()
            .map(|&size| u64::from(size))
            .sum();
        let blas_bytes = u64::from(blas_size_out.read::<u32>(1)[0]);
        Ok(Bottom {
            blas_address,
            report: Report {
                path: "cluster BLAS (CLAS from virtual geometry pages)".into(),
                triangles: u64::from(total_triangles),
                clusters: count,
                clas_build_ms: Timer::ms(ctx, &stamps, 3, 4),
                blas_build_ms: Timer::ms(ctx, &stamps, 4, 5),
                clas_bytes,
                clas_reserved_bytes: clas_sizes.acceleration_structure_size,
                blas_bytes,
                scratch_bytes: scratch_size,
                ..Report::default()
            },
        })
    }

    /// `VkPhysicalDeviceClusterAccelerationStructurePropertiesNV`, read from a physical device
    /// that offers the extension.
    fn cluster_properties(
        instance: &ash::Instance,
        physical: vk::PhysicalDevice,
    ) -> ClusterProperties {
        let mut raw = ClusterPropertiesRaw {
            s_type: structure(ST_CLUSTER_PROPERTIES),
            p_next: std::ptr::null_mut(),
            max_vertices_per_cluster: 0,
            max_triangles_per_cluster: 0,
            cluster_scratch_byte_alignment: 0,
            cluster_byte_alignment: 0,
            cluster_template_byte_alignment: 0,
            cluster_bottom_level_byte_alignment: 0,
            cluster_template_bounds_byte_alignment: 0,
            max_cluster_geometry_index: 0,
        };
        let mut properties = vk::PhysicalDeviceProperties2 {
            p_next: (&raw mut raw).cast(),
            ..Default::default()
        };
        // SAFETY: the physical device offers the extension, so its structure may be chained.
        unsafe { instance.get_physical_device_properties2(physical, &mut properties) };
        ClusterProperties {
            max_vertices_per_cluster: raw.max_vertices_per_cluster,
            max_triangles_per_cluster: raw.max_triangles_per_cluster,
            cluster_scratch_byte_alignment: raw.cluster_scratch_byte_alignment,
            cluster_byte_alignment: raw.cluster_byte_alignment,
            cluster_template_byte_alignment: raw.cluster_template_byte_alignment,
            cluster_bottom_level_byte_alignment: raw.cluster_bottom_level_byte_alignment,
            cluster_template_bounds_byte_alignment: raw.cluster_template_bounds_byte_alignment,
            max_cluster_geometry_index: raw.max_cluster_geometry_index,
        }
    }

    pub(super) fn trace_triangles(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: &Mesh,
        rays: &[Ray],
        top: TopLevel,
    ) -> Result<Report, String> {
        let ctx = Context::new(device)?;
        let mut scope = Scope::new(&ctx, device);
        let bottom = build_triangle_blas(&mut scope, device, queue, mesh)?;
        finish_trace(&mut scope, device, queue, bottom, rays, top)
    }

    fn build_triangle_blas(
        scope: &mut Scope<'_>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: &Mesh,
    ) -> Result<Bottom, String> {
        let ctx = scope.ctx;
        let triangles = mesh.triangle_count() as u32;
        if triangles == 0 {
            return Err("the mesh has no triangles".into());
        }
        // Vertices and indices as the geometry arena holds them, in wgpu buffers made the way
        // the arena's are (BLAS_INPUT).
        let floats: Vec<f32> = mesh.vertices.iter().flat_map(|v| v.to_floats()).collect();
        let usage = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::BLAS_INPUT;
        let vertices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee mega geometry vertices"),
            size: (floats.len() as u64 * 4).next_multiple_of(4),
            usage,
            mapped_at_creation: false,
        });
        queue.write_buffer(&vertices, 0, bytemuck::cast_slice(&floats));
        let indices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee mega geometry indices"),
            size: mesh.indices.len() as u64 * 4,
            usage,
            mapped_at_creation: false,
        });
        queue.write_buffer(&indices, 0, bytemuck::cast_slice(&mesh.indices));
        let vertex_address = ctx.wgpu_buffer_address(&vertices)?;
        let index_address = ctx.wgpu_buffer_address(&indices)?;

        let triangles_data = vk::AccelerationStructureGeometryTrianglesDataKHR::default()
            .vertex_format(vk::Format::R32G32B32_SFLOAT)
            .vertex_data(vk::DeviceOrHostAddressConstKHR {
                device_address: vertex_address,
            })
            .vertex_stride((ackee_geometry::VERTEX_FLOATS * 4) as u64)
            .max_vertex(mesh.vertices.len().saturating_sub(1) as u32)
            .index_type(vk::IndexType::UINT32)
            .index_data(vk::DeviceOrHostAddressConstKHR {
                device_address: index_address,
            });
        let geometries = [vk::AccelerationStructureGeometryKHR::default()
            .geometry_type(vk::GeometryTypeKHR::TRIANGLES)
            .geometry(vk::AccelerationStructureGeometryDataKHR {
                triangles: triangles_data,
            })
            .flags(vk::GeometryFlagsKHR::OPAQUE)];
        let mut build = vk::AccelerationStructureBuildGeometryInfoKHR::default()
            .ty(vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL)
            .flags(vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE)
            .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
            .geometries(&geometries);
        let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
        // SAFETY: the build info describes one triangle geometry, counted below.
        unsafe {
            ctx.accel.get_acceleration_structure_build_sizes(
                vk::AccelerationStructureBuildTypeKHR::DEVICE,
                &build,
                &[triangles],
                &mut sizes,
            )
        };
        let storage = scope.buffer(
            sizes.acceleration_structure_size,
            0,
            vk::BufferUsageFlags::ACCELERATION_STRUCTURE_STORAGE_KHR,
            false,
        )?;
        let scratch = scope.buffer(
            sizes.build_scratch_size,
            ctx.scratch_alignment,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            false,
        )?;
        let blas = create_structure(
            scope,
            &storage,
            sizes.acceleration_structure_size,
            vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL,
        )?;
        build = build
            .dst_acceleration_structure(blas)
            .scratch_data(vk::DeviceOrHostAddressKHR {
                device_address: scratch.aligned(ctx.scratch_alignment),
            });
        let ranges =
            [vk::AccelerationStructureBuildRangeInfoKHR::default().primitive_count(triangles)];
        let timer = scope.timer(4)?;
        submit(device, queue, |cmd| {
            timer.reset(ctx, cmd);
            for run in 0..2u32 {
                timer.stamp(ctx, cmd, run * 2);
                // SAFETY: the inputs, destination and scratch are live and sized by the query
                // above.
                unsafe {
                    ctx.accel
                        .cmd_build_acceleration_structures(cmd, &[build], &[&ranges])
                };
                timer.stamp(ctx, cmd, run * 2 + 1);
            }
        })?;
        drop((vertices, indices));
        let stamps = timer.read(ctx)?;
        // SAFETY: the structure is live.
        let blas_address = unsafe {
            ctx.accel.get_acceleration_structure_device_address(
                &vk::AccelerationStructureDeviceAddressInfoKHR::default()
                    .acceleration_structure(blas),
            )
        };
        Ok(Bottom {
            blas_address,
            report: Report {
                path: "triangle BLAS (the ray scene's path)".into(),
                triangles: u64::from(triangles),
                blas_build_ms: Timer::ms(ctx, &stamps, 2, 3),
                blas_bytes: sizes.acceleration_structure_size,
                scratch_bytes: sizes.build_scratch_size,
                ..Report::default()
            },
        })
    }

    fn create_structure(
        scope: &mut Scope<'_>,
        storage: &RawBuffer,
        size: u64,
        ty: vk::AccelerationStructureTypeKHR,
    ) -> Result<vk::AccelerationStructureKHR, String> {
        let info = vk::AccelerationStructureCreateInfoKHR::default()
            .buffer(storage.buffer)
            .offset(0)
            .size(size)
            .ty(ty);
        // SAFETY: the buffer has ACCELERATION_STRUCTURE_STORAGE usage and `size` bytes.
        let structure = unsafe { scope.ctx.accel.create_acceleration_structure(&info, None) }
            .map_err(|error| format!("vkCreateAccelerationStructureKHR: {error}"))?;
        scope.structures.push(structure);
        Ok(structure)
    }

    /// Puts a top level over `bottom`'s BLAS, traces `rays` against it and fills in the rest
    /// of the report.
    fn finish_trace(
        scope: &mut Scope<'_>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bottom: Bottom,
        rays: &[Ray],
        top: TopLevel,
    ) -> Result<Report, String> {
        let ctx = scope.ctx;
        let mut report = bottom.report;
        if rays.is_empty() {
            return Ok(report);
        }
        let ray_bytes = rays.len() as u64 * size_of::<Ray>() as u64;
        let hit_bytes = rays.len() as u64 * size_of::<Hit>() as u64;
        let staging = scope.buffer(ray_bytes, 0, vk::BufferUsageFlags::TRANSFER_SRC, true)?;
        staging.write(rays);
        let ray_buffer = scope.buffer(
            ray_bytes,
            0,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            false,
        )?;
        let hit_buffer = scope.buffer(
            hit_bytes,
            0,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_SRC,
            false,
        )?;
        let readback = scope.buffer(hit_bytes, 0, vk::BufferUsageFlags::TRANSFER_DST, true)?;
        let input = vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR
            | vk::BufferUsageFlags::STORAGE_BUFFER;

        // The top level's build, recorded by `build_top` into the trace's command buffer.
        let build_top: Box<dyn Fn(vk::CommandBuffer) + '_>;
        let scene;
        match top {
            TopLevel::Tlas => {
                let instances = scope.buffer(64, 0, input, true)?;
                instances.write(&[Instance {
                    transform: IDENTITY,
                    custom_index_and_mask: 0xff << 24,
                    sbt_offset_and_flags:
                        (vk::GeometryInstanceFlagsKHR::TRIANGLE_FACING_CULL_DISABLE.as_raw()) << 24,
                    acceleration_structure_reference: bottom.blas_address,
                }]);
                let geometries = [vk::AccelerationStructureGeometryKHR::default()
                    .geometry_type(vk::GeometryTypeKHR::INSTANCES)
                    .geometry(vk::AccelerationStructureGeometryDataKHR {
                        instances: vk::AccelerationStructureGeometryInstancesDataKHR::default()
                            .array_of_pointers(false)
                            .data(vk::DeviceOrHostAddressConstKHR {
                                device_address: instances.address,
                            }),
                    })];
                let build = vk::AccelerationStructureBuildGeometryInfoKHR::default()
                    .ty(vk::AccelerationStructureTypeKHR::TOP_LEVEL)
                    .flags(vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_BUILD)
                    .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
                    .geometries(&geometries);
                let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
                // SAFETY: one instance geometry, counted.
                unsafe {
                    ctx.accel.get_acceleration_structure_build_sizes(
                        vk::AccelerationStructureBuildTypeKHR::DEVICE,
                        &build,
                        &[1],
                        &mut sizes,
                    )
                };
                let storage = scope.buffer(
                    sizes.acceleration_structure_size,
                    0,
                    vk::BufferUsageFlags::ACCELERATION_STRUCTURE_STORAGE_KHR,
                    false,
                )?;
                let scratch = scope.buffer(
                    sizes.build_scratch_size,
                    ctx.scratch_alignment,
                    vk::BufferUsageFlags::STORAGE_BUFFER,
                    false,
                )?;
                let tlas = create_structure(
                    scope,
                    &storage,
                    sizes.acceleration_structure_size,
                    vk::AccelerationStructureTypeKHR::TOP_LEVEL,
                )?;
                report.top_bytes = sizes.acceleration_structure_size;
                report.scratch_bytes = report.scratch_bytes.max(sizes.build_scratch_size);
                let scratch_address = scratch.aligned(ctx.scratch_alignment);
                let instance_address = instances.address;
                scene = SceneBinding::Tlas(tlas);
                build_top = Box::new(move |cmd| {
                    let geometries = [vk::AccelerationStructureGeometryKHR::default()
                        .geometry_type(vk::GeometryTypeKHR::INSTANCES)
                        .geometry(vk::AccelerationStructureGeometryDataKHR {
                            instances: vk::AccelerationStructureGeometryInstancesDataKHR::default()
                                .array_of_pointers(false)
                                .data(vk::DeviceOrHostAddressConstKHR {
                                    device_address: instance_address,
                                }),
                        })];
                    let build = vk::AccelerationStructureBuildGeometryInfoKHR::default()
                        .ty(vk::AccelerationStructureTypeKHR::TOP_LEVEL)
                        .flags(vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_BUILD)
                        .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
                        .geometries(&geometries)
                        .dst_acceleration_structure(tlas)
                        .scratch_data(vk::DeviceOrHostAddressKHR {
                            device_address: scratch_address,
                        });
                    let ranges = [
                        vk::AccelerationStructureBuildRangeInfoKHR::default().primitive_count(1)
                    ];
                    // SAFETY: instances, destination and scratch are live and sized by the
                    // query; the BLAS the instance names was built in an earlier submission.
                    unsafe {
                        ctx.accel
                            .cmd_build_acceleration_structures(cmd, &[build], &[&ranges])
                    };
                });
            }
            TopLevel::Partitioned => {
                let fns = ctx.partitioned.as_ref().ok_or_else(|| {
                    format!(
                        "{} is not enabled on this device",
                        PARTITIONED_EXTENSION.to_string_lossy()
                    )
                })?;
                let input_desc = PartitionedInstancesInput {
                    s_type: structure(ST_PARTITIONED_INSTANCES_INPUT),
                    p_next: std::ptr::null_mut(),
                    flags: vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE,
                    instance_count: 1,
                    max_instance_per_partition_count: 1,
                    partition_count: 1,
                    max_instance_in_global_partition_count: 0,
                };
                let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
                // SAFETY: the input is live for the call.
                unsafe { (fns.get_sizes)(ctx.device.handle(), &input_desc, &mut sizes) };
                let storage = scope.buffer(
                    sizes.acceleration_structure_size,
                    PARTITIONED_ALIGNMENT,
                    vk::BufferUsageFlags::ACCELERATION_STRUCTURE_STORAGE_KHR,
                    false,
                )?;
                let scratch = scope.buffer(
                    sizes.build_scratch_size,
                    PARTITIONED_ALIGNMENT,
                    vk::BufferUsageFlags::STORAGE_BUFFER,
                    false,
                )?;
                let write = scope.buffer(104, 0, input, true)?;
                write.write(&[PartitionedWriteInstance {
                    transform: IDENTITY,
                    explicit_aabb: [0.0; 6],
                    instance_id: 0,
                    instance_mask: 0xff,
                    instance_contribution_to_hit_group_index: 0,
                    instance_flags: PARTITIONED_INSTANCE_CULL_DISABLE,
                    instance_index: 0,
                    partition_index: 0,
                    acceleration_structure: bottom.blas_address,
                }]);
                let commands = scope.buffer(24, 0, input, true)?;
                commands.write(&[PartitionedCommand {
                    op_type: PARTITIONED_OP_WRITE_INSTANCE,
                    arg_count: 1,
                    arg_data_start: write.address,
                    arg_data_stride: 104,
                }]);
                let command_count = scope.buffer(4, 0, input, true)?;
                command_count.write(&[1u32]);
                report.top_bytes = sizes.acceleration_structure_size;
                report.scratch_bytes = report.scratch_bytes.max(sizes.build_scratch_size);
                let destination = storage.aligned(PARTITIONED_ALIGNMENT);
                let info = BuildPartitionedInfo {
                    s_type: structure(ST_BUILD_PARTITIONED_INFO),
                    p_next: std::ptr::null_mut(),
                    input: PartitionedInstancesInput { ..input_desc },
                    src_acceleration_structure_data: 0,
                    dst_acceleration_structure_data: destination,
                    scratch_data: scratch.aligned(PARTITIONED_ALIGNMENT),
                    src_infos: commands.address,
                    src_infos_count: command_count.address,
                };
                let build = fns.build;
                scene = SceneBinding::Partitioned(destination);
                build_top = Box::new(move |cmd| {
                    // SAFETY: every address is a live buffer of the usage and alignment the
                    // build asks for; the BLAS the instance names was built earlier.
                    unsafe { build(cmd, &info) };
                });
            }
        }

        let (pipeline, layout, set) =
            scope.trace_pipeline(scene, &ray_buffer, &hit_buffer, ray_bytes, hit_bytes)?;
        let groups = (rays.len() as u32).div_ceil(64);
        let timer = scope.timer(8)?;
        submit(device, queue, |cmd| {
            timer.reset(ctx, cmd);
            let region = [vk::BufferCopy::default().size(ray_bytes)];
            // SAFETY: both buffers are live and `ray_bytes` long.
            unsafe {
                ctx.device
                    .cmd_copy_buffer(cmd, staging.buffer, ray_buffer.buffer, &region)
            };
            for run in 0..2u32 {
                timer.stamp(ctx, cmd, run * 4);
                build_top(cmd);
                timer.stamp(ctx, cmd, run * 4 + 1);
                // SAFETY: the pipeline, layout and set were made together, and the set's
                // resources are live.
                unsafe {
                    ctx.device
                        .cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pipeline);
                    ctx.device.cmd_bind_descriptor_sets(
                        cmd,
                        vk::PipelineBindPoint::COMPUTE,
                        layout,
                        0,
                        &[set],
                        &[],
                    );
                }
                timer.stamp(ctx, cmd, run * 4 + 2);
                // SAFETY: as above.
                unsafe { ctx.device.cmd_dispatch(cmd, groups, 1, 1) };
                timer.stamp(ctx, cmd, run * 4 + 3);
            }
            let region = [vk::BufferCopy::default().size(hit_bytes)];
            // SAFETY: both buffers are live and `hit_bytes` long; the barrier in the last
            // stamp orders the copy after the dispatch.
            unsafe {
                ctx.device
                    .cmd_copy_buffer(cmd, hit_buffer.buffer, readback.buffer, &region)
            };
            host_barrier(ctx, cmd);
        })?;
        let stamps = timer.read(ctx)?;
        report.top_build_ms = Timer::ms(ctx, &stamps, 4, 5);
        report.trace_ms = Timer::ms(ctx, &stamps, 6, 7);
        report.hits = readback.read::<Hit>(rays.len());
        if top == TopLevel::Partitioned {
            report.path.push_str(", partitioned TLAS");
        } else {
            report.path.push_str(", TLAS");
        }
        Ok(report)
    }
}
