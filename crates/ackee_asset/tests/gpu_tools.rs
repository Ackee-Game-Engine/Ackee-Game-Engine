//! Phase 57b: mips on the GPU, held byte for byte to the CPU's, on the samples' own textures
//! and on odd sizes. Runs on a software adapter where there is no GPU, and is skipped with a
//! message where there is no device at all.

use ackee_asset::gpu_tools::mip_chain_with_jobs;
use ackee_asset::{
    ColorSpace, CookedTexture, ImageData, MipFilter, SourceImage, TextureEncoding,
    TextureProcessing, TextureUsage,
};
use ackee_gpu_jobs::GpuJobs;

fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn mips_are_byte_identical_to_the_cpus() {
    let mut jobs = match GpuJobs::new_allowing_software() {
        Ok(jobs) => jobs,
        Err(error) => {
            eprintln!("skipping: {error}");
            return;
        }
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
};
const NORMAL: TextureUsage = TextureUsage {
    color: false,
    normal: true,
    data: false,
    sprite: false,
};

/// BC7, BC5 and BC6H blocks from the GPU encoder, against the CPU's, measured on the samples'
/// textures: every level within `GPU_BLOCK_PSNR` of the CPU's decoded texels.
#[test]
fn gpu_blocks_are_within_the_stated_psnr_of_the_cpus() {
    let mut jobs = match GpuJobs::new_allowing_software() {
        Ok(jobs) => jobs,
        Err(error) => {
            eprintln!("skipping: {error}");
            return;
        }
    };
    let mut checked = Vec::new();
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
            "samples/blaster_assets/textures/ship.png",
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
        let source = SourceImage::decode(&path, &bytes).unwrap();
        let processing = TextureProcessing::default();
        let cpu = CookedTexture::cook_source(&source, usage, &processing, true);
        let gpu =
            CookedTexture::cook_source_gpu(&mut jobs, &source, usage, &processing, true).unwrap();
        assert_eq!(cpu.encoding, expected, "{name}");
        let worst = (0..cpu.levels.len())
            .map(|level| gpu.level_psnr(&cpu, level))
            .fold(f64::INFINITY, f64::min);
        eprintln!(
            "{name} as {expected:?}: worst level {worst:.1} dB from the CPU's (identical: {})",
            gpu == cpu
        );
        gpu.held_to(&cpu).unwrap_or_else(|e| panic!("{name}: {e}"));
        checked.push(expected);
    }
    for encoding in [
        TextureEncoding::Bc7,
        TextureEncoding::Bc5,
        TextureEncoding::Bc6h,
    ] {
        assert!(checked.contains(&encoding), "{encoding:?} was measured");
    }
}

/// Uncompressed, the GPU's cook is the CPU's to the byte, and so is what `auto` may take.
#[test]
fn an_uncompressed_cook_on_the_gpu_is_the_cpus() {
    let mut jobs = match GpuJobs::new_allowing_software() {
        Ok(jobs) => jobs,
        Err(error) => {
            eprintln!("skipping: {error}");
            return;
        }
    };
    let path = root().join("samples/blaster_assets/textures/ship.png");
    let source = SourceImage::decode(&path, &std::fs::read(&path).unwrap()).unwrap();
    let processing = TextureProcessing::default();
    let cpu = CookedTexture::cook_source(&source, COLOR, &processing, false);
    let gpu =
        CookedTexture::cook_source_gpu(&mut jobs, &source, COLOR, &processing, false).unwrap();
    assert!(cpu == gpu, "the same bytes");
}
