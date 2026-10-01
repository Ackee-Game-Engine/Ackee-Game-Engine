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
//! | Game motion vector field X and Y | `R32_UINT` x2, `InterlockedMax` | two `u32` buffers, X and Y (see below) |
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
//!
//! # Sizes
//!
//! Every buffer is bound whole, so each must fit the device's `max_storage_buffer_binding_size`
//! (wgpu's 128 MiB default, which Ackee requests) and its `max_buffer_size`. The largest are
//! the four at 4 bytes a texel of the maximum render size: the two reconstructed depths and the
//! game vector field's X and Y. Under 128 MiB they fit up to 33,554,432 texels (8K, 7680x4320,
//! is 33,177,600, and so is a 5K display with a 1.5x maximum render size). The display-sized
//! buffers are smaller: the inpainting pyramid is about 2.7 bytes a display texel, the luma
//! pyramids 1.3. [`check_limits`] finds a buffer that would not fit before anything is made, and
//! the generator fails the frame with it instead of raising a validation error.
//!
//! The game vector field was one buffer with X and Y interleaved, 8 bytes a texel, which a
//! render size over 16,777,216 texels took past 128 MiB: a 5760x3240 window (`--window-size
//! 3840x2160` on a display scaled to 150%) panicked on its first generated frame. Two buffers
//! are also the SDK's own layout; they cost the passes that read the field a fifth storage
//! buffer (see `pipelines.rs`).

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

/// What a buffer of `size` bytes is allocated as: rounded up to a whole word pair, and never
/// empty (a binding cannot be).
pub(crate) fn allocation(size: u64) -> u64 {
    size.max(16).next_multiple_of(8)
}

fn storage_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: allocation(size),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// The bytes each storage buffer holds for one [`Layout`], before [`allocation`] rounds them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BufferSizes {
    /// Each of the two reconstructed depths and each of the game vector field's X and Y: a
    /// `u32` a texel of the maximum render size.
    pub render: u64,
    /// X and Y interleaved, a side of `display / 8 + 1`.
    pub optical_flow_motion_vector_field: u64,
    pub counters: u64,
    pub inpainting_pyramid: u64,
    /// Each frame's.
    pub luma: u64,
    /// Each set's.
    pub flow: u64,
    pub optical_flow_vector: u64,
    pub scd_histogram: u64,
    pub scd_previous_histogram: u64,
    pub scd: u64,
}

impl BufferSizes {
    pub fn new(layout: &Layout) -> Self {
        let texels = |size: [u32; 2]| u64::from(size[0]) * u64::from(size[1]);
        Self {
            render: 4 * texels(layout.max_render_size),
            optical_flow_motion_vector_field: 8 * texels(layout.optical_flow_field_size),
            counters: 8,
            inpainting_pyramid: 8 * u64::from(layout.pyramid_texels),
            luma: 4 * u64::from(layout.luma_words),
            flow: 8 * u64::from(layout.flow_vectors),
            optical_flow_vector: 8 * texels(layout.optical_flow_vector_size()),
            scd_histogram: 4 * u64::from(SCD_HISTOGRAM_SIZE),
            scd_previous_histogram: 8 * u64::from(SCD_HISTOGRAM_SIZE),
            scd: 6 * 4,
        }
    }

