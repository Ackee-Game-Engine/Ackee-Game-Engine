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
//!
//! The same packet carries the uploads' writes into GPU resources that already exist
//! ([`GpuWrites`], Phase 23, step 4), which is how the rule a render thread needs is kept: no
//! write the assets half makes lands between a frame's first recorded command and its last
//! submit.

use ackee_core::Handle;

use crate::renderer::GpuMesh;

/// One change the frame has to hear about.
pub(crate) enum AssetChange {
    /// A mesh's data was replaced under its handle ([`crate::Renderer::replace_mesh`]):
    /// whatever the frame built from the old data -- the ray scene's BLAS, the morph groups
    /// holding its delta texture -- is stale.
    MeshReplaced(Handle<GpuMesh>),
    /// A mesh was freed ([`crate::Renderer::remove_mesh`]): what the frame built from it goes
    /// with it.
    MeshRemoved(Handle<GpuMesh>),
    /// A masked mesh's opacity micromap was attached, or taken away
    /// ([`crate::Renderer::set_opacity_micromap`]).
    OpacityMicromap(
        Handle<GpuMesh>,
        Option<crate::opacity_micromap::AttachedMicromap>,
    ),
    /// A texture's pixels were replaced under its handle ([`crate::Renderer::replace_texture`]):
    /// micromaps baked from its old alpha go.
    TextureReplaced(Handle<crate::renderer::GpuTexture>),
    /// The environment was uploaded again, or taken away: the sky and the frame bind group
    /// bind the new cube maps.
    Environment(crate::environment::EnvironmentTextures),
    /// A sky blend began (Phase 50d): the sky it is going to, uploaded once, beside the one
    /// drawn now.
    EnvironmentIncoming(crate::environment::EnvironmentTextures),
    /// A sky blend ended: whether the sky it was going to stays.
    EnvironmentBlendEnd(bool),
    /// The night sky's map was uploaded, or taken away (Phase 50e): the sky's background
    /// binds it, and whether it is a map rather than the black cube.
    NightSky(wgpu::TextureView, bool),
    /// A reflection probe's captured cube was uploaded, or taken away (Phase 50f).
    CapturedProbe(
        ackee_ecs::Entity,
        Option<crate::environment::EnvironmentTextures>,
    ),
    /// The baked light probe volume was uploaded again, or taken away: the frame bind group
    /// binds the new texture.
    LightProbes(crate::probes::LightProbesGpu),
    /// A material named a diffusion profile the scene had not used, and it took the next
    /// index: the subsurface pass's table gains it at the same index.
    DiffusionProfile(crate::subsurface::DiffusionProfile),
    /// An impostor was asked for ([`crate::Renderer::bake_impostor`]): the frame draws its
    /// meshes into its atlas before anything draws it.
    ImpostorBake(crate::impostor::ImpostorBake),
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
    /// The uploads' writes into resources a frame may be drawing from.
    pub writes: GpuWrites,
}

/// Writes into GPU resources that exist already, waiting for the frame (Phase 23, step 4).
///
/// A `queue.write_texture` does not happen when it is called: it lands at the queue's next
/// submit, whichever thread makes it. With the frame half drawing frame N on another thread
/// while the schedule runs frame N + 1, an upload that wrote into a resource frame N reads --
/// a terrain tile slot given to another tile, a layer of the decal or photometric arrays --
/// would land in the middle of frame N, a frame early and only when the timing said so. So an
/// upload that writes into something that already exists queues the write here instead. The
/// queue travels in the next packet, beside the pool snapshots that already say the slot holds
/// the new tile, and the frame makes the writes at the start of that packet's draw, before its
/// first command: the next frame sees the write, never the one being drawn and never the one
/// after.
///
/// An upload into a resource made for it -- a new mesh, texture, environment, probe volume or
/// terrain array -- writes at once: no frame can be reading a resource that did not exist when
/// its packet was read. A mesh replaced in place and a probe blend are uploads of that kind (a
/// new mesh swapped in by the frame, ADR 0065, and a new volume, `crate::probes`), and the
/// geometry arena is the frame's own, so nothing the assets half writes in place is left
/// outside this queue. Code that holds a `GpuWrites` rather than the queue cannot write in
/// place early, which is what keeps it that way.
#[derive(Default)]
pub(crate) struct GpuWrites {
    textures: Vec<TextureWrite>,
    copies: Vec<TextureCopy>,
}

/// One queued copy of a texture's level into another texture (Phase 28i): a streamed texture
/// made again at a new residency takes the levels it keeps from the texture it replaces. The
/// source is never written after it is made, but the copy still waits for the frame, which is
/// what keeps every command the assets half asks for out of a frame being recorded.
struct TextureCopy {
    from: wgpu::Texture,
    from_level: u32,
    to: wgpu::Texture,
    to_level: u32,
    size: wgpu::Extent3d,
}

/// One queued `write_texture`, with the texture held so it outlives the call.
struct TextureWrite {
    texture: wgpu::Texture,
    mip_level: u32,
    origin: wgpu::Origin3d,
    aspect: wgpu::TextureAspect,
    data: Vec<u8>,
    layout: wgpu::TexelCopyBufferLayout,
    size: wgpu::Extent3d,
}

impl GpuWrites {
    /// Queues what `queue.write_texture(destination, data, layout, size)` would write.
    pub fn write_texture(
        &mut self,
        destination: wgpu::TexelCopyTextureInfo<'_>,
        data: &[u8],
        layout: wgpu::TexelCopyBufferLayout,
        size: wgpu::Extent3d,
    ) {
        self.textures.push(TextureWrite {
            texture: destination.texture.clone(),
            mip_level: destination.mip_level,
            origin: destination.origin,
            aspect: destination.aspect,
            data: data.to_vec(),
            layout,
            size,
        });
    }

    /// Queues a copy of level `from_level` of `from` into level `to_level` of `to`, `size`
    /// texels (whole blocks for a block-compressed format).
    pub fn copy_texture(
        &mut self,
        from: &wgpu::Texture,
        from_level: u32,
        to: &wgpu::Texture,
        to_level: u32,
        size: wgpu::Extent3d,
    ) {
        self.copies.push(TextureCopy {
            from: from.clone(),
            from_level,
            to: to.clone(),
            to_level,
            size,
        });
    }

    /// How many writes and copies are waiting.
    pub fn len(&self) -> usize {
        self.textures.len() + self.copies.len()
    }

    /// Makes the copies, in one command buffer submitted at once (the uploads' own writes into
    /// the textures they copy into are flushed before it), then the writes, in the order they
    /// were queued. The frame calls this at the start of the draw of the packet that carried
    /// them, before it records anything.
    pub fn apply(self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if !self.copies.is_empty() {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ackee texture residency copies"),
            });
            for copy in &self.copies {
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &copy.from,
                        mip_level: copy.from_level,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &copy.to,
                        mip_level: copy.to_level,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    copy.size,
                );
            }
            queue.submit([encoder.finish()]);
        }
        for write in self.textures {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &write.texture,
                    mip_level: write.mip_level,
                    origin: write.origin,
                    aspect: write.aspect,
                },
                &write.data,
                write.layout,
                write.size,
            );
        }
    }
}

/// A packet carries its changes to whichever thread draws it (not on the web, where wgpu's
/// handles are not `Send`).
#[cfg(not(target_arch = "wasm32"))]
const _: () = {
    const fn sendable<T: Send + 'static>() {}
    sendable::<AssetChanges>();
};
