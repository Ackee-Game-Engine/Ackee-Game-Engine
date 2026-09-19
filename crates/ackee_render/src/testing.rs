//! What the renderer declares, countable without a device.
//!
//! The forward pass's bind group layouts are built against a hard per-tier limit, and the one
//! that bites -- sixteen sampled textures a fragment stage on a WebGL2-class device -- cannot
//! be checked on the machines the tests run on: the renderer raises the limit to whatever the
//! adapter offers, and every desktop GPU offers far more. So the lists are built here as data
//! and counted, which is a check that runs everywhere.
//!
//! See `crates/ackee_render/tests/binding_budget.rs`.

/// One of the forward pass's bind group layouts, at one tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// Group 0: the lights, the shadows, the environment and the sky.
    Frame { full: bool },
    /// Group 1: the material's own maps.
    Material { full: bool },
}

/// The Downlevel tier's frame group, which is the one with a limit worth counting against.
pub const FRAME_GROUP: Group = Group::Frame { full: false };
/// The Downlevel tier's material group.
pub const MATERIAL_GROUP: Group = Group::Material { full: false };
/// The Full tier's, for comparison.
pub const FULL_FRAME_GROUP: Group = Group::Frame { full: true };
/// The Full tier's material group.
pub const FULL_MATERIAL_GROUP: Group = Group::Material { full: true };

/// How many sampled textures a group declares.
///
/// Samplers, uniform buffers and storage buffers have limits of their own and are not what this
/// counts; `max_sampled_textures_per_shader_stage` is the one the forward pass is closest to.
pub fn sampled_textures(group: Group) -> u32 {
    let entries = match group {
        // Ray queries and mesh shaders add to the Full tier only, and neither is a thing a
        // Downlevel device has, so the count below is the tier's floor either way.
        Group::Frame { full } => crate::clustered::gpu::frame_layout_entries(full, false, false),
        Group::Material { full } => crate::renderer::material_layout_entries(full),
    };
    entries
        .iter()
        .filter(|entry| matches!(entry.ty, wgpu::BindingType::Texture { .. }))
        .count() as u32
}
