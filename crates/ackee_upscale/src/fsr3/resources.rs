//! The FSR 3.1 context's internal resources (the SDK's `internalSurfaceDesc`), allocated for a
//! maximum render size and an upscale size.
//!
//! WebGPU has no 16-bit float or 8-bit single-channel storage formats and no texture atomics,
//! so some resources change format. What each holds is what the SDK's holds:
//!
//! | SDK resource | SDK format | Here |
//! |---|---|---|
//! | Dilated motion vectors | `R16G16_FLOAT` | `Rg32Float`, rounded to half on store |
//! | Dilated depth | `R32_FLOAT` | `R32Float` |
//! | Reconstructed previous nearest depth | `R32_UINT`, `InterlockedMin` | a `u32` storage buffer, `atomicMax` of `asuint(1.0) - asuint(depth)` |
//! | Farthest depth (`IntermediateFp16x1`) | `R16_FLOAT` | `R32Float`, rounded to half on store |
//! | Luma 1 and 2 (current and previous luma) | `R16_FLOAT` | `Rgba16Float` (sampled with filtering) |
//! | Luma history 1 and 2 | `R16G16B16A16_FLOAT` | `Rgba16Float` |
//! | Luma instability (`IntermediateFp16x1`) | `R16_FLOAT` | `Rgba16Float` (sampled) |
//! | Accumulation 1 and 2 | `R8_UNORM` | `Rgba8Unorm` (sampled) |
//! | Dilated reactive masks | `R8G8B8A8_UNORM` | `Rgba8Unorm` |
//! | Shading change | `R8_UNORM`, half size | `Rgba8Unorm`, half size |
//! | Farthest depth mip 1 | `R16_FLOAT`, half size | `Rgba16Float` (sampled) |
//! | SPD mips | `R16G16_FLOAT`, half size, every mip | `Rgba16Float`, mips 0 to 2 (the only ones read) |
//! | SPD mip 5 (the luma pyramid's) | the same texture | a `vec2<f32>` storage buffer, rounded to half |
//! | New locks | `R8_UNORM`, upscale size | an `f32` storage buffer, rounded to 1/255 |
//! | Internal upscaled colour 1 and 2 | `R16G16B16A16_FLOAT` | `Rgba16Float` |
//! | Frame info | `R32G32B32A32_FLOAT`, 1x1 | a `vec4<f32>` storage buffer |
//!
//! The SDK aliases farthest depth and luma instability in one texture; they are separate here.
//! wgpu zero-initialises every resource, so nothing is read before it is written.

/// A texture and its view of every mip.
pub(crate) struct Texture {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
}

fn texture(
    device: &wgpu::Device,
    label: &str,
    size: [u32; 2],
    format: wgpu::TextureFormat,
    mips: u32,
) -> Texture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size[0].max(1),
            height: size[1].max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        // Render attachment for the clears, which WebGPU has no other way to do for a texture.
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    Texture { texture, view }
}

fn storage_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(16),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// How many SPD mips the shading change reads (and the pyramid writes).
pub(crate) const SPD_MIPS: u32 = 3;

pub(crate) struct Resources {
    pub max_render_size: [u32; 2],
    pub upscale_size: [u32; 2],
    pub dilated_motion_vectors: Texture,
    pub dilated_depth: Texture,
    pub farthest_depth: Texture,
    /// FSR3UPSCALER_Luma1 and 2: this frame's luma and the last frame's, alternately.
    pub luma: [Texture; 2],
    pub luma_history: [Texture; 2],
    pub luma_instability: Texture,
    pub accumulation: [Texture; 2],
    pub dilated_reactive_masks: Texture,
    pub shading_change: Texture,
    pub farthest_depth_mip1: Texture,
    pub spd_mips: Texture,
    /// One storage view per SPD mip.
    pub spd_mip_views: [wgpu::TextureView; SPD_MIPS as usize],
    pub internal_upscaled: [Texture; 2],
    pub reconstructed_depth: wgpu::Buffer,
    pub spd_mip5: wgpu::Buffer,
    pub new_locks: wgpu::Buffer,
    pub frame_info: wgpu::Buffer,
}

impl Resources {
    pub fn new(device: &wgpu::Device, max_render_size: [u32; 2], upscale_size: [u32; 2]) -> Self {
        use wgpu::TextureFormat::*;
        let render = max_render_size;
        // maxRenderSizeDiv2
        let half = [(render[0] / 2).max(1), (render[1] / 2).max(1)];
        // The SPD mips need three levels, so at least four texels a side.
        let spd = [half[0].max(4), half[1].max(4)];
        let pair = |label: &str, size, format| {
            [
                texture(device, &format!("{label} 1"), size, format, 1),
                texture(device, &format!("{label} 2"), size, format, 1),
            ]
        };
        let spd_mips = texture(device, "ackee fsr3 spd mips", spd, Rgba16Float, SPD_MIPS);
        let spd_mip_views = std::array::from_fn(|mip| {
            spd_mips.texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some("ackee fsr3 spd mip"),
                base_mip_level: mip as u32,
                mip_level_count: Some(1),
                ..Default::default()
            })
        });
        let mip5 = super::constants::spd_mip5_size(render);
        Self {
            max_render_size,
            upscale_size,
            dilated_motion_vectors: texture(
                device,
                "ackee fsr3 dilated motion",
                render,
                Rg32Float,
                1,
            ),
            dilated_depth: texture(device, "ackee fsr3 dilated depth", render, R32Float, 1),
            farthest_depth: texture(device, "ackee fsr3 farthest depth", render, R32Float, 1),
            luma: pair("ackee fsr3 luma", render, Rgba16Float),
            luma_history: pair("ackee fsr3 luma history", render, Rgba16Float),
            luma_instability: texture(
                device,
                "ackee fsr3 luma instability",
                render,
                Rgba16Float,
                1,
            ),
            accumulation: pair("ackee fsr3 accumulation", render, Rgba8Unorm),
            dilated_reactive_masks: texture(
                device,
                "ackee fsr3 dilated reactive masks",
                render,
                Rgba8Unorm,
                1,
            ),
            shading_change: texture(device, "ackee fsr3 shading change", half, Rgba8Unorm, 1),
            farthest_depth_mip1: texture(
                device,
                "ackee fsr3 farthest depth mip 1",
                half,
                Rgba16Float,
                1,
            ),
            spd_mips,
            spd_mip_views,
            internal_upscaled: pair("ackee fsr3 internal upscaled", upscale_size, Rgba16Float),
            reconstructed_depth: storage_buffer(
                device,
                "ackee fsr3 reconstructed previous nearest depth",
                4 * u64::from(render[0]) * u64::from(render[1]),
            ),
            spd_mip5: storage_buffer(
                device,
                "ackee fsr3 spd mip 5",
                8 * u64::from(mip5[0]) * u64::from(mip5[1]),
            ),
            new_locks: storage_buffer(
                device,
                "ackee fsr3 new locks",
                4 * u64::from(upscale_size[0]) * u64::from(upscale_size[1]),
            ),
            frame_info: storage_buffer(device, "ackee fsr3 frame info", 16),
        }
    }
}
