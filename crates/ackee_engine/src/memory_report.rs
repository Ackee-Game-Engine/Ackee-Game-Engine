//! A run's memory, CPU and GPU (Phase 47b): what the editor's Profiler shows and what a run
//! with `--profile` writes beside its trace.
//!
//! The CPU side is [`ackee_core::memory`]'s tags, counted while profiling is on in an
//! executable with its tracking allocator (the player and the editor have it). The GPU side is
//! the renderer's [`GpuMemoryReport`]: video memory by kind, the texture streaming budget's
//! state, and the textures and meshes by the asset they were read from.

use ackee_core::memory::{self, MemoryReport, Tag};
use ackee_ecs::World;
use ackee_render::{GpuMemoryReport, Renderer};

/// The tags the engine counts its own allocations under. Every scheduled system runs under
/// its subsystem's ([`subsystem_tag`]), and the task pool carries a system's tag to its
/// parallel work, so little lands in `untagged`.
pub static ASSETS: Tag = Tag::new("assets");
pub static PHYSICS: Tag = Tag::new("physics");
pub static SCRIPTS: Tag = Tag::new("scripts");
pub static RENDER: Tag = Tag::new("render");
pub static AI: Tag = Tag::new("ai");
pub static ANIMATION: Tag = Tag::new("animation");
pub static AUDIO: Tag = Tag::new("audio");
pub static EFFECTS: Tag = Tag::new("effects");
pub static WORLD: Tag = Tag::new("world");
pub static STREAMING: Tag = Tag::new("streaming");
pub static NETWORK: Tag = Tag::new("network");
pub static UI: Tag = Tag::new("ui");
pub static INPUT: Tag = Tag::new("input");
/// Scheduled work no other subsystem claims: transforms, interpolation, unlabelled systems.
pub static ENGINE: Tag = Tag::new("engine");

/// The tag a scheduled system's allocations are counted under, from its label: what the
/// Profiler's CPU table groups a frame's allocations by.
pub fn subsystem_tag(label: &str) -> &'static Tag {
    let label = label.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| label.contains(w));
    if has(&["net ", "net_", "relay", "replication", "platform services"]) {
        &NETWORK
    } else if has(&["input"]) {
        &INPUT
    } else if has(&[
        "streaming",
        "preload",
        "scene change",
        "hot reload",
        "asset",
    ]) {
        &STREAMING
    } else if has(&["script", "gameplay", "engine requests", "sequences"]) {
        &SCRIPTS
    } else if has(&["behaviour", "perception", "navigation", "crowd agents"]) {
        &AI
    } else if has(&[
        "physics",
        "ragdoll",
        "destruction",
        "collider",
        "character",
        "soft bod",
    ]) {
        &PHYSICS
    } else if has(&["animation", "faces", "rigs", "sockets", "full body", "ik"]) {
        &ANIMATION
    } else if has(&[
        "audio", "sound", "ambience", "reverb", "music", "synth", "voice",
    ]) {
        &AUDIO
    } else if has(&[
        "particle", "trails", "hair", "cloth", "vat", "crowds", "decal", "lens",
    ]) {
        &EFFECTS
    } else if has(&[
        "weather",
        "lightning",
        "wind",
        "surface",
        "water",
        "sun and moon",
        "sky",
        "foliage",
        "probe",
        "render volumes",
        "opacity micromaps",
    ]) {
        &WORLD
    } else if has(&["ui ", "ui_", "overlay", "privacy", "caption", "accessib"]) {
        &UI
    } else {
        &ENGINE
    }
}

/// One asset's share of video memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetMemory {
    pub asset: String,
    pub bytes: u64,
}

/// Everything at one moment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MemorySnapshot {
    pub cpu: MemoryReport,
    /// `None` without a renderer (a headless simulation).
    pub gpu: Option<GpuMemoryReport>,
    /// Largest first.
    pub textures: Vec<AssetMemory>,
    pub meshes: Vec<AssetMemory>,
    /// What the render asset cache keeps on the CPU (ADR 0161).
    pub cache: crate::game::RenderCacheMemory,
    /// What the operating system counts against the process: its working set and commit
    /// charge, now and at their peaks. `None` where the platform can't say (all but Windows).
    pub process: Option<ackee_platform::power::ProcessMemory>,
}

