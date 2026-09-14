//! A baked light probe volume on the GPU: one `Rgba16Float` 3D texture that both tiers read
//! with `textureLoad`. Each probe takes four texels stacked along Z (`z * 4 + block`):
//! 0. constant SH term (rgb) and mean distance (a)
//! 1. Y term (rgb) and validity (a)
//! 2. Z term (rgb)
//! 3. X term (rgb)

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

    pub fn set(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        volume: Option<&ProbeVolumeData>,
    ) {
        let Some(volume) = volume else {
            self.view = placeholder(device, queue);
            self.min = [0.0; 4];
            self.cell = [1.0, 1.0, 1.0, 0.0];
            self.counts = [2, 2, 2, 0];
            return;
        };
        let [nx, ny, nz] = volume.counts;
        let mut data = Vec::with_capacity(volume.probes.len() * 16);
        for z in 0..nz {
            for block in 0..4 {
                for y in 0..ny {
                    for x in 0..nx {
                        let probe = &volume.probes[volume.index([x, y, z])];
                        let [r, g, b] = probe.sh[block];
                        let alpha = match block {
                            0 => probe.distance,
                            1 => probe.validity,
                            _ => 1.0,
                        };
                        data.extend([half(r), half(g), half(b), half(alpha)]);
                    }
                }
            }
        }
        self.view = upload(device, queue, [nx, ny, nz * 4], &data);
        let [x, y, z] = volume.min;
        let cell = volume.cell_size();
        self.min = [x, y, z, 1.0];
        self.cell = [cell.x, cell.y, cell.z, 0.0];
        self.counts = [nx, ny, nz, 0];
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