    /// Every kind of buffer, by what a message calls it.
    pub fn named(&self) -> [(&'static str, u64); 10] {
        [
            (
                "reconstructed depths and game vector field (each)",
                self.render,
            ),
            (
                "optical flow vector field",
                self.optical_flow_motion_vector_field,
            ),
            ("counters", self.counters),
            ("inpainting pyramid", self.inpainting_pyramid),
            ("luma pyramid", self.luma),
            ("optical flow levels", self.flow),
            ("optical flow output", self.optical_flow_vector),
            ("scene change histogram", self.scd_histogram),
            (
                "previous scene change histogram",
                self.scd_previous_histogram,
            ),
            ("scene change state", self.scd),
        ]
    }
}

/// The largest buffer a pass can bind whole on a device with `limits`.
pub(crate) fn binding_limit(limits: &wgpu::Limits) -> u64 {
    limits
        .max_storage_buffer_binding_size
        .min(limits.max_buffer_size)
}

/// Whether every buffer for `layout` can be made and bound whole on a device with `limits`;
/// the first that cannot otherwise, as a reason for the log.
pub(crate) fn check_limits(layout: &Layout, limits: &wgpu::Limits) -> Result<(), String> {
    let limit = binding_limit(limits);
    for (name, size) in BufferSizes::new(layout).named() {
        let bytes = allocation(size);
        if bytes > limit {
            let [rw, rh] = layout.max_render_size;
            let [dw, dh] = layout.display_size;
            return Err(format!(
                "the {name} would take {bytes} bytes at a maximum render size of {rw}x{rh} and \
                 a display size of {dw}x{dh}, over the device's storage buffer binding limit of \
                 {limit} bytes"
            ));
        }
    }
    Ok(())
}

/// Every resource the port keeps, for one [`Layout`] and the formats of the current frame and the
/// intermediate.
pub(crate) struct Resources {
    pub layout: Layout,
    pub dilated_depth: Texture,
    pub dilated_motion_vectors: Texture,
    pub reconstructed_depth_previous_frame: wgpu::Buffer,
    pub reconstructed_depth_interpolated_frame: wgpu::Buffer,
    /// X, then Y: the SDK's two surfaces.
    pub game_motion_vector_field: [wgpu::Buffer; 2],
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
        let sizes = BufferSizes::new(&layout);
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
                sizes.render,
            ),
            reconstructed_depth_interpolated_frame: storage_buffer(
                device,
                "ackee frame generation reconstructed interpolated depth",
                sizes.render,
            ),
            game_motion_vector_field: ["x", "y"].map(|axis| {
                storage_buffer(
                    device,
                    &format!("ackee frame generation game vector field {axis}"),
                    sizes.render,
                )
            }),
            optical_flow_motion_vector_field: storage_buffer(
                device,
                "ackee frame generation optical flow vector field",
                sizes.optical_flow_motion_vector_field,
            ),
            disocclusion_mask: texture(
                device,
                "ackee frame generation disocclusion mask",
                render,
                wgpu::TextureFormat::Rgba8Unorm,
                storage,
            ),
            counters: storage_buffer(device, "ackee frame generation counters", sizes.counters),
            inpainting_pyramid: storage_buffer(
                device,
                "ackee frame generation inpainting pyramid",
                sizes.inpainting_pyramid,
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
                    sizes.luma,
                )
            }),
            flow: std::array::from_fn(|i| {
                storage_buffer(
                    device,
                    &format!("ackee optical flow vectors {}", i + 1),
                    sizes.flow,
                )
            }),
            optical_flow_vector: storage_buffer(
                device,
                "ackee optical flow output",
                sizes.optical_flow_vector,
            ),
            scd_histogram: storage_buffer(
                device,
                "ackee optical flow scd histogram",
                sizes.scd_histogram,
            ),
            scd_previous_histogram: storage_buffer(
                device,
                "ackee optical flow scd previous histogram",
                sizes.scd_previous_histogram,
            ),
            scd: storage_buffer(device, "ackee optical flow scd", sizes.scd),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Ackee's device asks for: wgpu's downlevel defaults, whose binding limit is the
    /// portable default's, 128 MiB.
    fn engine_limits() -> wgpu::Limits {
        let limits = wgpu::Limits::downlevel_defaults();
        assert_eq!(limits.max_storage_buffer_binding_size, 128 << 20);
        assert_eq!(
            limits.max_storage_buffer_binding_size,
            wgpu::Limits::default().max_storage_buffer_binding_size
        );
        limits
    }

    #[test]
    fn a_5760x3240_frame_fits_with_each_field_in_its_own_buffer() {
        // The window that panicked: 3840x2160 logical pixels at 150%, rendered at its size.
        let layout = Layout::new([5760, 3240], [5760, 3240]);
        let sizes = BufferSizes::new(&layout);
        assert_eq!(sizes.render, 74_649_600);
        // Interleaved, the field was twice that: 149,299,200 bytes, over 128 MiB.
        assert!(2 * sizes.render > binding_limit(&engine_limits()));
        assert_eq!(check_limits(&layout, &engine_limits()), Ok(()));
        // A 4K display with a maximum render size of 1.5x.
        let layout = Layout::new([3840, 2160], [5760, 3240]);
        assert_eq!(check_limits(&layout, &engine_limits()), Ok(()));
    }

    #[test]
    fn every_buffer_fits_up_to_8k_and_larger_frames_fail_with_a_reason() {
        let limits = engine_limits();
        let limit = binding_limit(&limits);
        for (display, render) in [
            ([1920, 1080], [1280, 720]),
            ([3840, 2160], [3840, 2160]),
            ([3840, 2160], [5760, 3240]),
            // 5K with a 1.5x maximum render size, and 8K: 33,177,600 texels at 4 bytes.
            ([5120, 2880], [7680, 4320]),
            ([7680, 4320], [7680, 4320]),
            ([7680, 4320], [3840, 2160]),
        ] {
            let layout = Layout::new(display, render);
            for (name, size) in BufferSizes::new(&layout).named() {
                assert!(
                    allocation(size) <= limit,
                    "{display:?} from {render:?}: the {name} takes {size} bytes"
                );
            }
            assert_eq!(check_limits(&layout, &limits), Ok(()));
        }
        // An 8K display with a 1.5x maximum render size, and the largest render size that
        // fits plus a row.
        for (display, render) in [([7680, 4320], [11520, 6480]), ([8192, 4096], [8192, 4097])] {
            let layout = Layout::new(display, render);
            let error = check_limits(&layout, &limits).expect_err("too large");
            assert!(
                error.contains("game vector field") && error.contains(&limit.to_string()),
                "{error}"
            );
        }
        // A device that offers more takes it.
        let raised = wgpu::Limits {
            max_storage_buffer_binding_size: 1 << 30,
            max_buffer_size: 1 << 30,
            ..limits.clone()
        };
        let layout = Layout::new([7680, 4320], [11520, 6480]);
        assert_eq!(check_limits(&layout, &raised), Ok(()));
        // The binding is held to the buffer size too.
        let small_buffers = wgpu::Limits {
            max_buffer_size: 64 << 20,
            ..limits
        };
        let layout = Layout::new([5760, 3240], [5760, 3240]);
        assert!(check_limits(&layout, &small_buffers).is_err());
    }

    #[test]
    fn the_resources_are_the_sizes_checked() {
        let layout = Layout::new([1920, 1080], [1280, 720]);
        let sizes = BufferSizes::new(&layout);
        assert_eq!(sizes.render, 4 * 1280 * 720);
        assert_eq!(sizes.optical_flow_motion_vector_field, 8 * 241 * 136);
        assert_eq!(sizes.optical_flow_vector, 8 * 240 * 135);
        assert_eq!(
            sizes.inpainting_pyramid,
            8 * u64::from(layout.pyramid_texels)
        );
        assert_eq!(allocation(sizes.counters), 16);
        assert_eq!(allocation(sizes.scd), 24);
    }
}
