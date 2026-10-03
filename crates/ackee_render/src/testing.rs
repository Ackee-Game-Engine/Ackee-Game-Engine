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
    /// Group 3 for a mesh morphing in the vertex shader: the palette, the eight (slot, weight)
    /// pairs and the delta texture. The only texture the forward pass's *vertex* stage has
    /// ever bound, which is a limit of its own and one nothing was counting.
    Morph { full: bool, skinned: bool },
}

/// The Downlevel tier's frame group, which is the one with a limit worth counting against.
pub const FRAME_GROUP: Group = Group::Frame { full: false };
/// The Downlevel tier's material group.
pub const MATERIAL_GROUP: Group = Group::Material { full: false };
/// The Full tier's, for comparison.
pub const FULL_FRAME_GROUP: Group = Group::Frame { full: true };
/// The Full tier's material group.
pub const FULL_MATERIAL_GROUP: Group = Group::Material { full: true };
/// The Downlevel tier's morph group, for a draw that is skinned as well as morphing, which is
/// the widest of the four.
pub const MORPH_GROUP: Group = Group::Morph {
    full: false,
    skinned: true,
};

fn entries(group: Group) -> Vec<wgpu::BindGroupLayoutEntry> {
    match group {
        // Ray queries and mesh shaders add to the Full tier only, and neither is a thing a
        // Downlevel device has, so the count below is the tier's floor either way.
        Group::Frame { full } => crate::clustered::gpu::frame_layout_entries(full, false, false),
        Group::Material { full } => crate::renderer::material_layout_entries(full, full),
        Group::Morph { full, skinned } => crate::morphs::morph_layout_entries(full, skinned),
    }
}

fn textures_in(group: Group, stage: wgpu::ShaderStages) -> u32 {
    entries(group)
        .iter()
        .filter(|entry| matches!(entry.ty, wgpu::BindingType::Texture { .. }))
        .filter(|entry| entry.visibility.contains(stage))
        .count() as u32
}

/// How many sampled textures a group declares in the fragment stage.
///
/// The limit is per stage, so this is counted per stage: samplers, uniform buffers and storage
/// buffers have limits of their own and are not what this counts;
/// `max_sampled_textures_per_shader_stage` is the one the forward pass is closest to.
pub fn sampled_textures(group: Group) -> u32 {
    textures_in(group, wgpu::ShaderStages::FRAGMENT)
}

/// The same for the vertex stage, which has a budget of its own and until the blendshape
/// vertex path had nothing in it at all.
pub fn vertex_sampled_textures(group: Group) -> u32 {
    textures_in(group, wgpu::ShaderStages::VERTEX)
}

/// Mean structural similarity of two frames' luminance over 8×8 windows: the measure the
/// repository uses between tiers (the villa's Downlevel frame against its Full one) and between
/// backends (Phase 28a), where byte parity is not promised. 1 is identical.
///
/// # Panics
///
/// When the frames differ in size.
pub fn ssim(a: &ackee_asset::ImageData, b: &ackee_asset::ImageData) -> f64 {
    assert_eq!(
        (a.width, a.height),
        (b.width, b.height),
        "the frames are the same size"
    );
    let luma = |image: &ackee_asset::ImageData, x: u32, y: u32| {
        let p = image.pixel(x, y);
        0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
    };
    let (c1, c2) = ((0.01 * 255.0f64).powi(2), (0.03 * 255.0f64).powi(2));
    let mut total = 0.0;
    let mut windows = 0u32;
    for wy in (0..a.height.saturating_sub(8)).step_by(8) {
        for wx in (0..a.width.saturating_sub(8)).step_by(8) {
            let (mut ma, mut mb, mut va, mut vb, mut cov) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for y in wy..wy + 8 {
                for x in wx..wx + 8 {
                    ma += luma(a, x, y);
                    mb += luma(b, x, y);
                }
            }
            ma /= 64.0;
            mb /= 64.0;
            for y in wy..wy + 8 {
                for x in wx..wx + 8 {
                    let (da, db) = (luma(a, x, y) - ma, luma(b, x, y) - mb);
                    va += da * da;
                    vb += db * db;
                    cov += da * db;
                }
            }
            let (va, vb, cov) = (va / 63.0, vb / 63.0, cov / 63.0);
            total += ((2.0 * ma * mb + c1) * (2.0 * cov + c2))
                / ((ma * ma + mb * mb + c1) * (va + vb + c2));
            windows += 1;
        }
    }
    if windows == 0 {
        return 1.0;
    }
    total / f64::from(windows)
}

/// The mean absolute difference between two frames, in 8-bit levels per colour channel (alpha
/// left out), as `tests/meshlets_d3d12.rs` measures D3D12 against Vulkan.
///
/// # Panics
///
/// When the frames differ in size.
pub fn mean_error(a: &ackee_asset::ImageData, b: &ackee_asset::ImageData) -> f64 {
    assert_eq!(a.rgba8.len(), b.rgba8.len(), "the frames are the same size");
    let pixels = a.rgba8.len() / 4;
    if pixels == 0 {
        return 0.0;
    }
    let total: u64 = a
        .rgba8
        .chunks(4)
        .zip(b.rgba8.chunks(4))
        .map(|(x, y)| {
            x[..3]
                .iter()
                .zip(&y[..3])
                .map(|(p, q)| u64::from(p.abs_diff(*q)))
                .sum::<u64>()
        })
        .sum();
    total as f64 / (pixels * 3) as f64
}
