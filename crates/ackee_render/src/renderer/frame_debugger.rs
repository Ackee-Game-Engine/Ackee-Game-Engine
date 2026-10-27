//! The frame debugger (Phase 47c): the passes the last frame ran, a texture as a pass left it,
//! and a RenderDoc capture of one frame when RenderDoc is loaded.
//!
//! The pass list is the render graph's own ([`crate::graph::RenderGraph::describe`]), kept
//! from the last frame drawn. Inspecting a texture or a buffer copies it after its pass into
//! one of its own, read back on the CPU and turned into an image or bytes to show: the pass and
//! everything after it draw what they would have, since the copy only reads. A transient
//! texture, an imported one made to allow copies (the depth buffer, the HDR target, the shadow
//! maps) and a buffer declared with the graph can all be inspected.

use ackee_asset::ImageData;

use super::{RenderFrame, Renderer};
use crate::graph::{CaptureContent, PassInfo, PassInspect, TextureDesc};

/// A texture as a pass left it, as an image to show.
#[derive(Debug, Clone)]
pub struct PassImage {
    pub inspect: PassInspect,
    pub format: wgpu::TextureFormat,
    /// The texture's texels in eight bits per channel: colour formats clamped to 0..1, single
    /// channel and depth formats stretched from their smallest value to their largest.
    pub image: ImageData,
}

/// A buffer as a pass left it: its first bytes, for the frame debugger to show as numbers.
#[derive(Debug, Clone)]
pub struct PassBuffer {
    pub inspect: PassInspect,
    /// Up to [`crate::graph::BUFFER_CAPTURE_LIMIT`] bytes from its start.
    pub bytes: Vec<u8>,
    /// The whole buffer's size.
    pub size: u64,
}

/// A texture as a pass left it, as raw texels ([`Renderer::read_pass_capture_texels`]).
#[derive(Debug, Clone)]
pub struct PassTexels {
    pub format: wgpu::TextureFormat,
    pub width: u32,
    pub height: u32,
    /// The rows, one after another, without their padding.
    pub bytes: Vec<u8>,
}

/// What [`Renderer::read_pass_capture`] read back.
#[derive(Debug, Clone)]
pub enum PassView {
    Image(PassImage),
    Buffer(PassBuffer),
}

impl PassView {
    pub fn inspect(&self) -> &PassInspect {
        match self {
            Self::Image(image) => &image.inspect,
            Self::Buffer(buffer) => &buffer.inspect,
        }
    }
}

impl Renderer {
    /// The passes the last frame ran, in order, with what each read and wrote.
    pub fn frame_passes(&self) -> Vec<PassInfo> {
        self.frame.sync().frame_passes.clone()
    }

    /// Copies a texture out after a pass in each frame drawn from now on, or stops; read it
    /// with [`Renderer::read_pass_capture`].
    pub fn inspect_pass(&mut self, inspect: Option<PassInspect>) {
        let frame = self.frame.sync_mut();
        frame.pass_inspect = inspect;
        frame.pass_capture = None;
    }

    /// The last copy [`Renderer::inspect_pass`] made, read back: `None` when no frame has
    /// made one since. An error says why there is nothing to show (a format with no image).
    pub fn read_pass_capture(&mut self) -> Option<Result<PassView, String>> {
        let frame = self.frame.sync_mut();
        let capture = frame.pass_capture.take()?;
        Some(match capture.content {
            CaptureContent::Texture { desc, texture } => {
                read_capture(&frame.device, &frame.queue, &texture, &desc).map(|image| {
                    PassView::Image(PassImage {
                        inspect: capture.inspect,
                        format: desc.format,
                        image,
                    })
                })
            }
            CaptureContent::Buffer {
                buffer,
                copied,
                size,
            } => read_buffer(&frame.device, &buffer, copied).map(|bytes| {
                PassView::Buffer(PassBuffer {
                    inspect: capture.inspect,
                    bytes,
                    size,
                })
            }),
        })
    }

    /// The last texture copy [`Renderer::inspect_pass`] made, as its raw texels rather than an
    /// image: the format, the size, and the rows without their padding. What a test reads an
    /// integer target with (the deferred pipeline's G-buffer, ADR 0069), whose image would be
    /// stretched to grey. `None` when no frame has made one; an error for a buffer.
    pub fn read_pass_capture_texels(&mut self) -> Option<Result<PassTexels, String>> {
        let frame = self.frame.sync_mut();
        let capture = frame.pass_capture.take()?;
        Some(match capture.content {
            CaptureContent::Texture { desc, texture } => {
                read_capture_bytes(&frame.device, &frame.queue, &texture, &desc).map(|bytes| {
                    PassTexels {
                        format: desc.format,
                        width: desc.width,
                        height: desc.height,
                        bytes,
                    }
                })
            }
            CaptureContent::Buffer { .. } => Err("a buffer has no texels".into()),
        })
    }

    /// Whether RenderDoc is loaded into this process, and so can capture a frame.
    pub fn renderdoc_loaded() -> bool {
        renderdoc_loaded()
    }

