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

/// The most source bytes one band of a mip level takes to the GPU: a 16K level (a gigabyte)
/// goes up a sixteenth at a time, rather than needing a buffer the size of the image.
const MIP_BAND_BYTES: u64 = 64 << 20;

/// One mip level on the GPU: the next smaller level of `image`, in bands of destination rows,
/// each band uploading only the source rows it reads.
fn downsample_on(
    jobs: &mut GpuJobs,
    image: &ImageData,
    space: ColorSpace,
) -> Result<ImageData, String> {
    downsample_in_bands(jobs, image, space, MIP_BAND_BYTES)
}

fn downsample_in_bands(
    jobs: &mut GpuJobs,
    image: &ImageData,
    space: ColorSpace,
    band_bytes: u64,
) -> Result<ImageData, String> {
    let (width, height) = ((image.width / 2).max(1), (image.height / 2).max(1));
    let decode: Vec<u32> = crate::texture::srgb_decode_table()
        .iter()
        .map(|&v| u32::from(v))
        .collect();
    let row_bytes = u64::from(image.width) * 4;
    // Destination rows a band: each reads two source rows.
    let band = ((band_bytes / (2 * row_bytes)).max(1) as u32).min(height);
    let mut rgba8 = Vec::with_capacity((width * height * 4) as usize);
    let mut first = 0u32;
    while first < height {
        let rows = band.min(height - first);
        // The source rows the band reads: from `2 · first` to the last one its last row's
        // pair reaches, clamped to the image as the CPU's filter clamps. The kernel clamps to
        // the band's last row, which is the image's last wherever a clamp happens.
        let src_first = 2 * first;
        let src_end = (2 * (first + rows)).min(image.height).max(src_first + 1);
        let params: [u32; 8] = [
            image.width,
            src_end - src_first,
            width,
            rows,
            u32::from(space == ColorSpace::Srgb),
            0,
            0,
            0,
        ];
        let count = width * rows;
        let source = &image.rgba8[(u64::from(src_first) * row_bytes) as usize
            ..(u64::from(src_end) * row_bytes) as usize];
        let mut out = jobs.run_kernel(
            "mips",
            &mip_kernel(),
            count,
            &[
                Binding::Uniform(bytemuck::cast_slice(&params)),
                Binding::Read(source),
                Binding::Read(bytemuck::cast_slice(&decode)),
                Binding::Output(u64::from(count) * 4),
            ],
        )?;
        let mut band_texels = out.remove(0);
        band_texels.truncate((count * 4) as usize);
        rgba8.extend_from_slice(&band_texels);
        first += rows;
    }
    Ok(ImageData {
        width,
        height,
        rgba8,
    })
}

/// One mip level on the GPU in bands of at most `band_bytes` of source: for the tests, which
/// show a level streamed in many bands is the same bytes.
#[doc(hidden)]
pub fn downsample_with_jobs(
    jobs: &mut GpuJobs,
    image: &ImageData,
    space: ColorSpace,
    band_bytes: u64,
) -> Result<ImageData, String> {
    downsample_in_bands(jobs, image, space, band_bytes)
}

/// How many box-filter levels down an image goes before neither side is over `max_side`.
fn preview_levels(mut width: u32, mut height: u32, max_side: u32) -> u32 {
    let mut levels = 0;
    while (width > max_side.max(1) || height > max_side.max(1)) && (width > 1 || height > 1) {
        (width, height) = ((width / 2).max(1), (height / 2).max(1));
        levels += 1;
    }
    levels
}

/// `image` reduced by the mips' box filter until neither side is over `max_side`: the import
/// dialog's preview of a texture (Phase 57b), on the CPU.
pub fn preview(image: &ImageData, space: ColorSpace, max_side: u32) -> ImageData {
    let mut level = image.clone();
    for _ in 0..preview_levels(image.width, image.height, max_side) {
        level = level.downsample(space);
    }
    level
}

/// The same on a GPU the caller holds: each level a mip level on the GPU, streamed in bands.
pub fn preview_with_jobs(
    jobs: &mut GpuJobs,
    image: &ImageData,
    space: ColorSpace,
    max_side: u32,
) -> Result<ImageData, String> {
    let levels = preview_levels(image.width, image.height, max_side);
    if levels == 0 {
        return Ok(image.clone());
    }
    let mut level = downsample_on(jobs, image, space)?;
    for _ in 1..levels {
        level = downsample_on(jobs, &level, space)?;
    }
    Ok(level)
}

