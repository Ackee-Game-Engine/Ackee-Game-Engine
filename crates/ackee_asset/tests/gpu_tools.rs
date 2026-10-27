//! Phase 57b: mips on the GPU, held byte for byte to the CPU's, on the samples' own textures
//! and on odd sizes; block compression held to the CPU's within a PSNR. Runs on a software
//! adapter where there is no GPU, and is skipped with a message where there is no device at
//! all, unless `ACKEE_REQUIRE_GPU=1`, which makes that a failure. `WGPU_BACKEND=dx12` (or
//! `vulkan`) picks the backend measured; `--nocapture` prints each measurement.

use ackee_asset::gpu_tools::mip_chain_with_jobs;
use ackee_asset::{
    ColorSpace, CookedTexture, ImageData, MipFilter, SourceImage, SourceTexels, TextureEncoding,
    TextureProcessing, TextureUsage,
};
use ackee_gpu_jobs::GpuJobs;

fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn mips_are_byte_identical_to_the_cpus() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    // Odd sizes, both colour spaces, every byte value.
    let odd = ImageData {
        width: 37,
        height: 11,
        rgba8: (0..37 * 11 * 4).map(|i| (i * 97 % 256) as u8).collect(),
    };
    let mut images = vec![("odd", odd)];
    for name in [
        "samples/demo_assets/textures/grid.png",
        "samples/blaster_assets/textures/nebula.png",
        "samples/blaster_assets/textures/ship.png",
    ] {
        let path = root().join(name);
        if let Ok(image) = ackee_asset::load_image(&path) {
            images.push((name, image));
        }
    }
    for (name, image) in &images {
        for space in [ColorSpace::Srgb, ColorSpace::Linear] {
            let cpu = image.mip_chain_with(space, MipFilter::Box);
            let gpu = mip_chain_with_jobs(&mut jobs, image, space).unwrap();
            assert_eq!(cpu.len(), gpu.len(), "{name}");
            for (level, (c, g)) in cpu.iter().zip(&gpu).enumerate() {
                assert_eq!(
                    (c.width, c.height),
                    (g.width, g.height),
                    "{name} level {level}"
                );
                assert!(c.rgba8 == g.rgba8, "{name} {space:?} level {level} differs");
            }
        }
    }
    assert!(
        images.len() > 1,
        "a sample texture was checked as well as the odd one"
    );
}

const COLOR: TextureUsage = TextureUsage {
    color: true,
    normal: false,
    data: false,
    sprite: false,
    mask: false,
};
const NORMAL: TextureUsage = TextureUsage {
    color: false,
    normal: true,
    data: false,
    sprite: false,
    mask: false,
};

/// A cook on the GPU, or `None` with a message where the block encoders do not build on this
/// device (Direct3D 12's default compiler, FXC, rejects BC6H's shader and takes minutes over
/// BC7's; with DXC they build): the cook falls back to the CPU there.
fn gpu_cook(
    jobs: &mut GpuJobs,
    source: &SourceImage,
    usage: TextureUsage,
    compress: bool,
) -> Option<CookedTexture> {
    match CookedTexture::cook_source_gpu(
        jobs,
        source,
        usage,
        &TextureProcessing::default(),
        compress,
    ) {
        Ok(cooked) => Some(cooked),
        Err(reason) if reason.contains("do not build") || reason.contains("need DXC") => {
            eprintln!("skipped on {}: {reason}", jobs.adapter_name());
            None
        }
        Err(reason) => panic!("{reason}"),
    }
}

/// A high dynamic range picture with the range a real sky has: shadows at a thousandth, a
/// sky from 0.1 to 5, a sun disk at 40,000, and one texel past what a half float holds.
fn hdr_sky(width: u32, height: u32) -> SourceImage {
    let mut texels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let (u, v) = (x as f32 / width as f32, y as f32 / height as f32);
            let sky = 0.1 + 4.9 * (1.0 - v).powi(3) * (0.6 + 0.4 * (u * 12.0).sin().abs());
            let shade = if v > 0.75 { 0.001 + 0.002 * u } else { sky };
            let (du, dv) = (u - 0.3, v - 0.2);
            let sun = if du * du + dv * dv < 0.0036 {
                40_000.0
            } else {
                0.0
            };
            texels.extend([
                shade + sun,
                shade * 0.9 + sun * 0.95,
                shade * 0.8 + sun * 0.85,
                1.0,
            ]);
        }
    }
    texels[4 * (5 * width as usize + 5)] = 1.0e6;
    SourceImage {
        width,
        height,
        texels: SourceTexels::Rgba32F(texels),
    }
}

