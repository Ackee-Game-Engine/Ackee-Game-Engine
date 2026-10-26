//! The wind round the camera as a 3D texture (Phase 53d), on the Full tier: what grass and
//! trees, cloth and hair, GPU particles and precipitation read where each of them is, every
//! frame, instead of one wind for the frame.
//!
//! The engine samples its wind field on a lattice of [`WIND_VOLUME_CELLS`] points
//! [`WIND_VOLUME_SPACING`] metres apart round the camera once a fixed tick and hands it over as
//! a [`WindVolumeFrame`]; this uploads it as `Rgba16Float` (xyz the wind in metres a second, w
//! the gust) and keeps the lattice's corner and spacing as the window every reader is given.
//! A window whose `w` is zero is no volume: every reader then keeps the uniform wind, which is
//! what a frame never given a volume, and the whole Downlevel tier, draws with.
//!
//! The readers do the lookup themselves with `textureLoad` and a trilinear blend
//! (`common/wind_volume.wgsl`), so no sampler is bound anywhere and the vertex stages that
//! sway foliage can read it as the compute passes do.

use ackee_core::math::Vec3;

/// Lattice points along X, Y and Z: 128 m across and 32 m tall at four metres.
pub const WIND_VOLUME_CELLS: [u32; 3] = [32, 8, 32];
/// Metres between lattice points.
pub const WIND_VOLUME_SPACING: f32 = 4.0;

/// The engine's lattice, borrowed for the call that hands it over.
#[derive(Debug, Clone, Copy)]
pub struct WindVolumeFrame<'a> {
    /// World position of lattice point (0, 0, 0).
    pub origin: Vec3,
    /// One texel a lattice point, X fastest, then Z, then Y: xyz the wind, w the gust.
    pub texels: &'a [[f32; 4]],
    /// What this lattice is of: a new number for a new sample, so the same one is not
    /// uploaded twice.
    pub version: u64,
}

/// A lattice held between the call that set it and the frame that uploads it.
#[derive(Debug)]
pub(crate) struct WindVolumeImage {
    origin: Vec3,
    /// Half-floats, four a texel, in the texture's own order.
    halves: Vec<u16>,
    version: u64,
}

impl WindVolumeImage {
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The lattice a call hands in, if it is the right size and finite.
    pub fn accept(frame: WindVolumeFrame<'_>) -> Option<std::sync::Arc<Self>> {
        let [nx, ny, nz] = WIND_VOLUME_CELLS;
        let count = (nx * ny * nz) as usize;
        if frame.texels.len() != count || !frame.origin.is_finite() {
            ackee_core::log::warn!(
                texels = frame.texels.len(),
                expected = count,
                "a wind volume has to be WIND_VOLUME_CELLS and finite; it is ignored"
            );
            return None;
        }
        // Texture order is X fastest, then Y (rows), then Z (layers); the engine's is X, Z, Y.
        let mut halves = vec![0u16; count * 4];
        for y in 0..ny {
            for z in 0..nz {
                for x in 0..nx {
                    let from = ((y * nz + z) * nx + x) as usize;
                    let to = ((z * ny + y) * nx + x) as usize;
                    for c in 0..4 {
                        let value = frame.texels[from][c];
                        halves[to * 4 + c] = f16_bits(if value.is_finite() { value } else { 0.0 });
                    }
                }
            }
        }
        Some(std::sync::Arc::new(Self {
            origin: frame.origin,
            halves,
            version: frame.version,
        }))
    }
}

/// An `f32` as the bits of the nearest `f16`, rounding to nearest even and saturating at the
/// largest finite half (a wind past 65,504 m/s is not weather).
pub fn f16_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32;
    let mantissa = bits & 0x007f_ffff;
    if exponent == 0xff {
        return sign | 0x7c00 | u16::from(mantissa != 0) << 9;
    }
    let half_exponent = exponent - 127 + 15;
    if half_exponent >= 0x1f {
        return sign | 0x7bff;
    }
    if half_exponent <= 0 {
        if half_exponent < -10 {
            return sign;
        }
        let mantissa = mantissa | 0x0080_0000;
        let shift = (14 - half_exponent) as u32;
        let half = mantissa >> shift;
        let rest = mantissa & ((1 << shift) - 1);
        let halfway = 1 << (shift - 1);
        let round = u32::from(rest > halfway || (rest == halfway && (half & 1) == 1));
        return sign | (half + round) as u16;
    }
    let half = ((half_exponent as u32) << 10) | (mantissa >> 13);
    let rest = mantissa & 0x1fff;
    let round = u32::from(rest > 0x1000 || (rest == 0x1000 && (half & 1) == 1));
    let rounded = half + round;
    if rounded >= 0x7c00 {
        return sign | 0x7bff;
    }
    sign | rounded as u16
}

/// A 1×1×1 volume of still air, for the bind groups made before a frame has handed the real
/// view over: what a reader binds has to be something, and its window says not to read it.
pub(crate) fn still_air(device: &wgpu::Device) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee still air"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

/// The texture the readers bind, and the window they are told.
pub(crate) struct WindVolumeGpu {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    window: [f32; 4],
    uploaded: Option<u64>,
}

impl std::fmt::Debug for WindVolumeGpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindVolumeGpu")
            .field("window", &self.window)
            .finish_non_exhaustive()
    }
}

impl WindVolumeGpu {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let [nx, ny, nz] = WIND_VOLUME_CELLS;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee wind volume"),
            size: wgpu::Extent3d {
                width: nx,
                height: ny,
                depth_or_array_layers: nz,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let gpu = Self {
            view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            texture,
            window: [0.0; 4],
            uploaded: None,
        };
        gpu.write(queue, &vec![0u16; (nx * ny * nz * 4) as usize]);
        gpu
    }

    fn write(&self, queue: &wgpu::Queue, halves: &[u16]) {
        let [nx, ny, nz] = WIND_VOLUME_CELLS;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(halves),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(nx * 8),
                rows_per_image: Some(ny),
            },
            wgpu::Extent3d {
                width: nx,
                height: ny,
                depth_or_array_layers: nz,
            },
        );
    }

    /// The view every reader binds. It never changes.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// xyz the lattice's corner, w the spacing; all zero with no volume.
    pub fn window(&self) -> [f32; 4] {
        self.window
    }

    /// Takes the frame's lattice, uploading it where it is new; `None` is no volume.
    pub fn set(&mut self, queue: &wgpu::Queue, image: Option<&WindVolumeImage>) {
        let Some(image) = image else {
            self.window = [0.0; 4];
            return;
        };
        if self.uploaded != Some(image.version) {
            self.write(queue, &image.halves);
            self.uploaded = Some(image.version);
        }
        self.window = [
            image.origin.x,
            image.origin.y,
            image.origin.z,
            WIND_VOLUME_SPACING,
        ];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_are_the_nearest_half() {
        assert_eq!(f16_bits(0.0), 0);
        assert_eq!(f16_bits(1.0), 0x3c00);
        assert_eq!(f16_bits(-2.0), 0xc000);
        assert_eq!(f16_bits(0.5), 0x3800);
        assert_eq!(f16_bits(65504.0), 0x7bff);
        assert_eq!(f16_bits(1.0e9), 0x7bff);
        // 10.1 m/s to within a hundredth.
        let bits = f16_bits(10.1);
        let back = f32::from(bits & 0x3ff) / 1024.0 + 1.0;
        let back = back * 2f32.powi(((bits >> 10) & 0x1f) as i32 - 15);
        assert!((back - 10.1).abs() < 0.01, "{back}");
    }
}
