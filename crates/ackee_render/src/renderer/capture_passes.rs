//! The passes a movie render reads beside its frame (Phase 81c): depth, normals, motion and
//! object ids, read back from the pre-pass's own targets once the frame is drawn.
//!
//! Nothing here draws differently: asking for passes turns the depth and motion pre-pass on
//! (it is on already in any frame with TAA, an upscaler, ambient occlusion or a screen-space
//! effect), and the object ids add one pass after it, `motion.wgsl` built with `OBJECT_IDS`
//! over the pre-pass's depth. The frame's own pixels are what they were.
//!
//! - **Depth** is the depth buffer's value, 0 at the near plane and 1 where nothing was drawn,
//!   as the pre-pass's depth copy holds it.
//! - **Normals** are the world-space shading normals the pre-pass writes, normal maps applied;
//!   in a deferred frame they are the G-buffer's, decals and weather included, which the
//!   deferred pipeline writes back into the same target (ADR 0069, D5).
//! - **Motion** is each pixel's motion in normalised device coordinates since the last frame,
//!   current minus previous, without the jitter: what TAA reprojects by.
//! - **Object ids** are the entity each pixel's surface belongs to, for the vertex path's
//!   draws (static, skinned and morphing meshes) on the Full tier; virtual geometry, terrain,
//!   foliage, hair, particles and the sky are 0. The GPU-driven meshlet path draws no ids, so
//!   a capture that wants them draws static meshes on the vertex path, which draws the same
//!   frame.

use ackee_ecs::Entity;

use super::Renderer;
use crate::error::RenderError;

/// Which passes an offline capture reads beside each frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CapturePassSet {
    pub depth: bool,
    pub normals: bool,
    pub motion: bool,
    pub object_ids: bool,
}

impl CapturePassSet {
    /// Whether it asks for anything.
    pub fn any(&self) -> bool {
        self.depth || self.normals || self.motion || self.object_ids
    }
}

/// What [`Renderer::read_capture_passes`] read back, row by row from the top, at the render
/// size. A pass that was not asked for, or that the frame could not draw, is `None`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CapturePasses {
    pub width: u32,
    pub height: u32,
    /// The depth buffer's value: 0 near, 1 where nothing was drawn.
    pub depth: Option<Vec<f32>>,
    /// World-space unit normals; zero where nothing was drawn.
    pub normals: Option<Vec<[f32; 3]>>,
    /// Motion since the last frame in normalised device coordinates (x right, y up).
    pub motion: Option<Vec<[f32; 2]>>,
    /// Each pixel's entity, `None` where no id was drawn.
    pub object_ids: Option<Vec<Option<Entity>>>,
}

impl Renderer {
    /// Reads `passes` beside every frame drawn from now on, or nothing with the default
    /// ([`Renderer::read_capture_passes`] reads them back).
    pub fn set_capture_passes(&mut self, passes: CapturePassSet) {
        self.frame.sync_mut().capture_passes = passes;
    }

    /// The passes asked for.
    pub fn capture_passes(&self) -> CapturePassSet {
        self.frame.sync().capture_passes
    }

