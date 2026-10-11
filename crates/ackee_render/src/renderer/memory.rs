//! What the renderer holds in video memory, by kind (Phase 47b): what the editor's Profiler
//! and a run's memory report show beside the CPU's tags.
//!
//! Two views. The renderer's own counts ([`GpuMemoryReport::kinds`]) add up what it made for
//! asset textures, meshes and the frame graph's targets, which is what the texture budget and
//! the per-asset tables are about. The allocator's view ([`AllocatorReport`]) is every live
//! allocation the GPU allocator under wgpu holds, filed by the label the renderer gave it:
//! shadow maps, the GI's voxel clipmap and probe atlases, reflection probes, ray tracing
//! structures, virtual geometry and the rest, so nothing large goes uncounted. Beside both,
//! the driver's own figures for the process ([`crate::device_memory`]).

use ackee_core::Handle;

use super::{GeometryMemoryReport, GpuMesh, GpuTexture, Renderer, TextureStreamingStats};
use crate::device_memory::DeviceMemory;

/// Video memory by what it holds, as the renderer counts it, the GPU allocator files it and
/// the driver reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GpuMemoryReport {
    /// Every texture an asset was uploaded as: material maps, sprites, the UI's images. A
    /// streamed texture counts what is resident.
    pub texture_bytes: u64,
    /// The meshes' geometry: the arena, its overflow and meshes' own buffers.
    pub geometry: GeometryMemoryReport,
    /// The frame graph's transient textures (the depth buffer, the frame's targets) as held
    /// between frames.
    pub render_target_bytes: u64,
    /// What texture streaming is doing, against its budget.
    pub streaming: TextureStreamingStats,
    /// Every allocation the GPU allocator holds, by kind. `None` where the backend's allocator
    /// keeps no report (OpenGL).
    pub allocator: Option<AllocatorReport>,
    /// What the driver says the process uses. `None` where the platform can't ask.
    pub device: Option<DeviceMemory>,
}

/// One kind's share of the allocator's allocations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KindUsage {
    pub kind: &'static str,
    pub bytes: u64,
    pub allocations: usize,
    /// Its largest allocations by label (summed over allocations sharing one), largest first;
    /// at most [`LARGEST`].
    pub largest: Vec<(String, u64)>,
}

/// How many of a kind's largest labels a report keeps.
pub const LARGEST: usize = 8;

/// Every live allocation of the GPU allocator under wgpu, filed by kind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AllocatorReport {
    /// In [`ALLOCATION_KINDS`]' order; every kind is listed, empty or not.
    pub kinds: Vec<KindUsage>,
    /// Every live allocation's bytes: the kinds add up to it.
    pub allocated: u64,
    /// What the allocator has taken from the driver in blocks, unallocated space included.
    pub reserved: u64,
}

impl AllocatorReport {
    /// One kind's share.
    pub fn kind(&self, kind: &str) -> Option<&KindUsage> {
        self.kinds.iter().find(|k| k.kind == kind)
    }
}

/// The kinds the allocator's allocations are filed under, in the order a table lists them.
pub const ALLOCATION_KINDS: [&str; 16] = [
    "textures",
    "geometry",
    "render targets",
    "shadows",
    "global illumination",
    "reflection probes",
    "ray tracing",
    "virtual geometry",
    "terrain",
    "water",
    "foliage",
    "sky and weather",
    "effects",
    "post-processing",
    "scene data",
    "other",
];

