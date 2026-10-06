//! A baked light probe volume on the GPU: one `Rgba16Float` 3D texture that both tiers read
//! with `textureLoad`. Each probe takes four texels stacked along Z (`z * 4 + block`):
//! 0. constant SH term (rgb) and mean distance (a)
//! 1. Y term (rgb) and validity (a)
//! 2. Z term (rgb)
//! 3. X term (rgb)
//!
//! **One volume, and two keyframes mixed into it.** A scene whose baked light follows the clock
//! has a volume per hour ([`ackee_engine::probe_keyframes`]), and what the GPU gets is the pair
//! the hour falls between, lerped per probe on the way in ([`LightProbesGpu::blended`]). The
//! mix is here, on the CPU, rather than in the shader with both volumes bound, because the
//! Downlevel tier has no sampled texture left to bind a second one with
//! (`tests/binding_budget.rs`) -- and because a keyframe is kilobytes, so lerping one costs
//! less than the upload that follows it.

use ackee_asset::probes::ProbeVolumeData;

use crate::environment::half;

pub(crate) struct LightProbesGpu {
    pub view: wgpu::TextureView,
    /// Frame uniform values: min corner (w: 1 when there are probes), cell size, counts.
    pub min: [f32; 4],
    pub cell: [f32; 4],
    pub counts: [u32; 4],
}

impl LightProbesGpu {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self {
            view: placeholder(device, queue),
            min: [0.0; 4],
            cell: [1.0, 1.0, 1.0, 0.0],
            counts: [2, 2, 2, 0],
        }
    }

    pub fn present(&self) -> bool {
        self.min[3] > 0.0
    }

    /// One volume, uploaded; `None` is no volume at all, as [`Self::new`] makes.
    pub fn uploaded(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        volume: Option<&ProbeVolumeData>,
    ) -> Self {
        Self::blended(device, queue, volume, volume, 0.0)
    }

    /// Two volumes mixed per probe, `t` of the way from `a` to `b`, and uploaded.
    ///
    /// Made whole rather than written over the one a frame binds: the assets half makes it
    /// and the frame takes it by message (Phase 23, step 3), so a new volume is a new texture
    /// and never a write into the one a frame in flight is reading.
    ///
    /// The mix is done here, on the CPU, on the way into the one texture the GPU holds --
    /// rather than by binding both and mixing in the shader, which would cost the Downlevel
    /// tier a sampled texture it has none of (`tests/binding_budget.rs`). A keyframe is L1
    /// spherical harmonics, fourteen floats a probe, so the volumes a day of keyframes is
    /// made of are kilobytes: the seasons island's are 6.8 KB each, and lerping and uploading
    /// one is under a tenth of a millisecond of CPU. What makes that affordable is that the
    /// caller only asks when the weight has actually moved
    /// (`ackee_engine::probe_keyframes`), not once a frame.
    ///
    /// `t` of exactly zero writes `a`'s own texels bit for bit -- `x + (y - x) * 0` is `x` for
    /// every finite `x` -- which is what makes a blend at the start of a segment the same
    /// upload [`Self::uploaded`] would have made.
    ///
    /// Two volumes of different shapes cannot be mixed probe by probe, and `b` is ignored
    /// where the counts disagree: a bake that changed the volume's extent mid-day is a bake
    /// to redo, not a frame to invent.
    pub fn blended(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        a: Option<&ProbeVolumeData>,
        b: Option<&ProbeVolumeData>,
        t: f32,
    ) -> Self {
        let Some(volume) = a else {
            return Self::new(device, queue);
        };
        let t = t.clamp(0.0, 1.0);
        let other = b.filter(|other| other.counts == volume.counts && t > 0.0);
        let [nx, ny, nz] = volume.counts;
        let mut data = Vec::with_capacity(volume.probes.len() * 16);
        for z in 0..nz {
            for block in 0..4 {
                for y in 0..ny {
                    for x in 0..nx {
                        let index = volume.index([x, y, z]);
                        let probe = &volume.probes[index];
                        let mut value = probe.sh[block];
                        let mut alpha = match block {
                            0 => probe.distance,
                            1 => probe.validity,
                            _ => 1.0,
                        };
                        if let Some(next) = other.and_then(|o| o.probes.get(index)) {
                            for (channel, to) in value.iter_mut().zip(next.sh[block]) {
                                *channel += (to - *channel) * t;
                            }
                            let to = match block {
                                0 => next.distance,
                                1 => next.validity,
                                _ => 1.0,
                            };
                            alpha += (to - alpha) * t;
                        }
                        let [r, g, bb] = value;
                        data.extend([half(r), half(g), half(bb), half(alpha)]);
                    }
                }
            }
        }
        let view = upload(device, queue, [nx, ny, nz * 4], &data);
        let [x, y, z] = volume.min;
        let cell = volume.cell_size();
        Self {
            view,
            min: [x, y, z, 1.0],
            cell: [cell.x, cell.y, cell.z, 0.0],
            counts: [nx, ny, nz, 0],
        }
    }
}

fn placeholder(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    upload(device, queue, [1, 1, 4], &[0; 16])
}

fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    [width, height, depth]: [u32; 3],
    data: &[u16],
) -> wgpu::TextureView {
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: depth,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ackee light probes"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        bytemuck::cast_slice(data),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 8),
            rows_per_image: Some(height),
        },
        size,
    );
    texture.create_view(&Default::default())
}