/// [`preview`] on the device asked for: the import dialog's texture previews take the mips'
/// path (Phase 57b), byte-identical to the CPU's, so `auto` takes the GPU.
pub fn preview_on(
    image: &ImageData,
    space: ColorSpace,
    max_side: u32,
    device: ToolDevice,
    verify: bool,
) -> Result<(ImageData, Ran), String> {
    let compare = |a: &ImageData, b: &ImageData| {
        if (a.width, a.height) != (b.width, b.height) {
            return Err(format!(
                "{} × {} against {} × {}",
                a.width, a.height, b.width, b.height
            ));
        }
        identical(&a.rgba8, &b.rgba8)
    };
    let task = Task {
        name: "texture preview",
        equivalence: Equivalence::Identical,
        compare: &compare,
    };
    ackee_gpu_jobs::run(
        device,
        verify,
        &task,
        |jobs| preview_with_jobs(jobs, image, space, max_side),
        || preview(image, space, max_side),
    )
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
        // A copy has no GPU path: there is nothing for `verify` to compare, and it says so.
        let reason = verify.then(|| "the nearest filter has no GPU path to verify".to_owned());
        return Ok((image.mip_chain_with(space, filter), Ran::Cpu { reason }));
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

impl<'a> BlockSource<'a> {
    /// The texture format, a texel's bytes and the texels.
    fn parts(self) -> (wgpu::TextureFormat, usize, &'a [u8]) {
        match self {
            Self::Rgba8(bytes) => (wgpu::TextureFormat::Rgba8Unorm, 4, bytes),
            Self::Rgba16f(bytes) => (wgpu::TextureFormat::Rgba16Float, 8, bytes),
        }
    }
}

/// How many rows of texels one submission encodes: a 16K BC7 level is 64 of them, each far
/// inside a driver's timeout.
const BLOCK_ROWS_PER_SUBMIT: u32 = 256;

/// `block_compression`'s GPU encoder for this device, its pipelines built once, or why they
/// don't build there: Direct3D 12's default compiler (FXC) rejects its BC6H shader, so on a
/// D3D12 device without DXC (`WGPU_DX12_COMPILER=dxc` and `dxcompiler.dll`) every level is
/// the CPU's.
struct BlockEncoder(Result<block_compression::GpuBlockCompressor, String>);

impl BlockEncoder {
    fn build(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self(
            ackee_gpu_jobs::scoped_on(device, "the block encoders do not build", |device| {
                block_compression::GpuBlockCompressor::new(device.clone(), queue.clone())
            })
            // The first lines: the rest is the compiler's every warning.
            .map_err(|error| error.lines().take(3).collect::<Vec<_>>().join(" ")),
        )
    }
}

/// A level to block-compress on the GPU: its texels, whole blocks each way.
#[derive(Debug)]
pub(crate) struct BlockLevel<'a> {
    pub variant: block_compression::CompressionVariant,
    pub source: BlockSource<'a>,
    pub width: u32,
    pub height: u32,
}

/// Levels' blocks on their way back from the GPU: each buffer with the sizes of the levels in it.
#[derive(Debug)]
pub(crate) struct PendingBlocks(Vec<(ackee_gpu_jobs::Pending, Vec<usize>)>);

impl PendingBlocks {
    /// Waits for them: each level's blocks, in order.
    pub fn wait(self) -> Result<Vec<Vec<u8>>, String> {
        let mut levels = Vec::new();
        for (pending, sizes) in self.0 {
            let bytes = pending.wait()?;
            let mut rest = bytes.as_slice();
            for size in sizes {
                let (level, after) = rest.split_at(size);
                levels.push(level.to_vec());
                rest = after;
            }
        }
        Ok(levels)
    }
}

/// How many bytes of texels are on their way to the GPU at once: an upload waits in memory the
/// driver sees until the GPU has read it, and a 16K half-float level is two gigabytes.
const UPLOADS_IN_FLIGHT: usize = 256 << 20;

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
    let level = BlockLevel {
        variant,
        source,
        width,
        height,
    };
    Ok(submit_blocks(jobs, &[level])?.wait()?.remove(0))
}

