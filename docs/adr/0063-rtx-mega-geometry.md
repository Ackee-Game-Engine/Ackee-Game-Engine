# ADR 0063: RTX Mega Geometry — acceleration structures from virtual geometry's clusters

- **Status:** Proposed (the prototype is built and measured; the integration waits for Phase 23's
  renderer split)
- **Date:** 2026-09-29

## Context
The ray scene ([ADR 0033](0033-ray-scene.md)) builds one BLAS per mesh from the geometry arena,
and a virtual mesh's ([ADR 0036](0036-virtual-geometry.md)) from the proxy cooked beside it: the
DAG cut at a centimetre (`ackee_geometry::PROXY_ERROR`). So ray-traced reflections, DDGI and
ray-traced shadows hit a stand-in for what the raster draws. Building the full-resolution mesh
instead is possible and expensive: for a million-triangle mesh the triangle BLAS is 70 MiB with
21 MiB of scratch and 3.1 ms to build, and a page streaming in would rebuild all of it.

NVIDIA's RTX Mega Geometry is two Vulkan extensions and their D3D12 counterparts:

- **`VK_NV_cluster_acceleration_structure`** builds a small acceleration structure per cluster
  of triangles (a **CLAS**), a **cluster BLAS** out of references to CLAS, and cluster
  **templates** (topology built once, instantiated with new positions), all through one
  multi-indirect command whose arguments live in GPU memory. A cluster BLAS is referenced from an
  ordinary TLAS instance by its address. Since driver 572.16 (January 2025).
- **`VK_NV_partitioned_acceleration_structure`** builds a TLAS whose instances sit in partitions
  (and a global partition for things that move) that rebuild on their own, with per-partition
  translation for large worlds. Its storage is an address, not a `VkAccelerationStructureKHR`,
  and it binds through a descriptor type of its own.
- On **D3D12** the same operations are NVAPI's (`NvAPI_D3D12_RaytracingExecuteMultiIndirectClusterOperation`
  and the partitioned-TLAS calls; NVAPI's headers and libraries are MIT-licensed on
  github.com/NVIDIA/nvapi). Microsoft published DXR's own clustered geometry, partitioned TLAS
  and indirect acceleration-structure operations as a spec in March 2026, with a preview
  promised through the Agility SDK and Shader Model 6.10.

On the reference machine (RTX 4070, driver 617.14, Vulkan 1.4.351) the probe
(`cargo run -p ackee_render --example mega_geometry_probe`) finds both extensions (spec versions 4
and 1) with their features on: at most 256 vertices and 256 triangles a cluster, CLAS aligned to
128 bytes, cluster BLAS and scratch to 256, geometry indices to 2²⁴ − 1, and 2²⁴ − 1 partitions.