/// The kind an allocation is for, from the label the renderer gave its resource.
/// `render_targets` are the frame graph's transient textures' labels, which name passes'
/// outputs rather than a subsystem.
pub fn allocation_kind(label: &str, render_targets: &[&str]) -> &'static str {
    if render_targets.contains(&label) {
        return "render targets";
    }
    let label = label.to_ascii_lowercase();
    let label = label.strip_prefix("ackee ").unwrap_or(&label);
    let has = |words: &[&str]| words.iter().any(|w| label.contains(w));
    // Short names are whole words, so `ao` is not found in `load`.
    let word = |words: &[&str]| label.split([' ', '-']).any(|w| words.contains(&w));
    if has(&["shadow"]) {
        "shadows"
    } else if has(&["reflection probe"]) {
        "reflection probes"
    } else if has(&["voxel", "ddgi", "probe", "irradiance"]) {
        "global illumination"
    } else if has(&[
        "ray ",
        "ray-",
        "tlas",
        "blas",
        "acceleration",
        "mega geometry",
        "opacity micromap",
        "denoiser",
    ]) {
        "ray tracing"
    } else if has(&["virtual", "cluster", "meshlet", "visibility"]) {
        "virtual geometry"
    } else if has(&["terrain", "height"]) {
        "terrain"
    } else if has(&["water", "ocean", "caustic", "wave"]) {
        "water"
    } else if has(&["foliage", "impostor", "grass"]) {
        "foliage"
    } else if has(&[
        "sky",
        "atmosphere",
        "aerial",
        "cloud",
        "fog",
        "precipitation",
        "rain",
        "lightning",
        "weather",
        "snow",
    ]) {
        "sky and weather"
    } else if has(&[
        "particle",
        "hair",
        "cloth",
        "decal",
        "trail",
        "lens",
        "flare",
        "vat",
        "debug line",
    ]) {
        "effects"
    } else if has(&[
        "bloom",
        "exposure",
        "grading",
        "post ",
        "post-",
        "fxaa",
        "fsr",
        "dlss",
        "upscal",
        "frame generation",
        "camera effects",
        "outline",
        "depth pyramid",
        "history",
        "previous colour",
        "offscreen",
        "hdr",
    ]) || word(&["ao", "taa", "post"])
    {
        "post-processing"
    } else if has(&["texture", "glyph", "image", "sprite", "brdf"]) || word(&["ui"]) {
        "textures"
    } else if has(&["mesh", "arena", "morph", "skin", "posed", "vert", "indic"]) {
        "geometry"
    } else if has(&[
        "object", "material", "frame", "light", "instance", "draw", "cull", "uniform", "param",
        "table",
    ]) {
        "scene data"
    } else {
        "other"
    }
}

/// Files the allocator's allocations, `(label, bytes)`, by kind.
pub fn file_allocations(
    allocations: impl IntoIterator<Item = (String, u64)>,
    reserved: u64,
    render_targets: &[&str],
) -> AllocatorReport {
    use std::collections::BTreeMap;
    type Kind = (u64, usize, BTreeMap<String, u64>);
    let mut by_kind: BTreeMap<&'static str, Kind> = BTreeMap::new();
    let mut allocated = 0;
    for (label, size) in allocations {
        allocated += size;
        let entry = by_kind
            .entry(allocation_kind(&label, render_targets))
            .or_default();
        entry.0 += size;
        entry.1 += 1;
        *entry.2.entry(label).or_default() += size;
    }
    let kinds = ALLOCATION_KINDS
        .iter()
        .map(|&kind| {
            let (bytes, allocations, labels) = by_kind.remove(kind).unwrap_or_default();
            let mut largest: Vec<(String, u64)> = labels.into_iter().collect();
            largest.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            largest.truncate(LARGEST);
            KindUsage {
                kind,
                bytes,
                allocations,
                largest,
            }
        })
        .collect();
    AllocatorReport {
        kinds,
        allocated,
        reserved,
    }
}