    /// Captures the next frame in RenderDoc, when it is loaded. Whether it is.
    pub fn capture_renderdoc_frame(&mut self) -> bool {
        if !renderdoc_loaded() {
            return false;
        }
        self.frame.sync_mut().renderdoc_requested = true;
        true
    }
}

impl RenderFrame {
    /// Starts the capture asked for, at the start of a frame.
    pub(super) fn begin_renderdoc_capture(&mut self) {
        // A frame that returned early leaves its capture open: it ends here instead.
        self.end_renderdoc_capture();
        if std::mem::take(&mut self.renderdoc_requested) {
            // SAFETY: no capture is active (ended above); RenderDoc is loaded
            // (`capture_renderdoc_frame` asked only then).
            unsafe { self.device.start_graphics_debugger_capture() };
            self.renderdoc_capturing = true;
        }
    }

    /// Ends the capture under way, once the frame is submitted.
    pub(super) fn end_renderdoc_capture(&mut self) {
        if std::mem::take(&mut self.renderdoc_capturing) {
            // SAFETY: the capture `begin_renderdoc_capture` started is active.
            unsafe { self.device.stop_graphics_debugger_capture() };
        }
    }
}

#[cfg(target_os = "linux")]
fn renderdoc_loaded() -> bool {
    std::fs::read_to_string("/proc/self/maps").is_ok_and(|maps| maps.contains("librenderdoc"))
}

#[cfg(windows)]
fn renderdoc_loaded() -> bool {
    // Only a module already in the process: nothing is loaded, so no initialiser runs.
    libloading::os::windows::Library::open_already_loaded("renderdoc.dll").is_ok()
}

#[cfg(not(any(target_os = "linux", windows)))]
fn renderdoc_loaded() -> bool {
    false
}

/// Reads a captured buffer's first `copied` bytes back.
fn read_buffer(
    device: &wgpu::Device,
    buffer: &wgpu::Buffer,
    copied: u64,
) -> Result<Vec<u8>, String> {
    if copied == 0 {
        return Ok(Vec::new());
    }
    let slice = buffer.slice(..copied);
    let (sender, receiver) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| e.to_string())?;
    receiver
        .recv()
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let bytes = slice
        .get_mapped_range()
        .map_err(|e| e.to_string())?
        .to_vec();
    buffer.unmap();
    Ok(bytes)
}

/// Reads a captured texture back and turns it into an image.
fn read_capture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    desc: &TextureDesc,
) -> Result<ImageData, String> {
    let format = desc.format;
    let bytes = read_capture_bytes(device, queue, texture, desc)?;
    let texel = format
        .block_copy_size(
            format
                .has_depth_aspect()
                .then_some(wgpu::TextureAspect::DepthOnly),
        )
        .ok_or_else(|| format!("{format:?} cannot be read back"))?;
    let rows: Vec<&[u8]> = bytes.chunks_exact((desc.width * texel) as usize).collect();
    let rgba8 =
        to_rgba8(format, &rows).ok_or_else(|| format!("{format:?} has no image to show"))?;
    Ok(ImageData {
        width: desc.width,
        height: desc.height,
        rgba8,
    })
}

/// Reads a captured texture back: its rows, one after another, without their padding.
fn read_capture_bytes(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    desc: &TextureDesc,
) -> Result<Vec<u8>, String> {
    let format = desc.format;
    let aspect = if format.has_depth_aspect() {
        wgpu::TextureAspect::DepthOnly
    } else {
        wgpu::TextureAspect::All
    };
    let texel = format
        .block_copy_size(Some(aspect))
        .ok_or_else(|| format!("{format:?} cannot be read back"))?;
    let (width, height) = (desc.width, desc.height);
    let unpadded = width * texel;
    let padded =
        unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee pass capture readback"),
        size: u64::from(padded * height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("ackee pass capture readback"),
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    let (sender, receiver) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| e.to_string())?;
    receiver
        .recv()
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let mapped = slice.get_mapped_range().map_err(|e| e.to_string())?;
    let mut bytes = Vec::with_capacity((unpadded * height) as usize);
    for row in 0..height as usize {
        bytes.extend_from_slice(&mapped[row * padded as usize..][..unpadded as usize]);
    }
    drop(mapped);
    buffer.unmap();
    Ok(bytes)
}

fn f16(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    sign * match exponent {
        0 => mantissa * 2f32.powi(-24),
        31 => f32::INFINITY,
        _ => (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15),
    }
}

/// An 11- or 10-bit unsigned float with a five-bit exponent.
fn small_float(bits: u32, mantissa_bits: u32) -> f32 {
    let exponent = (bits >> mantissa_bits) as i32;
    let mantissa = (bits & ((1 << mantissa_bits) - 1)) as f32;
    let scale = (1u32 << mantissa_bits) as f32;
    match exponent {
        0 => mantissa / scale * 2f32.powi(-14),
        31 => f32::INFINITY,
        _ => (1.0 + mantissa / scale) * 2f32.powi(exponent - 15),
    }
}