Phase 18's clusters are already the shape a CLAS wants. A cluster has at most 64 vertices and 124
triangles (a meshlet's limits); its page holds its vertices as the arena's 56-byte vertices,
position first, and its triangles as one-byte local indices packed four to a word — which, read
as bytes, is an 8-bit index buffer. A CLAS build can read a resident page in place.

What wgpu 30 does not do: it has no cluster or partitioned acceleration structures; it gives no
raw handle for an acceleration structure (gfx-rs/wgpu#10187 adds
`hal::vulkan::AccelerationStructure::raw_handle`, in trunk for wgpu 31; wgpu 30 already has
`CommandEncoder::mark_acceleration_structures_built`); it refuses an encoder that mixes its own
commands with raw ones; its buffers never get `ACCELERATION_STRUCTURE_STORAGE` usage; and a bind
group cannot hold a partitioned TLAS.

## Decision

### Vulkan first, through `ash` under wgpu-hal, asked for and never required
RTX Mega Geometry is reached the way DLSS reaches NGX (`dlss_device.rs`): raw Vulkan under
wgpu-hal. `ash` 0.38 (the version wgpu-hal 30 builds) predates the extensions, so
`crates/ackee_render/src/mega_geometry.rs` writes their structures from the Vulkan headers and
loads the four commands with `vkGetDeviceProcAddr`; when a released `ash` has them, those
definitions go.

The extensions and their feature structures must be enabled when the device is created, so the
renderer's device comes from wgpu-hal's `open_with_callback` when RTX Mega Geometry was asked for
(`allow_mega_geometry(true)` or `ACKEE_MEGA_GEOMETRY=on`), the device asks for ray queries, and the
driver offers the cluster extension — carrying NGX's device extensions along when DLSS was asked
for too. Everywhere else the device is made exactly as it was, so no test, screenshot or parity
run changes. Nothing is redistributed: the extensions are the driver's, so the Vulkan path adds
no file to a packaged game and no licence to the redistribution list. **Today's ray scene stays
the path on every other device** — AMD, Intel, older NVIDIA drivers, D3D12 until its path below
lands, the Downlevel tier — chosen once at device creation, and it is the reference the cluster
path is tested against.

### D3D12 next: NVAPI first, then DXR's own operations
D3D12 is a planned deliverable of Phase 23, built after the Vulkan path proves the design (the
roadmap gives it its own item and exit criterion). **First through NVAPI**:
`NvAPI_D3D12_RaytracingExecuteMultiIndirectClusterOperation` builds the CLAS and the cluster BLAS,
and NVAPI's partitioned TLAS takes the instances, with the entry points resolved at run time from
the driver's `nvapi64.dll` and called on the D3D12 device and command list wgpu-hal exposes, in an
encoder of their own as on Vulkan. NVAPI's headers and libraries are MIT-licensed and nothing of
NVIDIA's is shipped. Its HLSL story is the one real difference: the `ClusterID` intrinsic goes
through NVAPI's shader extension slot, which naga does not emit, so the traced shaders do without
it — a hit names its cluster through the geometry index the CLAS is built with, as this prototype
already does on Vulkan — and anything that still needs the intrinsic is a small DXC-compiled
hit-lookup shader (DXC already sits beside the binary for D3D12 ray tracing), not naga output.
**Then DXR's own clustered geometry and partitioned TLAS** (published by Microsoft in March 2026)
replace the NVAPI calls once a retail Agility SDK ships them and wgpu's D3D12 backend can load it,
which makes the path cross-vendor. It is tested on the RTX 4070 with the same exact-hit comparison
as `tests/mega_geometry.rs`.

### Where it plugs in after the split
Mega Geometry lives in the frame half's frame-owned BLAS caches and hears about meshes and pages
through the split's messages. Concretely:

1. **The page buffer feeds the builds.** Virtual geometry's resident buffer is created with
   `BufferUsages::BLAS_INPUT` when the device has the extension, which gives it a device address;
   nothing about its layout changes. A cluster's CLAS input is `slot address + vertex_offset × 4`
   (stride 56) and `slot address + triangle_offset × 4` (8-bit indices).
2. **A CLAS per resident cluster, built when its page arrives.** The streamer's page update names
   the pages that landed and the slots they took; the frame half builds those pages' CLAS in one
   indirect call and frees the CLAS of evicted pages. Built into an arena with explicit
   destinations sized by a `COMPUTE_SIZES` pass (or built implicitly and compacted with
   `MOVE_OBJECTS`), since the implicit build reserves the worst case: 78 MiB for CLAS that take
   24 MiB.
3. **A cluster BLAS per virtual instance from its ray cut**, rebuilt when the cut changes: the
   CLAS addresses of the cut are a list the build reads from GPU memory, so the cut can be written
   by a compute pass without a readback.
4. **The TLAS is still the ray scene's wgpu `Tlas`.** With wgpu 31's `raw_handle` (or wgpu-hal
   patched with #10187 until then), the frame half builds it in a raw encoder submitted before the
   frame's own, from an instance buffer naming ordinary BLAS (their addresses from wgpu-hal's
   `get_acceleration_structure_device_address`) and cluster BLAS alike, then calls
   `mark_acceleration_structures_built`. Bind groups, pipelines and `ray_scene.wgsl`'s query do not
   change.
5. **Hit shading finds a cluster's vertices.** A ray query cannot read `ClusterIDNV` (that needs a
   ray-tracing pipeline), so each CLAS carries its position in the BLAS as its geometry index (24
   bits); `primitive_index` is the triangle within the cluster. A `RayObject` for a virtual
   instance names its cut's cluster list, and `ray_scene.wgsl` goes cluster → page slot → vertex
   and index offsets, where it goes arena range → vertex today.