/// BC7, BC5 and BC6H blocks from the GPU encoder, against the CPU's, measured on the samples'
/// textures, the samples' normal maps (BC5) and a high dynamic range sky over its whole range
/// (BC6H): every level within `GPU_BLOCK_PSNR` of the CPU's decoded texels. Prints each
/// texture's worst level and both encoders' times.
#[test]
fn gpu_blocks_are_within_the_stated_psnr_of_the_cpus() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let mut sources = Vec::new();
    for (name, usage, expected) in [
        (
            "samples/blaster_assets/textures/nebula.png",
            COLOR,
            TextureEncoding::Bc7,
        ),
        (
            "samples/blaster_assets/textures/ship.png",
            COLOR,
            TextureEncoding::Bc7,
        ),
        (
            "samples/character_assets/textures/character_normal.png",
            NORMAL,
            TextureEncoding::Bc5,
        ),
        (
            "samples/portrait_assets/Ada_head_normal.png",
            NORMAL,
            TextureEncoding::Bc5,
        ),
        (
            "samples/character_assets/sky/studio.hdr",
            COLOR,
            TextureEncoding::Bc6h,
        ),
    ] {
        let path = root().join(name);
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        sources.push((
            name.to_owned(),
            SourceImage::decode(&path, &bytes).unwrap(),
            usage,
            expected,
        ));
    }
    sources.push((
        "a sky from 0.001 to 40,000 (synthetic)".to_owned(),
        hdr_sky(512, 256),
        COLOR,
        TextureEncoding::Bc6h,
    ));
    let mut checked = Vec::new();
    for (name, source, usage, expected) in &sources {
        let processing = TextureProcessing::default();
        let started = std::time::Instant::now();
        let cpu = CookedTexture::cook_source(source, *usage, &processing, true);
        let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
        // Once to build the encoder's pipelines, once timed.
        if gpu_cook(&mut jobs, source, *usage, true).is_none() {
            return;
        }
        let started = std::time::Instant::now();
        let gpu = gpu_cook(&mut jobs, source, *usage, true).unwrap();
        let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(cpu.encoding, *expected, "{name}");
        let worst = (0..cpu.levels.len())
            .map(|level| gpu.level_psnr(&cpu, level))
            .fold(f64::INFINITY, f64::min);
        eprintln!(
            "{name} ({}x{}) as {expected:?} on {}: worst level {worst:.1} dB from the CPU's \
             (identical: {}); CPU {cpu_ms:.1} ms, GPU {gpu_ms:.1} ms",
            source.width,
            source.height,
            jobs.adapter_name(),
            gpu == cpu
        );
        gpu.held_to(&cpu).unwrap_or_else(|e| panic!("{name}: {e}"));
        checked.push(*expected);
    }
    for encoding in [
        TextureEncoding::Bc7,
        TextureEncoding::Bc5,
        TextureEncoding::Bc6h,
    ] {
        assert!(checked.contains(&encoding), "{encoding:?} was measured");
    }
}

/// BC6H keeps a high dynamic range picture's range: a sun of 40,000 decodes near 40,000, not
/// 1, and a texel past a half float's largest value is stored as that value, not infinity.
#[test]
fn bc6h_keeps_the_whole_range() {
    let source = hdr_sky(64, 32);
    let cooked = CookedTexture::cook_source(&source, COLOR, &TextureProcessing::default(), true);
    assert_eq!(cooked.encoding, TextureEncoding::Bc6h);
    let texels = cooked.decode_level_rgb32f(0);
    let brightest = texels.iter().map(|t| t[0]).fold(0.0f32, f32::max);
    assert!(texels.iter().flatten().all(|v| v.is_finite()));
    assert!(
        brightest >= 40_000.0 * 0.98,
        "the sun and the hot texel keep their range: {brightest}"
    );
    // The sun disk's centre, 40,000 within BC6H's precision.
    let (sx, sy) = ((0.3 * 64.0) as usize, (0.2 * 32.0) as usize);
    let sun = texels[sy * 64 + sx][0];
    assert!((sun - 40_000.0).abs() < 40_000.0 * 0.05, "the sun: {sun}");
    // A shadow at a thousandth keeps its stop.
    let shadow = texels[30 * 64 + 2][0];
    assert!((0.0005..0.004).contains(&shadow), "a shadow: {shadow}");
    // And the GPU's blocks of it are within the PSNR over that range.
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    if let Some(gpu) = gpu_cook(&mut jobs, &source, COLOR, true) {
        gpu.held_to(&cooked).unwrap();
    }
}

/// A level larger than the device can hold is turned away with the reason, before anything
/// is made, rather than panicking in validation; the device is still good afterwards.
#[test]
fn a_level_too_large_for_the_device_is_turned_away() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let side = jobs
        .device()
        .limits()
        .max_texture_dimension_2d
        .next_multiple_of(4)
        + 4;
    let error = ackee_asset::gpu_tools::compress_on(
        &mut jobs,
        block_compression::CompressionVariant::BC5,
        ackee_asset::gpu_tools::BlockSource::Rgba8(&[]),
        side,
        4,
    )
    .unwrap_err();
    assert!(error.contains("larger than the device"), "{error}");
    assert!(!jobs.is_lost());
}

