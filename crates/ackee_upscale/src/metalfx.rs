//! Apple MetalFX's spatial upscaler, in place of [`crate::fsr1`] on an Apple GPU that runs it.
//!
//! It takes what FSR 1 takes, the tonemapped frame at the render size, and needs no depth,
//! motion or history. Off until a game asks for it ([`set_wanted`], the graphics setting
//! `spatial_upscaler`), for the whole process as [`crate::dlss`]'s library is. Where it is not there, or
//! will not start, [`MetalFx::record`] says so and the caller draws with FSR 1.
//!
//! MetalFX encodes into a Metal command buffer of its own, spliced into the frame
//! ([`crate::FrameCommands::splice`]). It writes the output itself where that is a texture it can
//! be given, and otherwise one of its own, copied to the output with one full-screen pass.

use std::sync::atomic::{AtomicU8, Ordering};

/// What takes a frame without a temporal upscaler to the window's size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum SpatialUpscaler {
    /// FSR 1 in the upscaling anti-aliasing modes, after TAA, and the composite's linear
    /// stretch in the others.
    #[default]
    Auto = 0,
    /// FSR 1 in every mode, after whatever anti-aliasing the mode has: FXAA before it costs a
    /// phone far less than TAA.
    Fsr1 = 1,
    /// The same with MetalFX, or FSR 1 where there is none.
    MetalFx = 2,
}

impl SpatialUpscaler {
    /// The one numbered `index`, as the graphics setting `spatial_upscaler` numbers them.
    pub fn from_index(index: f32) -> Option<Self> {
        [Self::Auto, Self::Fsr1, Self::MetalFx]
            .into_iter()
            .find(|s| f32::from(*s as u8) == index)
    }
}

static WANTED: AtomicU8 = AtomicU8::new(0);

/// Chooses the spatial upscaler, from the next frame.
pub fn set_wanted(upscaler: SpatialUpscaler) {
    WANTED.store(upscaler as u8, Ordering::Relaxed);
}

/// The spatial upscaler chosen.
pub fn wanted() -> SpatialUpscaler {
    SpatialUpscaler::from_index(f32::from(WANTED.load(Ordering::Relaxed))).unwrap_or_default()
}

/// One upscale's inputs.
#[derive(Clone, Copy, Debug)]
pub struct MetalFxFrame<'a> {
    /// The tonemapped frame, all of its texture.
    pub source: &'a wgpu::TextureView,
    /// Where the result goes, in the source's format.
    pub output: &'a wgpu::TextureView,
    pub output_size: [u32; 2],
}

#[cfg(not(all(target_vendor = "apple", not(target_abi = "sim"))))]
mod imp {
    /// MetalFX is Apple's.
    pub fn supported() -> bool {
        false
    }

    /// Never made anywhere but on an Apple device.
    #[derive(Debug, Default)]
    pub struct MetalFx;

    impl MetalFx {
        /// Draws nothing: there is no MetalFX here.
        pub fn record(
            &mut self,
            _device: &wgpu::Device,
            _frame: &mut dyn crate::FrameCommands,
            _inputs: &super::MetalFxFrame<'_>,
        ) -> bool {
            false
        }
    }
}

#[cfg(all(target_vendor = "apple", not(target_abi = "sim")))]
mod imp {
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2_metal::{MTLCreateSystemDefaultDevice, MTLPixelFormat};
    use objc2_metal_fx::{
        MTLFXSpatialScaler, MTLFXSpatialScalerBase, MTLFXSpatialScalerColorProcessingMode,
        MTLFXSpatialScalerDescriptor,
    };
    use wgpu::hal::api::Metal;

    /// Whether this device's GPU runs MetalFX's spatial upscaler.
    pub fn supported() -> bool {
        static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *SUPPORTED.get_or_init(|| {
            MTLCreateSystemDefaultDevice().is_some_and(|device| {
                // SAFETY: a class method asked about a live device.
                unsafe { MTLFXSpatialScalerDescriptor::supportsDevice(&device) }
            })
        })
    }