6. **The partitioned TLAS comes later.** It cannot be bound through a wgpu bind group, so it needs
   wgpu to learn the descriptor type or the scene binding to become a raw descriptor set. It
   earns that once a scene's instance count makes the per-frame TLAS rebuild matter (one
   partition per spatial cell of static instances, the global partition for what moves).

### LOD for rays is not the raster's
The raster cut is screen-space error from the camera's frustum. Rays see behind the camera and
into reflections, so the ray cut is a world-space error that grows with distance from the camera,
taken over resident pages only (rays never request pages at first), with hysteresis so that a
camera drifting by does not rebuild BLAS every frame. The proxy remains the floor: where the
build budget for a frame (a fraction of a millisecond of CLAS builds) runs out, the instance keeps
its previous BLAS or its proxy.

### Skinned and animated clusters
A posed character's meshlets (Phase 17) are clusters. Their topology never changes, so each is a
cluster **template** built once, instantiated each frame from the skinning pass's posed copy in
the arena (which then needs `BLAS_INPUT` too); a character's cluster BLAS is rebuilt from the
instantiated CLAS. That is what makes a crowd of ray-traced characters affordable: a per-cluster
instantiate instead of a whole-mesh refit or rebuild. Not prototyped yet.

### Memory
The cluster path's acceleration structures take about a quarter of the pages they are built from
(24 MiB for 758 pages of 128 KiB) and a third of the triangle BLAS of the same mesh. They are
budgeted with the page pool: evicting a page frees its CLAS, so the ray scene's memory follows the
streamer's budget instead of the source meshes' size.

## Measured (the prototype)
`crates/ackee_render/src/mega_geometry.rs` builds, from a `VirtualGeometry`, a CLAS per chosen
cluster straight from its pages (uploaded into a wgpu buffer laid out as the resident buffer is),
a cluster BLAS over them, a TLAS or a one-partition partitioned TLAS, and traces a compute ray
query against it; the same trace runs over a triangle BLAS built as the ray scene builds one
(`PREFER_FAST_TRACE`, uncompacted). GPU times are timestamps around each step on its second run.
RTX 4070, driver 617.14, Vulkan, a unit sphere with 4 mm bumps (`bumpy_sphere(512, 1024, 0.004,
40)`): 1,048,576 triangles, a 14-level DAG of 34,824 clusters in 758 pages, 16,290 of them at
level 0; 1,114,112 rays (a 1024² view from 3 m and 65,536 rays skimming the silhouette).

| Path | Triangles | CLAS build | BLAS build | Top build | Trace | AS memory | Scratch |
|---|---:|---:|---:|---:|---:|---:|---:|
| Cluster BLAS, level 0, TLAS | 1,048,576 | 1.34–1.42 ms | 0.18 ms | 0.024 ms | 0.209 ms | 23.8 MiB (78.1 reserved) | 1.65 MiB |
| Cluster BLAS, level 0, partitioned TLAS | 1,048,576 | 1.34 ms | 0.19 ms | 0.072 ms | 0.215 ms | 23.8 MiB | 1.65 MiB |
| One page's CLAS (48 clusters) | 3,078 | 0.049 ms | 0.027 ms | — | — | 0.06 MiB | 0.01 MiB |
| Cluster BLAS of the proxy's cut | 6,876 | 0.090 ms | 0.045 ms | 0.024 ms | 0.154 ms | 0.18 MiB | 0.01 MiB |
| Triangle BLAS, full mesh (full detail today) | 1,048,576 | — | 3.07 ms | 0.024 ms | 0.217 ms | 70.0 MiB | 21.2 MiB |
| Triangle BLAS, proxy (what rays hit today) | 6,876 | — | 0.50 ms | 0.024 ms | 0.152 ms | 0.46 MiB | 0.14 MiB |