/// Texels as eight-bit RGBA: `None` for a format with no picture here.
pub(crate) fn to_rgba8(format: wgpu::TextureFormat, rows: &[&[u8]]) -> Option<Vec<u8>> {
    use wgpu::TextureFormat as F;
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let mut out = Vec::new();
    // Colour: up to four channels as floats in 0..1, shown as they are.
    let colour = |texels: &mut dyn Iterator<Item = [f32; 4]>, out: &mut Vec<u8>| {
        for [r, g, b, a] in texels {
            out.extend([byte(r), byte(g), byte(b), byte(a)]);
        }
    };
    let chunks = |size: usize| rows.iter().flat_map(move |row| row.chunks_exact(size));
    match format {
        F::Rgba8Unorm | F::Rgba8UnormSrgb => {
            rows.iter().for_each(|row| out.extend_from_slice(row));
        }
        F::Bgra8Unorm | F::Bgra8UnormSrgb => {
            for t in chunks(4) {
                out.extend([t[2], t[1], t[0], t[3]]);
            }
        }
        F::Rg8Unorm => {
            for t in chunks(2) {
                out.extend([t[0], t[1], 0, 255]);
            }
        }
        F::Rgba16Float => colour(
            &mut chunks(8).map(|t| {
                let h = |i: usize| f16(u16::from_le_bytes([t[i], t[i + 1]]));
                [h(0), h(2), h(4), h(6)]
            }),
            &mut out,
        ),
        F::Rg16Float => colour(
            &mut chunks(4).map(|t| {
                let h = |i: usize| f16(u16::from_le_bytes([t[i], t[i + 1]]));
                [h(0), h(2), 0.0, 1.0]
            }),
            &mut out,
        ),
        F::Rgba32Float => colour(
            &mut chunks(16).map(|t| {
                let f = |i: usize| f32::from_le_bytes([t[i], t[i + 1], t[i + 2], t[i + 3]]);
                [f(0), f(4), f(8), f(12)]
            }),
            &mut out,
        ),
        F::Rgb10a2Unorm => colour(
            &mut chunks(4).map(|t| {
                let v = u32::from_le_bytes([t[0], t[1], t[2], t[3]]);
                let c = |shift: u32| ((v >> shift) & 0x3ff) as f32 / 1023.0;
                [c(0), c(10), c(20), (v >> 30) as f32 / 3.0]
            }),
            &mut out,
        ),
        F::Rg11b10Ufloat => colour(
            &mut chunks(4).map(|t| {
                let v = u32::from_le_bytes([t[0], t[1], t[2], t[3]]);
                [
                    small_float(v & 0x7ff, 6),
                    small_float((v >> 11) & 0x7ff, 6),
                    small_float(v >> 22, 5),
                    1.0,
                ]
            }),
            &mut out,
        ),
        // One channel: stretched over what the texture holds, so a depth buffer's few
        // thousandths of range show as a picture.
        F::R8Unorm
        | F::R16Float
        | F::R32Float
        | F::Depth32Float
        | F::Depth16Unorm
        | F::R32Uint
        | F::R16Uint => {
            let values: Vec<f32> = match format {
                F::R8Unorm => chunks(1).map(|t| f32::from(t[0]) / 255.0).collect(),
                F::R16Float => chunks(2)
                    .map(|t| f16(u16::from_le_bytes([t[0], t[1]])))
                    .collect(),
                F::Depth16Unorm | F::R16Uint => chunks(2)
                    .map(|t| f32::from(u16::from_le_bytes([t[0], t[1]])))
                    .collect(),
                F::R32Uint => chunks(4)
                    .map(|t| u32::from_le_bytes([t[0], t[1], t[2], t[3]]) as f32)
                    .collect(),
                _ => chunks(4)
                    .map(|t| f32::from_le_bytes([t[0], t[1], t[2], t[3]]))
                    .collect(),
            };
            let finite = values.iter().copied().filter(|v| v.is_finite());
            let (low, high) =
                finite.fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
            let range = (high - low).max(f32::EPSILON);
            for v in values {
                let g = byte((v - low) / range);
                out.extend([g, g, g, 255]);
            }
        }
        _ => return None,
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texels_become_rgba8() {
        use wgpu::TextureFormat as F;
        assert_eq!(f16(0x3c00), 1.0);
        assert_eq!(f16(0xc000), -2.0);
        let bgra = [10u8, 20, 30, 40];
        assert_eq!(to_rgba8(F::Bgra8Unorm, &[&bgra]).unwrap(), [30, 20, 10, 40]);
        let half_one = 0x3c00u16.to_le_bytes();
        let rgba16 = [half_one, half_one, [0, 0], half_one].concat();
        assert_eq!(
            to_rgba8(F::Rgba16Float, &[&rgba16]).unwrap(),
            [255, 255, 0, 255]
        );
        // Depth is stretched over its range: the near texel black, the far one white.
        let depth = [0.25f32.to_le_bytes(), 0.75f32.to_le_bytes()].concat();
        assert_eq!(
            to_rgba8(F::Depth32Float, &[&depth]).unwrap(),
            [0, 0, 0, 255, 255, 255, 255, 255]
        );
        assert!(to_rgba8(F::Bc1RgbaUnorm, &[&[0; 8]]).is_none());
    }
}