    /// The last frame's passes, read back, blocking until the GPU has finished.
    pub fn read_capture_passes(&self) -> Result<CapturePasses, RenderError> {
        let frame = self.frame.sync();
        let asked = frame.capture_passes;
        let screen = &frame.screen_space;
        let Some((width, height)) = screen.target_size().filter(|_| asked.any()) else {
            return Ok(CapturePasses::default());
        };
        let mut out = CapturePasses {
            width,
            height,
            ..Default::default()
        };
        let texels = |texture: &wgpu::Texture| read_bytes(&frame.device, &frame.queue, texture);
        if asked.depth {
            let texture = screen.depth_view().texture();
            let bytes = texels(texture)?;
            out.depth = Some(match texture.format() {
                wgpu::TextureFormat::R32Float => bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| f32::from_le_bytes(*b))
                    .collect(),
                // Packed into 24 bits where the GPU cannot render to R32Float
                // (`common/depth.wgsl`).
                _ => bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| {
                        let bits =
                            (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
                        bits as f32 / 16_777_215.0
                    })
                    .collect(),
            });
        }
        if asked.normals {
            let bytes = texels(screen.normal_view().texture())?;
            out.normals = Some(
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| match (b[0], b[1]) {
                        // A pixel nothing drew is cleared to zero.
                        (0, 0) if b[2] == 0 => [0.0; 3],
                        _ => octahedral_decode(f32::from(b[0]) / 255.0, f32::from(b[1]) / 255.0),
                    })
                    .collect(),
            );
        }
        if asked.motion {
            let bytes = texels(screen.velocity_view().texture())?;
            out.motion = Some(
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| {
                        [
                            half_to_f32(u16::from_le_bytes([b[0], b[1]])),
                            half_to_f32(u16::from_le_bytes([b[2], b[3]])),
                        ]
                    })
                    .collect(),
            );
        }
        if asked.object_ids
            && let Some(view) = screen.object_id_view()
        {
            let bytes = texels(view.texture())?;
            let entities = &frame.capture_object_entities;
            out.object_ids = Some(
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| match u32::from_le_bytes(*b) {
                        0 => None,
                        id => entities.get(id as usize - 1).copied().flatten(),
                    })
                    .collect(),
            );
        }
        Ok(out)
    }
}

/// `common/octahedral.wgsl`'s decoding, from the 0..1 the target stores.
fn octahedral_decode(x: f32, y: f32) -> [f32; 3] {
    let f = [x * 2.0 - 1.0, y * 2.0 - 1.0];
    let z = 1.0 - f[0].abs() - f[1].abs();
    let fold = (-z).max(0.0);
    let n = [
        f[0] + if f[0] >= 0.0 { -fold } else { fold },
        f[1] + if f[1] >= 0.0 { -fold } else { fold },
        z,
    ];
    let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-12);
    [n[0] / length, n[1] / length, n[2] / length]
}

fn half_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    sign * match exponent {
        0 => mantissa / 1024.0 * 2f32.powi(-14),
        31 => f32::INFINITY,
        _ => (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15),
    }
}

/// A texture's first mip read back, rows without their padding.
fn read_bytes(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> Result<Vec<u8>, RenderError> {
    let size = texture.size();
    let (width, height) = (size.width, size.height);
    let texel = texture
        .format()
        .block_copy_size(None)
        .ok_or_else(|| RenderError::Readback(format!("{:?} cannot be read", texture.format())))?;
    let unpadded = width * texel;
    let padded =
        unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee capture pass readback"),
        size: u64::from(padded * height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("ackee capture pass readback"),
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    let (sender, receiver) = std::sync::mpsc::channel();
    buffer.map_async(wgpu::MapMode::Read, .., move |result| {
        let _ = sender.send(result);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| RenderError::Readback(e.to_string()))?;
    receiver
        .recv()
        .map_err(|e| RenderError::Readback(e.to_string()))?
        .map_err(|e| RenderError::Readback(e.to_string()))?;
    let data = buffer
        .slice(..)
        .get_mapped_range()
        .map_err(|e| RenderError::Readback(e.to_string()))?;
    let mut bytes = Vec::with_capacity((unpadded * height) as usize);
    for row in 0..height {
        let start = (row * padded) as usize;
        bytes.extend_from_slice(&data[start..start + unpadded as usize]);
    }
    drop(data);
    buffer.unmap();
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_and_normals_decode_as_the_shaders_encode() {
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0xc000), -2.0);
        assert_eq!(half_to_f32(0), 0.0);
        // +Z sits at the octahedron's centre.
        let up = octahedral_decode(0.5, 0.5);
        assert!((up[2] - 1.0).abs() < 1e-6, "{up:?}");
    }
}