- **Full detail.** The cluster BLAS answers every one of the 1.1 million rays exactly as the
  full-resolution triangle BLAS does (no hit/miss disagreement, 0.000 mm). The proxy disagrees on
  6,454 rays (0.58%) about whether there is a hit at all, and by 3.0 mm on average (196 mm at
  worst) where both hit. `tests/mega_geometry.rs` checks the same against a CPU ray cast in `f64`
  on the level-0 clusters (36,864 triangles in 573 CLAS, 8,192 rays): no ray off by more than
  0.1 mm, all 5,224 hits on the CPU's cluster and triangle, and all 203 rays the proxy gets wrong
  answered right (the test holds these to one ray in a thousand and 99%).
- **Build.** A full build of the cluster path is half the triangle BLAS's time (1.5 ms against
  3.1 ms) and a page streaming in costs its own CLAS (0.05 ms) and the BLAS over the cut
  (0.18 ms), against the whole triangle BLAS again.
- **Memory.** A third of the triangle BLAS once built, a thirteenth of its scratch; the implicit
  build's reservation is larger than the triangle BLAS, which is why the integration builds into
  sized destinations.
- **Trace.** The same speed as the triangle BLAS for these rays (5.3 against 5.1 billion rays a
  second; coherent rays against one instance, so this says nothing yet about incoherent GI rays).

## Consequences
- The cluster path's output is the driver's, so it gets tolerance tests (hits against a CPU cast,
  against the triangle BLAS), never byte parity; every parity sample runs on the plain device and
  is unchanged.
- It is NVIDIA-only on Vulkan until a cross-vendor extension appears, and on D3D12 until DXR's
  clustered geometry reaches a retail Agility SDK (NVAPI carries it there until then), so the proxy
  path is permanent and must stay the one every feature is designed against.
- The integration depends on wgpu 31 (or a patched wgpu-hal) for the TLAS's raw handle, and on
  keeping raw Vulkan in step with wgpu-hal's device, its encoders' "raw or wgpu, not both" rule and
  its barriers: every raw encoder ends with a barrier that makes its writes visible to the next
  submission.
- A device created for RTX Mega Geometry goes through `open_with_callback` instead of
  `request_device`; the DLSS path's extensions are merged into it, and any future extension that
  needs the same must be merged there too.
- `ClusterIDNV` is unused; geometry indices name clusters, which caps a cluster BLAS at 2²⁴
  clusters (16.7 million) — far past any mesh the DAG builder can hold.

## Alternatives considered
- **Full-resolution triangle BLAS for virtual meshes.** Works on every ray-query device, costs
  three times the memory and thirteen times the scratch, and rebuilds the whole mesh for every
  page streamed. Kept as a fallback worth measuring against, not as the plan.
- **Waiting for DXR's clustered geometry or a cross-vendor Vulkan extension before doing
  anything.** Nothing to ship on today. D3D12 is instead built on NVAPI first and moved to DXR's
  operations when they ship; the design — CLAS from the resident cut, cluster BLAS per instance —
  carries over unchanged.
- **Vendoring NVIDIA's RTX Mega Geometry SDK (RTXMG).** It is under the NVIDIA RTX SDKs licence
  (no sublicensing, flow-down terms) and it is a sample of subdivision-surface tessellation; the
  extensions are all the engine needs. The nvpro-samples (`vk_animated_clusters`,
  `vk_tessellated_clusters`, `vk_lod_clusters`, Apache-2.0) were read for usage, and no code was
  copied.
- **Tracing the virtual meshes in a raw Vulkan pass beside the ray scene.** No wgpu upgrade
  needed, but every traced pass (reflections, DDGI, shadows, probes) would need a raw twin.
