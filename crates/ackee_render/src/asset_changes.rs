//! What the assets half tells the frame half (Phase 23, step 3).
//!
//! The renderer is two halves: the assets half, which stays with the world and takes the
//! uploads, and the frame half, which draws. The frame keeps state built from assets -- a BLAS
//! per mesh, the morph groups, the environment's bind groups, the subsurface profile table --
//! and it hears that an asset changed by message rather than by the assets half reaching into
//! it. The messages travel in the frame's packet, in the order they were made, and the draw
//! applies them before it reads anything they touch: the same point at which the queued arena
//! uploads are placed (ADR 0065), so a change made while frame N was being read is seen by
//! frame N, as it always was on one thread.

use ackee_core::Handle;

use crate::renderer::GpuMesh;

/// One change the frame has to hear about.
pub(crate) enum AssetChange {
    /// A mesh's data was replaced under its handle ([`crate::Renderer::replace_mesh`]):
    /// whatever the frame built from the old data -- the ray scene's BLAS, the morph groups
    /// holding its delta texture -- is stale.
    MeshReplaced(Handle<GpuMesh>),
    /// The environment was uploaded again, or taken away: the sky and the frame bind group
    /// bind the new cube maps.
    Environment(crate::environment::EnvironmentTextures),
    /// The baked light probe volume was uploaded again, or taken away: the frame bind group
    /// binds the new texture.
    LightProbes(crate::probes::LightProbesGpu),
    /// A material named a diffusion profile the scene had not used, and it took the next
    /// index: the subsurface pass's table gains it at the same index.
    DiffusionProfile(crate::subsurface::DiffusionProfile),
    /// A virtual mesh was uploaded ([`crate::Renderer::upload_virtual_mesh`]): the streamer
    /// takes its descriptors into the resident arrays, where the assets half already said they
    /// would go, and loads its root pages.
    VirtualMesh {
        /// The pack name its pages are read by.
        name: String,
        header: Box<ackee_geometry::GeometryHeader>,
        placed: crate::virtual_geometry::InsertedAsset,
    },
}

/// Everything the assets half queued for the frame since the last packet was read.
#[derive(Default)]
pub(crate) struct AssetChanges {
    /// The meshes to place in the arena, and the ones replaced (ADR 0065).
    pub arena: Vec<crate::geometry::ArenaCommand>,
    /// The changes above, in the order they were made.
    pub changes: Vec<AssetChange>,
}

/// A packet carries its changes to whichever thread draws it (not on the web, where wgpu's
/// handles are not `Send`).
#[cfg(not(target_arch = "wasm32"))]
const _: () = {
    const fn sendable<T: Send + 'static>() {}
    sendable::<AssetChanges>();
};