impl GpuMemoryReport {
    /// The renderer's own counts by name, for a table.
    pub fn kinds(&self) -> [(&'static str, u64); 3] {
        [
            ("textures", self.texture_bytes),
            ("geometry", self.geometry.total()),
            ("render targets", self.render_target_bytes),
        ]
    }

    /// Everything the renderer counts itself.
    pub fn total(&self) -> u64 {
        self.kinds().iter().map(|(_, bytes)| bytes).sum()
    }
}

impl Renderer {
    /// Video memory by kind ([`GpuMemoryReport`]). With a render thread the frame's half is as
    /// the last frame left it.
    pub fn memory_report(&self) -> GpuMemoryReport {
        let (render_target_bytes, labels) = {
            let frame = self.frame.sync();
            (frame.graph_pool.bytes(), frame.graph_pool.labels())
        };
        let allocator = self
            .assets
            .device
            .generate_allocator_report()
            .map(|report| {
                file_allocations(
                    report.allocations.into_iter().map(|a| (a.name, a.size)),
                    report.total_reserved_bytes,
                    &labels,
                )
            });
        GpuMemoryReport {
            texture_bytes: self.texture_bytes(),
            geometry: self.geometry_memory_report(),
            render_target_bytes,
            streaming: self.texture_streaming_stats(),
            allocator,
            device: crate::device_memory::query(&self.assets.adapter.get_info()),
        }
    }

    /// What one texture takes on the GPU, for a table by asset; `None` for a handle the
    /// renderer no longer has.
    pub fn texture_memory(&self, texture: Handle<GpuTexture>) -> Option<u64> {
        self.assets.textures.get(texture).map(|t| t.bytes)
    }

    /// What one mesh's vertices and indices take: its own buffers, or its share of the arena
    /// by its counts where the arena holds them.
    pub fn mesh_memory(&self, mesh: Handle<GpuMesh>) -> Option<u64> {
        let mesh = self.assets.meshes.get(mesh)?;
        let own = mesh.own_buffer_bytes();
        Some(if own > 0 {
            own
        } else {
            u64::from(mesh.vertex_count) * std::mem::size_of::<super::Vertex>() as u64
                + u64::from(mesh.index_count) * 4
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocations_are_filed_by_their_labels() {
        let targets = ["ackee depth and motion"];
        for (label, kind) in [
            ("ackee depth and motion", "render targets"),
            ("ackee shadow views", "shadows"),
            ("ackee cloud shadow map", "shadows"),
            ("ackee voxels", "global illumination"),
            ("ackee ddgi irradiance", "global illumination"),
            ("ackee probe clipmap", "global illumination"),
            ("ackee reflection probe faces", "reflection probes"),
            ("ackee ray scene", "ray tracing"),
            ("ackee mega geometry pages", "ray tracing"),
            ("ackee cluster pages", "virtual geometry"),
            ("ackee foliage instances", "foliage"),
            ("ackee clouds target", "sky and weather"),
            ("ackee hair strands", "effects"),
            ("ackee exposure histogram", "post-processing"),
            ("ackee texture", "textures"),
            ("ackee streamed texture", "textures"),
            ("ackee mesh vertices", "geometry"),
            ("ackee posed positions", "geometry"),
            ("ackee ao blur", "post-processing"),
            ("ackee post source", "post-processing"),
            ("ackee objects", "scene data"),
            ("Unlabeled buffer", "other"),
        ] {
            assert_eq!(allocation_kind(label, &targets), kind, "{label}");
        }
        let report = file_allocations(
            [
                ("ackee shadow views".to_owned(), 300),
                ("ackee shadow views".to_owned(), 200),
                ("ackee voxels".to_owned(), 1000),
                ("ackee texture".to_owned(), 50),
            ],
            4096,
            &[],
        );
        assert_eq!(report.allocated, 1550);
        assert_eq!(report.reserved, 4096);
        assert_eq!(
            report.kinds.iter().map(|k| k.bytes).sum::<u64>(),
            report.allocated,
            "the kinds add up to the total"
        );
        let shadows = report.kind("shadows").unwrap();
        assert_eq!((shadows.bytes, shadows.allocations), (500, 2));
        assert_eq!(shadows.largest, [("ackee shadow views".to_owned(), 500)]);
        assert_eq!(report.kinds.len(), ALLOCATION_KINDS.len());
    }
}
