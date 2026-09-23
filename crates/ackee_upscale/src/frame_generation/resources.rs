//! The frame generation's internal resources: the frame interpolation context's
//! (`internalSurfaceDesc` in `ffx_frameinterpolation.cpp`), the optical flow context's (the same in
//! `ffx_opticalflow.cpp`), the surfaces FSR 3 shares between them and its upscaler
//! (`ffxFrameInterpolationGetSharedResourceDescriptions`, `ffxOpticalflowGetSharedResourceDescriptions`),
//! and the port's own intermediate.
//!
//! WebGPU has no texture atomics, no 8- or 16-bit integer storage formats and binds at most four
//! storage textures to a pass, so most surfaces become storage buffers. What each holds is what
//! the SDK's holds:
//!
//! | SDK resource | SDK format | Here |
//! |---|---|---|
//! | Dilated depth (shared) | `R32_FLOAT`, max render size | `R32Float` |
//! | Dilated motion vectors (shared) | `R16G16_FLOAT` | `Rg32Float`, rounded to half on store |
//! | Reconstructed previous nearest depth (shared) | `R32_UINT`, `InterlockedMin` | a `u32` buffer, `atomicMax` of `asuint(1.0) - asuint(depth)` |
//! | Reconstructed depth, interpolated frame | `R32_UINT`, `InterlockedMin` | the same |
//! | Game motion vector field X and Y | `R32_UINT` x2, `InterlockedMax` | one `u32` buffer, X and Y interleaved |
//! | Optical flow motion vector field X and Y | `R32_UINT` x2 | one `u32` buffer, X and Y interleaved, `display / 8 + 1` a side |
//! | Disocclusion mask | `R8G8_UNORM` | `Rgba8Unorm` |
//! | Counters | a 2-`u32` structured buffer | the same |
//! | Inpainting pyramid | `R16G16B16A16_FLOAT`, display / 2, every mip | one buffer of half-precision texels, every mip |
//! | Previous interpolation source | the back buffer's format | the current frame's format |
//! | (the output, read and written in place) | the output's format | an intermediate texture (see `mod.rs`) |
//! | Optical flow input 1 and 2, levels 0 to 6 | `R8_UINT` x14 | one buffer per frame, four pixels to a word |
//! | Optical flow 1 and 2, levels 0 to 6 | `R16G16_SINT` x14 | one buffer per set, `vec2<i32>` |
//! | Optical flow vector (shared) | `R16G16_SINT`, display / 8 | a `vec2<i32>` buffer |
//! | SCD histogram | `R32_UINT`, 2304 | a `u32` buffer |
//! | SCD previous histogram | `R32_FLOAT`, 2304 | an `f32` buffer of twice that (see `of_scd_divergence.wgsl`) |
//! | SCD temp and SCD output (shared) | `R32_UINT`, 3 each | one `u32` buffer, the output then the temp |
//!
//! wgpu zero-initialises every resource.

use super::constants::{Layout, SCD_HISTOGRAM_SIZE};

/// A texture and its view.
pub(crate) struct Texture {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
}

pub(crate) fn texture(
    device: &wgpu::Device,
    label: &str,
    size: [u32; 2],
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> Texture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size[0].max(1),
            height: size[1].max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    Texture { texture, view }
}

fn storage_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        // Rounded up to a whole word pair, and never empty (a binding cannot be).
        size: size.max(16).next_multiple_of(8),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Every resource the port keeps, for one [`Layout`] and the formats of the current frame and the
/// intermediate.
pub(crate) struct Resources {
    pub layout: Layout,
    pub dilated_depth: Texture,
    pub dilated_motion_vectors: Texture,
    pub reconstructed_depth_previous_frame: wgpu::Buffer,
    pub reconstructed_depth_interpolated_frame: wgpu::Buffer,
    pub game_motion_vector_field: wgpu::Buffer,
    pub optical_flow_motion_vector_field: wgpu::Buffer,
    pub disocclusion_mask: Texture,
    pub counters: wgpu::Buffer,
    pub inpainting_pyramid: wgpu::Buffer,
    pub previous_interpolation_source: Texture,
    /// The interpolation pass's colour and inpainting weight.
    pub interpolated: Texture,
    /// The generated frame, when the output cannot be written from a compute shader and is
    /// copied into by a draw.
    pub staging_output: Option<Texture>,
    /// This frame's and the last frame's luma pyramids, alternately.
    pub luma: [wgpu::Buffer; 2],
    /// The optical flow's two sets of levels.
    pub flow: [wgpu::Buffer; 2],
    pub optical_flow_vector: wgpu::Buffer,
    pub scd_histogram: wgpu::Buffer,
    pub scd_previous_histogram: wgpu::Buffer,
    pub scd: wgpu::Buffer,
}

