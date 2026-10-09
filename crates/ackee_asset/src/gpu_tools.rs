//! The asset tools' GPU paths (Phase 57), each held to the CPU's: mip chains, byte for byte,
//! through `ackee_gpu_jobs`.

use ackee_gpu_jobs::{
    Binding, Equivalence, GpuJobs, KERNEL_PRELUDE, Ran, Task, ToolDevice, identical,
};

use crate::mesh::ImageData;
use crate::texture::{ColorSpace, MipFilter};

/// The box filter of [`ImageData::downsample`] in WGSL: the same integer sums, the same sRGB
/// table and the same nearest-entry search, so the bytes are the same.
fn mip_kernel() -> String {
    format!(
        "{KERNEL_PRELUDE}
struct Params {{ src_w: u32, src_h: u32, dst_w: u32, dst_h: u32, srgb: u32, p0: u32, p1: u32, p2: u32 }}
@group(0) @binding(1) var<uniform> p: Params;
@group(0) @binding(2) var<storage, read> src: array<u32>;
@group(0) @binding(3) var<storage, read> decode: array<u32>;
@group(0) @binding(4) var<storage, read_write> dst: array<u32>;

fn channel(texel: u32, c: u32) -> u32 {{ return (texel >> (8u * c)) & 255u; }}

// The sRGB byte whose linear value is nearest (as `linear_to_srgb`): the first entry not
// below it, or the one before when that is as near.
fn encode(linear: u32) -> u32 {{
    var low = 0u;
    var high = 256u;
    while (low < high) {{
        let mid = (low + high) / 2u;
        if (decode[mid] < linear) {{ low = mid + 1u; }} else {{ high = mid; }}
    }}
    let above = low;
    if (above == 0u) {{ return 0u; }}
    if (above == 256u) {{ return 255u; }}
    let below_value = decode[above - 1u];
    let above_value = decode[above];
    if (linear - below_value <= above_value - linear) {{ return above - 1u; }}
    return above;
}}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
    let i = slice.offset + id.x;
    if (i >= slice.count) {{ return; }}
    let x = i % p.dst_w;
    let y = i / p.dst_w;
    let rows = array<u32, 2>(2u * y, min(2u * y + 1u, p.src_h - 1u));
    let columns = array<u32, 2>(2u * x, min(2u * x + 1u, p.src_w - 1u));
    var texels: array<u32, 4>;
    for (var r = 0u; r < 2u; r++) {{
        for (var c = 0u; c < 2u; c++) {{
            texels[r * 2u + c] = src[rows[r] * p.src_w + columns[c]];
        }}
    }}
    var out = 0u;
    for (var ch = 0u; ch < 4u; ch++) {{
        var value = 0u;
        if (p.srgb == 1u && ch < 3u) {{
            var sum = 0u;
            for (var t = 0u; t < 4u; t++) {{ sum += decode[channel(texels[t], ch)]; }}
            value = encode((sum + 2u) / 4u);
        }} else {{
            var sum = 0u;
            for (var t = 0u; t < 4u; t++) {{ sum += channel(texels[t], ch); }}
            value = (sum + 2u) / 4u;
        }}
        out |= value << (8u * ch);
    }}
    dst[i] = out;
}}"
    )
}

/// One mip level on the GPU: the next smaller level of `image`.
fn downsample_on(
    jobs: &mut GpuJobs,
    image: &ImageData,
    space: ColorSpace,
) -> Result<ImageData, String> {
    let (width, height) = ((image.width / 2).max(1), (image.height / 2).max(1));
    let params: [u32; 8] = [
        image.width,
        image.height,
        width,
        height,
        u32::from(space == ColorSpace::Srgb),
        0,
        0,
        0,
    ];
    let decode: Vec<u32> = crate::texture::srgb_decode_table()
        .iter()
        .map(|&v| u32::from(v))
        .collect();
    let count = width * height;
    let mut out = jobs.run_kernel(
        "mips",
        &mip_kernel(),
        count,
        &[
            Binding::Uniform(bytemuck::cast_slice(&params)),
            Binding::Read(&image.rgba8),
            Binding::Read(bytemuck::cast_slice(&decode)),
            Binding::Output(u64::from(count) * 4),
        ],
    )?;
    let mut rgba8 = out.remove(0);
    rgba8.truncate((count * 4) as usize);
    Ok(ImageData {
        width,
        height,
        rgba8,
    })
}

