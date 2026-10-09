//! What the renderer holds in video memory, by kind (Phase 47b): what the editor's Profiler
//! and a run's memory report show beside the CPU's tags.

use ackee_core::Handle;

use super::{GeometryMemoryReport, GpuMesh, GpuTexture, Renderer, TextureStreamingStats};

/// Video memory by what it holds. Each kind counts what the renderer made for it; the
/// driver's own overhead, and the smaller buffers every feature keeps, are not in it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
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
}

impl GpuMemoryReport {
    /// The kinds by name, for a table.
    pub fn kinds(&self) -> [(&'static str, u64); 3] {
        [
            ("textures", self.texture_bytes),
            ("geometry", self.geometry.total()),
            ("render targets", self.render_target_bytes),
        ]
    }

    /// Everything counted.
    pub fn total(&self) -> u64 {
        self.kinds().iter().map(|(_, bytes)| bytes).sum()
    }
}

impl Renderer {
    /// Video memory by kind ([`GpuMemoryReport`]). With a render thread the frame's half is as
    /// the last frame left it.
    pub fn memory_report(&self) -> GpuMemoryReport {
        let render_target_bytes = self.frame.sync().graph_pool.bytes();
        GpuMemoryReport {
            texture_bytes: self.texture_bytes(),
            geometry: self.geometry_memory_report(),
            render_target_bytes,
            streaming: self.texture_streaming_stats(),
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