/// [`compress_on`] for all of a texture's levels, submitted together and read back once, so the
/// GPU goes from one to the next without this thread between them.
pub(crate) fn submit_blocks(
    jobs: &mut GpuJobs,
    levels: &[BlockLevel<'_>],
) -> Result<PendingBlocks, String> {
    jobs.begin()?;
    let largest = jobs.device().limits().max_texture_dimension_2d;
    for &BlockLevel {
        source,
        width,
        height,
        ..
    } in levels
    {
        if !width.is_multiple_of(4) || !height.is_multiple_of(4) || width == 0 || height == 0 {
            return Err(format!("{width} × {height} is not whole blocks"));
        }
        if width.max(height) > largest {
            return Err(format!(
                "{width} × {height} is larger than the device's textures ({largest})"
            ));
        }
        let (_, texel_bytes, bytes) = source.parts();
        if bytes.len() != width as usize * height as usize * texel_bytes {
            return Err(format!("{} bytes for {width} × {height}", bytes.len()));
        }
    }
    if jobs.compiles_with_fxc() {
        return Err(format!(
            "the block encoders need DXC on {}: FXC rejects BC6H's and takes minutes over the \
             rest (WGPU_DX12_COMPILER=dxc, with dxcompiler.dll and dxil.dll where they load)",
            jobs.adapter_name()
        ));
    }
    let device = jobs.device().clone();
    let queue = jobs.queue().clone();
    let mut pending = Vec::new();
    let mut uploading = 0;
    let mut rest = levels;
    while !rest.is_empty() {
        // As many levels as one buffer of blocks holds: all of them but for the largest images.
        let mut sizes: Vec<usize> = Vec::new();
        for level in rest {
            let size = level.variant.blocks_byte_size(level.width, level.height);
            let total = sizes.iter().sum::<usize>() + size;
            if !sizes.is_empty() && total as u64 > jobs.largest_storage_buffer() {
                break;
            }
            sizes.push(size);
        }
        let (group, after) = rest.split_at(sizes.len());
        rest = after;
        let total = sizes.iter().sum::<usize>() as u64;
        let (width, height) = (group[0].width, group[0].height);
        jobs.check_buffer(&format!("a {width} × {height} level's blocks"), total, true)?;
        let blocks = jobs.scoped(
            &format!("cannot hold a {width} × {height} level"),
            |device| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("blocks"),
                    size: total,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                })
            },
        )?;
        let mut start = 0;
        for (level, size) in group.iter().zip(&sizes) {
            let (variant, width, height) = (level.variant, level.width, level.height);
            let (format, texel_bytes, bytes) = level.source.parts();
            // One band of rows at a time through a texture a band tall: a level's texels are
            // never on the GPU all at once, and every band is encoded from the top of its
            // texture. `block_compression` 0.10's BC1-BC5 shaders ignore the row offset its
            // tasks take (only BC6H's and BC7's add it), so a band read from further down one
            // tall texture would encode the first band's rows again.
            let band = height.min(BLOCK_ROWS_PER_SUBMIT);
            let (texture, view) = jobs.scoped(
                &format!("cannot hold a {width} × {height} level"),
                |device| {
                    let texture = device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("block source"),
                        size: wgpu::Extent3d {
                            width,
                            height: band,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                        view_formats: &[],
                    });
                    let view = texture.create_view(&Default::default());
                    (texture, view)
                },
            )?;
            let row_bytes = width as usize * texel_bytes;
            let mut row = 0;
            while row < height {
                let rows = (height - row).min(band);
                let texels = &bytes[row as usize * row_bytes..(row + rows) as usize * row_bytes];
                if uploading + texels.len() > UPLOADS_IN_FLIGHT {
                    jobs.wait()?;
                    uploading = 0;
                }
                uploading += texels.len();
                queue.write_texture(
                    texture.as_image_copy(),
                    texels,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row_bytes as u32),
                        rows_per_image: Some(rows),
                    },
                    wgpu::Extent3d {
                        width,
                        height: rows,
                        depth_or_array_layers: 1,
                    },
                );
                let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
                let encoder = match &mut jobs.kept(BlockEncoder::build).0 {
                    Ok(encoder) => encoder,
                    Err(reason) => return Err(reason.clone()),
                };
                encoder.add_compression_task(
                    variant,
                    &view,
                    width,
                    rows,
                    &blocks,
                    None,
                    Some((start + variant.blocks_byte_size(width, row)) as u32),
                );
                let mut commands =
                    device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
                {
                    let mut pass = commands.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("block compression"),
                        timestamp_writes: None,
                    });
                    encoder.compress(&mut pass);
                }
                jobs.submit([commands.finish()]);
                if let Some(error) = pollster::block_on(scope.pop()) {
                    return Err(format!("the block encoder failed: {error}"));
                }
                row += rows;
            }
            start += size;
        }
        pending.push((jobs.read_later(&blocks, total)?, sizes));
    }
    Ok(PendingBlocks(pending))
}