/// What the world's run holds now.
pub fn capture(world: &World) -> MemorySnapshot {
    let cpu = memory::report();
    let cache = crate::game::render_cache_memory(world);
    let process = ackee_platform::power::process_memory();
    let Some(renderer) = world.resource::<Renderer>() else {
        return MemorySnapshot {
            cpu,
            cache,
            process,
            ..Default::default()
        };
    };
    let (texture_handles, mesh_handles) = crate::game::render_assets(world);
    let mut textures: Vec<AssetMemory> = texture_handles
        .into_iter()
        .filter_map(|(asset, handle)| {
            Some(AssetMemory {
                asset,
                bytes: renderer.texture_memory(handle)?,
            })
        })
        .collect();
    let mut meshes: Vec<AssetMemory> = mesh_handles
        .into_iter()
        .filter_map(|(asset, handle)| {
            Some(AssetMemory {
                asset,
                bytes: renderer.mesh_memory(handle)?,
            })
        })
        .collect();
    for list in [&mut textures, &mut meshes] {
        list.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.asset.cmp(&b.asset)));
    }
    MemorySnapshot {
        cpu,
        gpu: Some(renderer.memory_report()),
        textures,
        meshes,
        cache,
        process,
    }
}

impl MemorySnapshot {
    /// As JSON, for the file a profiled run writes.
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\n");
        out += &format!(
            "  \"cpu\": {{\n    \"counted\": {},\n    \"live_bytes\": {},\n    \"tags\": [\n",
            self.cpu.installed && self.cpu.enabled,
            self.cpu.live_bytes
        );
        let tags: Vec<String> = self
            .cpu
            .tags
            .iter()
            .map(|t| {
                format!(
                    "      {{ \"tag\": {:?}, \"live_bytes\": {}, \"live_allocations\": {}, \"allocations\": {} }}",
                    t.name, t.live_bytes, t.live_allocations, t.allocations
                )
            })
            .collect();
        out += &tags.join(",\n");
        out += "\n    ]\n  }";
        if let Some(process) = &self.process {
            out += &format!(
                ",\n  \"process\": {{ \"working_set_bytes\": {}, \"peak_working_set_bytes\": {}, \"commit_bytes\": {}, \"peak_commit_bytes\": {} }}",
                process.working_set, process.peak_working_set, process.commit, process.peak_commit
            );
        }
        let cache = &self.cache;
        out += &format!(
            ",\n  \"cache\": {{ \"models\": {}, \"model_mesh_bytes\": {}, \"model_image_bytes\": {}, \"preloaded_bytes\": {} }}",
            cache.models, cache.model_mesh_bytes, cache.model_image_bytes, cache.preloaded_bytes
        );
        if let Some(gpu) = &self.gpu {
            out += ",\n  \"gpu\": {\n";
            for (kind, bytes) in gpu.kinds() {
                out += &format!("    {:?}: {bytes},\n", kind.replace(' ', "_"));
            }
            // Every allocation of the GPU allocator by kind, and the driver's figures (47b).
            if let Some(allocator) = &gpu.allocator {
                let kinds: Vec<String> = allocator
                    .kinds
                    .iter()
                    .map(|k| {
                        format!(
                            "      {{ \"kind\": {:?}, \"bytes\": {}, \"allocations\": {} }}",
                            k.kind, k.bytes, k.allocations
                        )
                    })
                    .collect();
                out += &format!(
                    "    \"allocator\": {{ \"allocated_bytes\": {}, \"reserved_bytes\": {}, \"kinds\": [\n{}\n    ] }},\n",
                    allocator.allocated,
                    allocator.reserved,
                    kinds.join(",\n")
                );
            }
            if let Some(device) = &gpu.device {
                out += &format!(
                    "    \"device\": {{ \"local_budget_bytes\": {}, \"local_usage_bytes\": {}, \"non_local_usage_bytes\": {}, \"source\": {:?} }},\n",
                    device.local_budget, device.local_usage, device.non_local_usage, device.source
                );
            }
            let s = &gpu.streaming;
            out += &format!(
                "    \"streaming\": {{ \"active\": {}, \"budget_bytes\": {}, \"resident_bytes\": {}, \"committed_bytes\": {}, \"streamed_textures\": {}, \"evictions\": {}, \"settled\": {}, \"cpu_bytes\": {} }}\n  }}",
                s.active,
                s.budget_bytes,
                s.resident_bytes,
                s.committed_bytes,
                s.streamed_textures,
                s.evictions,
                s.settled,
                s.cpu_bytes
            );
            for (name, list) in [("textures", &self.textures), ("meshes", &self.meshes)] {
                let rows: Vec<String> = list
                    .iter()
                    .map(|a| format!("    {{ \"asset\": {:?}, \"bytes\": {} }}", a.asset, a.bytes))
                    .collect();
                out += &format!(",\n  {name:?}: [\n{}\n  ]", rows.join(",\n"));
            }
        }
        out += "\n}\n";
        out
    }
}

/// Mebibytes, for tables.
pub fn mib(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1u32 << 20)
}