    /// What MetalFX asks of the texture it writes.
    const WRITABLE: wgpu::TextureUsages =
        wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::TEXTURE_BINDING);

    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Key {
        format: wgpu::TextureFormat,
        input: [u32; 2],
        output: [u32; 2],
        /// MetalFX writes the output itself.
        direct: bool,
    }

    struct Made {
        key: Key,
        scaler: Retained<ProtocolObject<dyn MTLFXSpatialScaler>>,
        /// The texture written where the output cannot be, and what copies it there.
        own: Option<(wgpu::TextureView, wgpu::util::TextureBlitter)>,
    }

    // SAFETY: a scaler belongs to one `MetalFx`, which encodes with it through `&mut self`, so
    // only one thread uses it at a time; Metal's objects may move between threads.
    unsafe impl Send for Made {}

    /// The upscaler and the texture it writes, made again when a size changes.
    #[derive(Default)]
    pub struct MetalFx {
        made: Option<Made>,
        /// The sizes it would not start at, so it is not asked again each frame.
        refused: Option<Key>,
    }

    impl std::fmt::Debug for MetalFx {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("MetalFx")
                .field("made", &self.made.as_ref().map(|m| m.key))
                .field("refused", &self.refused)
                .finish()
        }
    }

    impl MetalFx {
        fn make(device: &wgpu::Device, key: Key) -> Option<Made> {
            // MetalFX takes an sRGB texture as encoded colour, which is what is in it, and will
            // not start with one in its linear mode.
            let pixels = match key.format {
                wgpu::TextureFormat::Bgra8UnormSrgb => MTLPixelFormat::BGRA8Unorm_sRGB,
                wgpu::TextureFormat::Rgba8UnormSrgb => MTLPixelFormat::RGBA8Unorm_sRGB,
                wgpu::TextureFormat::Bgra8Unorm => MTLPixelFormat::BGRA8Unorm,
                wgpu::TextureFormat::Rgba8Unorm => MTLPixelFormat::RGBA8Unorm,
                _ => return None,
            };
            let mode = MTLFXSpatialScalerColorProcessingMode::Perceptual;
            // SAFETY: the descriptor is made and used here alone, with sizes and formats Metal
            // checks itself, and the device is wgpu's own, alive for the call.
            let scaler = unsafe {
                let raw = device.as_hal::<Metal>()?;
                let raw = raw.raw_device();
                if !MTLFXSpatialScalerDescriptor::supportsDevice(raw) {
                    return None;
                }
                let desc = MTLFXSpatialScalerDescriptor::new();
                desc.setColorTextureFormat(pixels);
                desc.setOutputTextureFormat(pixels);
                desc.setInputWidth(key.input[0] as usize);
                desc.setInputHeight(key.input[1] as usize);
                desc.setOutputWidth(key.output[0] as usize);
                desc.setOutputHeight(key.output[1] as usize);
                desc.setColorProcessingMode(mode);
                desc.newSpatialScalerWithDevice(raw)?
            };
            let own = (!key.direct).then(|| {
                let target = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("ackee metalfx output"),
                    size: wgpu::Extent3d {
                        width: key.output[0],
                        height: key.output[1],
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: key.format,
                    usage: WRITABLE,
                    view_formats: &[],
                });
                (
                    target.create_view(&Default::default()),
                    wgpu::util::TextureBlitter::new(device, key.format),
                )
            });
            Some(Made { key, scaler, own })
        }

        /// Upscales `inputs.source` to `inputs.output`, or returns false, having recorded
        /// nothing, where MetalFX will not.
        pub fn record(
            &mut self,
            device: &wgpu::Device,
            frame: &mut dyn crate::FrameCommands,
            inputs: &super::MetalFxFrame<'_>,
        ) -> bool {
            let source = inputs.source.texture();
            let target = inputs.output.texture();
            let key = Key {
                format: source.format(),
                input: [source.width(), source.height()],
                output: inputs.output_size,
                direct: target.usage().contains(WRITABLE)
                    && target.format() == source.format()
                    && [target.width(), target.height()] == inputs.output_size,
            };
            if self.refused == Some(key) {
                return false;
            }
            let fresh = self.made.as_ref().is_none_or(|made| made.key != key);
            if fresh {
                self.made = Self::make(device, key);
                match &self.made {
                    Some(_) => tracing::info!(?key, "MetalFX upscales the frames"),
                    None => tracing::warn!(?key, "MetalFX could not start; FSR 1 draws"),
                }
            }
            let Some(made) = &self.made else {
                self.refused = Some(key);
                return false;
            };
            let written = made.own.as_ref().map_or(inputs.output, |(view, _)| view);
            if fresh {
                // wgpu clears a texture before it is first read, unless it has seen it
                // written, and MetalFX's writing it does not see.
                drop(
                    frame
                        .encoder()
                        .begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("ackee metalfx clear"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: written,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            ..Default::default()
                        }),
                );
            }
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ackee metalfx"),
            });
            // SAFETY: the textures are wgpu's, of the sizes and formats the scaler was made
            // for, and Metal keeps what a command buffer uses alive until it has run; the
            // encoder is fresh and used for nothing else.
            let encoded = unsafe {
                let (Some(colour), Some(output)) = (
                    source.as_hal::<Metal>(),
                    written.texture().as_hal::<Metal>(),
                ) else {
                    return false;
                };
                made.scaler.setColorTexture(Some(colour.raw_handle()));
                made.scaler.setInputContentWidth(key.input[0] as usize);
                made.scaler.setInputContentHeight(key.input[1] as usize);
                made.scaler.setOutputTexture(Some(output.raw_handle()));
                encoder.as_hal_mut::<Metal, _, _>(|encoder| {
                    let buffer = encoder.and_then(|e| e.raw_command_buffer());
                    buffer
                        .map(|buffer| made.scaler.encodeToCommandBuffer(buffer))
                        .is_some()
                })
            };
            if !encoded {
                self.refused = Some(key);
                return false;
            }
            frame.splice(encoder.finish());
            if let Some((view, blit)) = &made.own {
                blit.copy(device, frame.encoder(), view, inputs.output);
            }
            true
        }
    }
}

pub use imp::{MetalFx, supported};
