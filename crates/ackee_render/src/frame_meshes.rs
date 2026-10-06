//! Meshes the frame owns rather than the assets (Phase 23, step 2).
//!
//! A garment an engine steps itself is drawn from a copy of its mesh with a vertex buffer of
//! its own, rewritten every frame ([`crate::cloth_pass::ClothCpu`]). The copy is the frame's:
//! it is made, rewritten and dropped by the draw, and nothing the assets half does names it. So
//! it lives here rather than in the mesh pool the uploads insert into, which is what lets the
//! packet carry that pool as a snapshot the draw only reads.
//!
//! A draw still names its mesh by one `Handle<GpuMesh>`, whichever side owns it: a frame mesh's
//! handle has [`FRAME_MESH_BIT`] set in its index, which no asset's ever has (a pool would need
//! two billion slots first). [`Meshes`] looks a handle up on the side it belongs to, and a
//! frame mesh's handle looked up in the asset pool alone finds nothing rather than another mesh.

use ackee_core::{Handle, Pool};

use crate::GpuMesh;

/// The index bit that marks a handle as the frame's.
pub(crate) const FRAME_MESH_BIT: u32 = 1 << 31;

/// Whether `handle` names one of the frame's own meshes.
pub(crate) const fn is_frame_mesh(handle: Handle<GpuMesh>) -> bool {
    handle.index() & FRAME_MESH_BIT != 0
}

/// The frame's own meshes: today, the copies of engine-stepped garments.
#[derive(Debug, Default)]
pub(crate) struct FrameMeshes {
    pool: Pool<GpuMesh>,
}

impl FrameMeshes {
    /// Stores a mesh and returns its (marked) handle.
    pub fn insert(&mut self, mesh: GpuMesh) -> Handle<GpuMesh> {
        let local = self.pool.insert(mesh);
        Handle::from_raw_parts(local.index() | FRAME_MESH_BIT, local.generation())
    }

    fn local(handle: Handle<GpuMesh>) -> Option<Handle<GpuMesh>> {
        is_frame_mesh(handle)
            .then(|| Handle::from_raw_parts(handle.index() & !FRAME_MESH_BIT, handle.generation()))
    }

    pub fn get(&self, handle: Handle<GpuMesh>) -> Option<&GpuMesh> {
        self.pool.get(Self::local(handle)?)
    }

    pub fn get_mut(&mut self, handle: Handle<GpuMesh>) -> Option<&mut GpuMesh> {
        self.pool.get_mut(Self::local(handle)?)
    }

    pub fn remove(&mut self, handle: Handle<GpuMesh>) -> Option<GpuMesh> {
        self.pool.remove(Self::local(handle)?)
    }
}

/// Every mesh a draw can name: the assets' and the frame's, looked up on the side the handle
/// belongs to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Meshes<'a> {
    pub assets: &'a crate::shared_pool::PoolSnapshot<GpuMesh>,
    pub frame: &'a FrameMeshes,
}

impl<'a> Meshes<'a> {
    pub fn new(
        assets: &'a crate::shared_pool::PoolSnapshot<GpuMesh>,
        frame: &'a FrameMeshes,
    ) -> Self {
        Self { assets, frame }
    }

    pub fn get(self, handle: Handle<GpuMesh>) -> Option<&'a GpuMesh> {
        match is_frame_mesh(handle) {
            true => self.frame.get(handle),
            false => self.assets.get(handle),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame mesh's handle and an asset's never meet: the asset pool finds nothing under a
    /// frame handle, and the frame finds nothing under an asset's, even where the two pools
    /// hand out the same slot.
    #[test]
    fn frame_handles_never_name_an_asset() {
        let asset = Handle::<GpuMesh>::from_raw_parts(0, 1);
        let frame = Handle::<GpuMesh>::from_raw_parts(FRAME_MESH_BIT, 1);
        assert!(!is_frame_mesh(asset));
        assert!(is_frame_mesh(frame));
        assert_eq!(FrameMeshes::local(asset), None);
        assert_eq!(
            FrameMeshes::local(frame),
            Some(Handle::from_raw_parts(0, 1))
        );
        let pool: Pool<GpuMesh> = Pool::new();
        assert!(pool.get(frame).is_none(), "no pool has two billion slots");
    }
}