/// Uncompressed, the GPU's cook is the CPU's to the byte, and so is what `auto` may take.
#[test]
fn an_uncompressed_cook_on_the_gpu_is_the_cpus() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let path = root().join("samples/blaster_assets/textures/ship.png");
    let source = SourceImage::decode(&path, &std::fs::read(&path).unwrap()).unwrap();
    let processing = TextureProcessing::default();
    let cpu = CookedTexture::cook_source(&source, COLOR, &processing, false);
    let gpu =
        CookedTexture::cook_source_gpu(&mut jobs, &source, COLOR, &processing, false).unwrap();
    assert!(cpu == gpu, "the same bytes");
}

/// A mip level streamed to the GPU in bands -- of one destination row, of a few, of odd
/// heights whose last source row is never read -- is the CPU's level to the byte.
#[test]
fn mips_streamed_in_bands_are_the_cpus() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    for (width, height) in [(37, 11), (64, 64), (5, 1), (1, 9), (130, 67)] {
        let image = ImageData {
            width,
            height,
            rgba8: (0..width * height * 4)
                .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
                .collect(),
        };
        for space in [ColorSpace::Srgb, ColorSpace::Linear] {
            let cpu = image.downsample(space);
            for band_bytes in [1, u64::from(width) * 4 * 6, 1 << 20] {
                let gpu = ackee_asset::gpu_tools::downsample_with_jobs(
                    &mut jobs, &image, space, band_bytes,
                )
                .unwrap();
                assert_eq!((cpu.width, cpu.height), (gpu.width, gpu.height));
                assert!(
                    cpu.rgba8 == gpu.rgba8,
                    "{width} × {height} {space:?} in bands of {band_bytes} bytes"
                );
            }
        }
    }
}

/// The import dialog's texture previews (Phase 57b) are the mips' box filter down to the size
/// asked for, the same bytes on the GPU, and `preview_on` holds them to the CPU's with
/// `--verify`.
#[test]
fn texture_previews_on_the_gpu_are_the_cpus() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let image = ImageData {
        width: 1000,
        height: 300,
        rgba8: (0..1000u32 * 300 * 4)
            .map(|i| (i.wrapping_mul(40_503) >> 7) as u8)
            .collect(),
    };
    for max in [256, 100, 1, 4096] {
        let cpu = ackee_asset::gpu_tools::preview(&image, ColorSpace::Srgb, max);
        assert!(cpu.width <= max && cpu.height <= max);
        let gpu =
            ackee_asset::gpu_tools::preview_with_jobs(&mut jobs, &image, ColorSpace::Srgb, max)
                .unwrap();
        assert_eq!((cpu.width, cpu.height), (gpu.width, gpu.height), "{max}");
        assert!(cpu.rgba8 == gpu.rgba8, "a preview of at most {max}");
    }
    let (preview, ran) = ackee_asset::gpu_tools::preview_on(
        &image,
        ColorSpace::Srgb,
        256,
        ackee_gpu_jobs::ToolDevice::Gpu,
        true,
    )
    .unwrap();
    assert!(ran.on_gpu());
    assert_eq!((preview.width, preview.height), (250, 75));
}

/// A large texture's preview, on the CPU and the GPU: what the import dialog waits for after
/// decoding. 8K here; `--ignored` adds 16K (two gigabytes of memory).
#[test]
fn a_large_texture_preview_is_measured() {
    measure_preview(8192);
}

#[test]
#[ignore = "a 16K texture's preview: two gigabytes of memory, run by hand"]
fn a_16k_texture_preview_is_measured() {
    measure_preview(16384);
}

fn measure_preview(side: u32) {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let image = ImageData {
        width: side,
        height: side,
        rgba8: (0..side * side)
            .flat_map(|i| {
                let v = i.wrapping_mul(2_654_435_761);
                [v as u8, (v >> 8) as u8, (v >> 16) as u8, 255]
            })
            .collect(),
    };
    ackee_asset::gpu_tools::preview_with_jobs(
        &mut jobs,
        &ImageData {
            width: 4,
            height: 4,
            rgba8: vec![0; 64],
        },
        ColorSpace::Srgb,
        2,
    )
    .unwrap();
    let started = std::time::Instant::now();
    let cpu = ackee_asset::gpu_tools::preview(&image, ColorSpace::Srgb, 256);
    let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = std::time::Instant::now();
    let gpu = ackee_asset::gpu_tools::preview_with_jobs(&mut jobs, &image, ColorSpace::Srgb, 256)
        .unwrap();
    let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "a {side}² texture's 256-texel preview on {}: CPU {cpu_ms:.0} ms, GPU {gpu_ms:.0} ms",
        jobs.adapter_name()
    );
    assert!(cpu.rgba8 == gpu.rgba8);
}