impl Resources {
    pub fn new(
        device: &wgpu::Device,
        layout: Layout,
        current_format: wgpu::TextureFormat,
        intermediate_format: wgpu::TextureFormat,
        staging: bool,
    ) -> Self {
        use wgpu::TextureUsages as U;
        let render = layout.max_render_size;
        let display = layout.display_size;
        let render_texels = u64::from(render[0]) * u64::from(render[1]);
        let field = layout.optical_flow_field_size;
        let field_texels = u64::from(field[0]) * u64::from(field[1]);
        let flow_vector = layout.optical_flow_vector_size();
        let storage = U::STORAGE_BINDING | U::TEXTURE_BINDING;
        Self {
            layout,
            dilated_depth: texture(
                device,
                "ackee frame generation dilated depth",
                render,
                wgpu::TextureFormat::R32Float,
                storage,
            ),
            dilated_motion_vectors: texture(
                device,
                "ackee frame generation dilated motion",
                render,
                wgpu::TextureFormat::Rg32Float,
                storage,
            ),
            reconstructed_depth_previous_frame: storage_buffer(
                device,
                "ackee frame generation reconstructed previous depth",
                4 * render_texels,
            ),
            reconstructed_depth_interpolated_frame: storage_buffer(
                device,
                "ackee frame generation reconstructed interpolated depth",
                4 * render_texels,
            ),
            game_motion_vector_field: storage_buffer(
                device,
                "ackee frame generation game vector field",
                8 * render_texels,
            ),
            optical_flow_motion_vector_field: storage_buffer(
                device,
                "ackee frame generation optical flow vector field",
                8 * field_texels,
            ),
            disocclusion_mask: texture(
                device,
                "ackee frame generation disocclusion mask",
                render,
                wgpu::TextureFormat::Rgba8Unorm,
                storage,
            ),
            counters: storage_buffer(device, "ackee frame generation counters", 8),
            inpainting_pyramid: storage_buffer(
                device,
                "ackee frame generation inpainting pyramid",
                8 * u64::from(layout.pyramid_texels),
            ),
            previous_interpolation_source: texture(
                device,
                "ackee frame generation previous frame",
                display,
                current_format,
                U::TEXTURE_BINDING | U::COPY_DST,
            ),
            interpolated: texture(
                device,
                "ackee frame generation interpolated",
                display,
                intermediate_format,
                storage,
            ),
            staging_output: staging.then(|| {
                texture(
                    device,
                    "ackee frame generation staging output",
                    display,
                    intermediate_format,
                    storage,
                )
            }),
            luma: std::array::from_fn(|i| {
                storage_buffer(
                    device,
                    &format!("ackee optical flow luma {}", i + 1),
                    4 * u64::from(layout.luma_words),
                )
            }),
            flow: std::array::from_fn(|i| {
                storage_buffer(
                    device,
                    &format!("ackee optical flow vectors {}", i + 1),
                    8 * u64::from(layout.flow_vectors),
                )
            }),
            optical_flow_vector: storage_buffer(
                device,
                "ackee optical flow output",
                8 * u64::from(flow_vector[0]) * u64::from(flow_vector[1]),
            ),
            scd_histogram: storage_buffer(
                device,
                "ackee optical flow scd histogram",
                4 * u64::from(SCD_HISTOGRAM_SIZE),
            ),
            scd_previous_histogram: storage_buffer(
                device,
                "ackee optical flow scd previous histogram",
                8 * u64::from(SCD_HISTOGRAM_SIZE),
            ),
            scd: storage_buffer(device, "ackee optical flow scd", 6 * 4),
        }
    }
}
