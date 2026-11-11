//! Phase 57b: a texture set's channel packing on the GPU gives the CPU's texels to the byte --
//! 8-bit and 16-bit sources of different sizes sampled at their nearest texels, fills, a pack
//! streamed in many bands and split into many dispatches -- and a material written with
//! `--gpu --verify` is the same files as one written on the CPU. A floating-point source stays
//! on the CPU and says why. Skipped with a message where there is no GPU, unless
//! `ACKEE_REQUIRE_GPU=1`. `--nocapture` prints the timings.

use std::time::Instant;

use ackee_asset::{SourceImage, SourceTexels};
use ackee_gpu_jobs::{GpuJobs, ToolDevice};
use ackee_import::channel_pack::{
    ChannelSource, pack_texels, pack_texels_gpu, pack_texels_gpu_in_bands, pack_texels_on,
};

fn noise(seed: u32, count: usize) -> impl Iterator<Item = u32> {
    let mut state = seed | 1;
    (0..count).map(move |_| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    })
}

fn rgba8(width: u32, height: u32, seed: u32) -> SourceImage {
    SourceImage {
        width,
        height,
        texels: SourceTexels::Rgba8(
            noise(seed, (width * height * 4) as usize)
                .map(|v| v as u8)
                .collect(),
        ),
    }
}

fn rgba16(width: u32, height: u32, seed: u32) -> SourceImage {
    SourceImage {
        width,
        height,
        texels: SourceTexels::Rgba16(
            noise(seed, (width * height * 4) as usize)
                .map(|v| v as u16)
                .collect(),
        ),
    }
}

#[test]
fn packs_on_the_gpu_are_the_cpu_packs() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let (occlusion, roughness, metallic) = (rgba8(97, 61, 1), rgba8(256, 160, 2), rgba8(13, 7, 3));
    let base = rgba8(256, 160, 4);
    let wide = rgba16(200, 33, 5);
    let cases: Vec<(&str, [ChannelSource<'_>; 4], [f64; 4])> = vec![
        (
            "ORM from three sizes",
            [
                Some((&occlusion, 0, false)),
                Some((&roughness, 1, false)),
                Some((&metallic, 2, false)),
                None,
            ],
            [1.0, 1.0, 0.0, 1.0],
        ),
        (
            "colour with opacity in alpha",
            [
                Some((&base, 0, true)),
                Some((&base, 1, true)),
                Some((&base, 2, true)),
                Some((&metallic, 3, false)),
            ],
            [1.0; 4],
        ),
        (
            "a 16-bit roughness among 8-bit maps",
            [
                Some((&occlusion, 0, false)),
                Some((&wide, 2, false)),
                None,
                Some((&base, 3, false)),
            ],
            [1.0, 1.0, 0.0, 0.5],
        ),
        (
            "fills only",
            [None, None, None, None],
            [0.25, 1.0, 0.0, 0.7],
        ),
    ];
    for (name, channels, fill) in &cases {
        let cpu = pack_texels(channels, *fill);
        let gpu = pack_texels_gpu(&mut jobs, channels, *fill).unwrap();
        assert_eq!(cpu, gpu, "{name}");
        // Streamed in bands of about a row, and split into dispatches of 97 texels.
        let banded = pack_texels_gpu_in_bands(&mut jobs, channels, *fill, 1).unwrap();
        assert_eq!(cpu, banded, "{name}, a band a row");
    }
    jobs.split_finely(97);
    let (name, channels, fill) = &cases[0];
    let split = pack_texels_gpu_in_bands(&mut jobs, channels, *fill, 4096).unwrap();
    assert_eq!(pack_texels(channels, *fill), split, "{name}, split");
}

#[test]
fn verify_holds_the_gpu_to_the_cpu_and_float_maps_stay_on_the_cpu() {
    if GpuJobs::for_tests().is_none() {
        return;
    }
    let (a, b) = (rgba8(64, 64, 9), rgba16(32, 128, 10));
    let channels = [
        Some((&a, 0, false)),
        Some((&b, 1, false)),
        Some((&a, 2, false)),
        None,
    ];
    let (packed, ran) = pack_texels_on(&channels, [1.0; 4], ToolDevice::Gpu, true).unwrap();
    assert!(ran.on_gpu());
    assert_eq!(packed, pack_texels(&channels, [1.0; 4]));
    let (_, ran) = pack_texels_on(&channels, [1.0; 4], ToolDevice::Cpu, false).unwrap();
    assert!(!ran.on_gpu());
    let float = SourceImage {
        width: 4,
        height: 4,
        texels: SourceTexels::Rgba32F(vec![0.5; 64]),
    };
    let channels = [Some((&float, 0, true)), None, None, None];
    let (_, ran) = pack_texels_on(&channels, [1.0; 4], ToolDevice::Gpu, true).unwrap();
    match ran {
        ackee_gpu_jobs::Ran::Cpu {
            reason: Some(reason),
        } => {
            assert!(reason.contains("floating-point"), "{reason}")
        }
        other => panic!("a float map ran {other:?}"),
    }
}

/// A 4096² ORM from three 4096² grey maps, packed on the CPU and on the GPU, and the PNG
/// written from it: the times the import pays.
#[test]
fn a_4k_orm_pack_is_measured() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let size = 4096;
    let maps = [
        rgba8(size, size, 21),
        rgba8(size, size, 22),
        rgba8(size, size, 23),
    ];
    let channels = [
        Some((&maps[0], 0, false)),
        Some((&maps[1], 0, false)),
        Some((&maps[2], 0, false)),
        None,
    ];
    let fill = [1.0, 1.0, 0.0, 1.0];
    pack_texels_gpu(&mut jobs, &[None, None, None, None], fill).unwrap();
    let started = Instant::now();
    let cpu = pack_texels(&channels, fill);
    let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    let gpu = pack_texels_gpu(&mut jobs, &channels, fill).unwrap();
    let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    let png = gpu.to_png();
    let png_ms = started.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "a {size}² ORM on {}: packing on the CPU {cpu_ms:.0} ms, on the GPU {gpu_ms:.0} ms; \
         writing its PNG ({} bytes) {png_ms:.0} ms",
        jobs.adapter_name(),
        png.len()
    );
    assert_eq!(cpu, gpu);
}
