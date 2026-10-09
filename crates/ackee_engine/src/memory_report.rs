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

/// The tags the engine counts its own allocations under.
pub static ASSETS: Tag = Tag::new("assets");
pub static PHYSICS: Tag = Tag::new("physics");
pub static SCRIPTS: Tag = Tag::new("scripts");
pub static RENDER: Tag = Tag::new("render");
pub static AI: Tag = Tag::new("ai");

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
}

/// What the world's run holds now.
pub fn capture(world: &World) -> MemorySnapshot {
    let cpu = memory::report();
    let Some(renderer) = world.resource::<Renderer>() else {
        return MemorySnapshot {
            cpu,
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
        if let Some(gpu) = &self.gpu {
            out += ",\n  \"gpu\": {\n";
            for (kind, bytes) in gpu.kinds() {
                out += &format!("    {:?}: {bytes},\n", kind.replace(' ', "_"));
            }
            let s = &gpu.streaming;
            out += &format!(
                "    \"streaming\": {{ \"active\": {}, \"budget_bytes\": {}, \"resident_bytes\": {}, \"committed_bytes\": {}, \"streamed_textures\": {}, \"evictions\": {}, \"settled\": {} }}\n  }}",
                s.active,
                s.budget_bytes,
                s.resident_bytes,
                s.committed_bytes,
                s.streamed_textures,
                s.evictions,
                s.settled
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