/// [`ImageData::mip_chain_with`] on the device asked for (Phase 57b). The box filter's GPU path
/// is byte-identical to the CPU's; the nearest filter is a copy and stays on the CPU.
pub fn mip_chain_on(
    image: &ImageData,
    space: ColorSpace,
    filter: MipFilter,
    device: ToolDevice,
    verify: bool,
) -> Result<(Vec<ImageData>, Ran), String> {
    if filter == MipFilter::Nearest {
        return Ok((
            image.mip_chain_with(space, filter),
            Ran::Cpu { reason: None },
        ));
    }
    let compare = |a: &Vec<ImageData>, b: &Vec<ImageData>| -> Result<(), String> {
        if a.len() != b.len() {
            return Err(format!("{} levels against {}", a.len(), b.len()));
        }
        for (level, (x, y)) in a.iter().zip(b).enumerate() {
            identical(&x.rgba8, &y.rgba8).map_err(|e| format!("level {level}: {e}"))?;
        }
        Ok(())
    };
    let task = Task {
        name: "mips",
        equivalence: Equivalence::Identical,
        compare: &compare,
    };
    ackee_gpu_jobs::run(
        device,
        verify,
        &task,
        |jobs| gpu_chain(jobs, image, space),
        || image.mip_chain_with(space, filter),
    )
}

/// The same on a device the caller holds (the tests').
pub fn mip_chain_with_jobs(
    jobs: &mut GpuJobs,
    image: &ImageData,
    space: ColorSpace,
) -> Result<Vec<ImageData>, String> {
    gpu_chain(jobs, image, space)
}

fn gpu_chain(
    jobs: &mut GpuJobs,
    image: &ImageData,
    space: ColorSpace,
) -> Result<Vec<ImageData>, String> {
    let mut levels = vec![image.clone()];
    while let Some(last) = levels.last()
        && (last.width > 1 || last.height > 1)
    {
        let next = downsample_on(jobs, last, space)?;
        levels.push(next);
    }
    Ok(levels)
}

/// The texels a block encoder reads: eight-bit RGBA, or half-float RGBA as little-endian
/// bytes, `width` × `height` and both whole blocks.
#[derive(Debug, Clone, Copy)]
pub enum BlockSource<'a> {
    Rgba8(&'a [u8]),
    Rgba16f(&'a [u8]),
}

/// How many rows of texels one submission encodes: a 16K BC7 level is 64 of them, each far
/// inside a driver's timeout.
const BLOCK_ROWS_PER_SUBMIT: u32 = 256;

/// `block_compression`'s GPU encoder for this device, its pipelines built once.
struct BlockEncoder(block_compression::GpuBlockCompressor);

/// Block-compresses one level on the GPU with `block_compression`'s compute encoders, which
/// share their algorithm with the CPU encoders the cook uses (Phase 57b). `width` and `height`
/// are whole blocks.
pub fn compress_on(
    jobs: &mut GpuJobs,
    variant: block_compression::CompressionVariant,
    source: BlockSource<'_>,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    jobs.begin()?;
    if !width.is_multiple_of(4) || !height.is_multiple_of(4) || width == 0 || height == 0 {
        return Err(format!("{width} × {height} is not whole blocks"));
    }
    let largest = jobs.device().limits().max_texture_dimension_2d;
    if width.max(height) > largest {
        return Err(format!(
            "{width} × {height} is larger than the device's textures ({largest})"
        ));
    }
    let (format, texel_bytes, bytes) = match source {
        BlockSource::Rgba8(bytes) => (wgpu::TextureFormat::Rgba8Unorm, 4, bytes),
        BlockSource::Rgba16f(bytes) => (wgpu::TextureFormat::Rgba16Float, 8, bytes),
    };
    if bytes.len() != width as usize * height as usize * texel_bytes {
        return Err(format!("{} bytes for {width} × {height}", bytes.len()));
    }
    let device = jobs.device().clone();
    let queue = jobs.queue().clone();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("block source"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * texel_bytes as u32),
            rows_per_image: Some(height),
        },
        texture.size(),
    );
    let view = texture.create_view(&Default::default());
    let size = variant.blocks_byte_size(width, height) as u64;
    let blocks = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("blocks"),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    if let Some(error) = pollster::block_on(scope.pop()) {
        return Err(format!("cannot hold a {width} × {height} level: {error}"));
    }
    let mut row = 0;
    while row < height {
        let rows = (height - row).min(BLOCK_ROWS_PER_SUBMIT);
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let encoder = jobs.kept(|device, queue| {
            BlockEncoder(block_compression::GpuBlockCompressor::new(
                device.clone(),
                queue.clone(),
            ))
        });
        encoder.0.add_compression_task(
            variant,
            &view,
            width,
            rows,
            &blocks,
            Some(row),
            Some(variant.blocks_byte_size(width, row) as u32),
        );
        let mut commands =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut pass = commands.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("block compression"),
                timestamp_writes: None,
            });
            encoder.0.compress(&mut pass);
        }
        queue.submit([commands.finish()]);
        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(format!("the block encoder failed: {error}"));
        }
        jobs.wait()?;
        row += rows;
    }
    jobs.read_buffer(&blocks, size)
}
