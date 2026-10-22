//! Phase 57c: the sky cook's GPU passes held to the CPU's -- the GGX prefilter, the SH
//! projection, and an HDRI's sun and upper-hemisphere integral -- on analytic skies with a sun
//! of known direction and on the samples' studio HDRI. Skipped with a message where there is
//! no device, unless `ACKEE_REQUIRE_GPU=1`. `--nocapture` prints what each measured.

use std::time::Instant;

use ackee_asset::environment::{
    EnvironmentSettings, HdrImage, prefilter, project_irradiance, source_chain,
};
use ackee_asset::gpu_sky::{
    HdriPasses, SH_TOLERANCE, SUN_DIRECTION_TOLERANCE_DEGREES, irradiance_on, prefilter_on,
    sh_difference, specular_held_to,
};
use ackee_asset::sky::{
    SkyAsset, SkyExposure, SkySource, SunMode, cook_with, cook_with_gpu, cook_with_on,
    equirectangular, sun, sun_on,
};
use ackee_gpu_jobs::{GpuJobs, ToolDevice};
use glam::{Quat, Vec3};

fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Where the analytic skies' sun is.
fn sun_direction() -> Vec3 {
    Vec3::new(0.45, 0.62, -0.3).normalize()
}

/// A clear sky: blue above, a brighter horizon, dark ground, and a sun of 20,000 within 0.6
/// degrees of [`sun_direction`].
fn clear_sky(d: Vec3) -> Vec3 {
    if d.angle_between(sun_direction()).to_degrees() < 0.6 {
        return Vec3::new(20_000.0, 19_000.0, 17_500.0);
    }
    let up = d.y.max(0.0);
    let sky = Vec3::new(0.25, 0.45, 1.1) * (0.4 + 0.6 * up) + Vec3::splat(0.8) * (1.0 - up).powi(6);
    match d.y < 0.0 {
        true => Vec3::new(0.08, 0.07, 0.05) * (1.0 + d.x.abs()),
        false => sky,
    }
}

/// Radiance by direction.
type Sky = Box<dyn Fn(Vec3) -> Vec3>;

fn studio() -> Option<HdrImage> {
    let bytes = std::fs::read(root().join("samples/character_assets/sky/studio.hdr")).ok()?;
    HdrImage::decode(&bytes).ok()
}

/// Specular cubes within `SPECULAR_TOLERANCE` of the sky's brightest value but for a few
/// texels on a face's corner (`specular_held_to`), and SH
/// coefficients within [`SH_TOLERANCE`] of the largest, on a clear sky with a sun and on the
/// studio HDRI, at the cook's default sizes.
#[test]
fn specular_cubes_and_irradiance_are_within_tolerance_of_the_cpus() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let settings = EnvironmentSettings::default();
    let mut skies: Vec<(&str, Sky)> = vec![("a clear sky with a sun", Box::new(clear_sky))];
    if let Some(image) = studio() {
        skies.push(("studio.hdr", Box::new(move |d| image.sample(d))));
    }
    for (name, sky) in &skies {
        let source = source_chain(sky, settings);
        let started = Instant::now();
        let cpu = prefilter(&source, settings);
        let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
        prefilter_on(&mut jobs, &source, settings).unwrap();
        let started = Instant::now();
        let gpu = prefilter_on(&mut jobs, &source, settings).unwrap();
        let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
        let specular = specular_held_to(&gpu, &cpu).unwrap_or_else(|e| panic!("{name}: {e}"));
        let sh_cpu = project_irradiance(&source);
        let sh_gpu = irradiance_on(&mut jobs, &source).unwrap();
        let sh = sh_difference(&sh_gpu, &sh_cpu);
        eprintln!(
            "{name} on {}: specular {:.2e} of the brightest ({} seam texels, the furthest \
             {:.2e}), SH {sh:.2e} of the largest; prefilter CPU {cpu_ms:.1} ms, GPU \
             {gpu_ms:.1} ms",
            jobs.adapter_name(),
            specular.worst,
            specular.seam_texels,
            specular.worst_seam
        );
        assert_eq!(gpu[0], cpu[0], "{name}: mip 0 is the CPU's");
        assert!(sh <= SH_TOLERANCE, "{name}: {sh:e}");
    }
}

fn extract(image: HdrImage, rotation: f32) -> (SkyAsset, SkySource) {
    let asset = SkyAsset {
        rotation,
        exposure: SkyExposure::Lux(100_000.0),
        sun: SunMode::Extract,
        backdrop_size: 64,
        specular_size: 32,
        specular_mips: 4,
        samples: 64,
        ..SkyAsset::default()
    };
    (asset, SkySource::Equirectangular(image))
}

/// The sun extracted on the GPU points within [`SUN_DIRECTION_TOLERANCE_DEGREES`] of the
/// CPU's (and within 0.5 degrees of where it is, Phase 50b's own test), turned or not.
#[test]
fn an_extracted_sun_points_where_the_cpus_does() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    for rotation in [0.0, 30.0] {
        let (asset, source) = extract(equirectangular(2048, 1024, clear_sky), rotation);
        let cpu = sun(&asset, &source).expect("the CPU finds the sun");
        let SkySource::Equirectangular(image) = &source else {
            unreachable!()
        };
        let gpu = ackee_asset::sky::sun_gpu(&mut jobs, &asset, image)
            .unwrap()
            .expect("the GPU finds the sun");
        let apart = gpu.direction.angle_between(cpu.direction).to_degrees();
        let turned = Quat::from_rotation_y(-rotation.to_radians()) * sun_direction();
        eprintln!(
            "turned {rotation}: GPU sun {apart:.4} degrees from the CPU's, {:.3} from the \
             truth; illuminance {} against {}",
            gpu.direction.angle_between(turned).to_degrees(),
            gpu.illuminance,
            cpu.illuminance
        );
        assert!(apart <= SUN_DIRECTION_TOLERANCE_DEGREES, "{apart}");
        assert!(gpu.direction.angle_between(turned).to_degrees() < 0.5);
        assert!((gpu.illuminance - cpu.illuminance).abs() <= cpu.illuminance * 2e-3);
    }
    // And through `run` with `--verify`: the GPU half ran and agreed.
    let (asset, source) = extract(equirectangular(1024, 512, clear_sky), 0.0);
    let (_, ran) = sun_on(&asset, &source, ToolDevice::Gpu, true).unwrap();
    assert!(ran.on_gpu());
}

/// An HDRI streamed in bands of seven rows measures to the same bits as in one band: every
/// sum is per item in texel order and the items are summed in order, and the median is
/// exact.
#[test]
fn a_measure_streamed_in_bands_equals_one_band() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let image = equirectangular(512, 256, clear_sky);
    let one = HdriPasses::new(&image, Quat::IDENTITY, 1.0, Vec3::ONE);
    let banded = HdriPasses::new(&image, Quat::IDENTITY, 1.0, Vec3::ONE).with_band_rows(7);
    let (peak, median) = one.peak_and_median(&mut jobs).unwrap();
    assert_eq!((peak.to_bits(), median.to_bits()), {
        let (p, m) = banded.peak_and_median(&mut jobs).unwrap();
        (p.to_bits(), m.to_bits())
    });
    // The exact median: the CPU's, sorted.
    let mut luminances: Vec<f32> = image
        .rgb
        .iter()
        .map(|c| Vec3::from(*c).dot(Vec3::new(0.2126, 0.7152, 0.0722)))
        .collect();
    luminances.sort_by(f32::total_cmp);
    let cpu_median = luminances[luminances.len() / 2];
    assert!(
        (median - cpu_median).abs() <= cpu_median * 1e-6,
        "{median} against {cpu_median}"
    );
    let level = median * 20.0;
    assert_eq!(
        one.above(&mut jobs, level).unwrap(),
        banded.above(&mut jobs, level).unwrap()
    );
    assert_eq!(
        one.reach(&mut jobs, level, sun_direction())
            .unwrap()
            .to_bits(),
        banded
            .reach(&mut jobs, level, sun_direction())
            .unwrap()
            .to_bits()
    );
    assert_eq!(
        one.upper_hemisphere(&mut jobs, None).unwrap().to_bits(),
        banded.upper_hemisphere(&mut jobs, None).unwrap().to_bits()
    );
}

/// A whole sky cooked on the GPU -- measured, prefiltered, projected and its backdrop
/// block-compressed there -- is held to the CPU's cook: `CookedSky::held_to`.
#[test]
fn a_sky_cooked_on_the_gpu_is_held_to_the_cpus() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let (mut asset, source) = extract(equirectangular(1024, 512, clear_sky), 75.0);
    asset.backdrop_size = 128;
    asset.specular_size = 64;
    asset.specular_mips = 5;
    asset.samples = 128;
    for compress in [false, true] {
        let cpu = cook_with(&asset, &source, compress);
        let gpu = cook_with_gpu(&mut jobs, &asset, &source, compress).unwrap();
        gpu.held_to(&cpu)
            .unwrap_or_else(|e| panic!("compress {compress}: {e}"));
        assert!(cpu.sun.is_some() && gpu.sun.is_some());
    }
    // A plain image (the scene's `skybox: "x.hdr"`) too.
    if let Some(image) = studio() {
        let plain = SkyAsset::image("studio.hdr");
        let source = SkySource::Equirectangular(image);
        let cpu = cook_with(&plain, &source, false);
        let gpu = cook_with_gpu(&mut jobs, &plain, &source, false).unwrap();
        gpu.held_to(&cpu).unwrap();
    }
    // `--verify` through the shared device: the GPU half ran and was held to the CPU's.
    let (_, ran) = cook_with_on(&asset, &source, true, ToolDevice::Gpu, true).unwrap();
    assert!(ran.on_gpu());
}

/// Measuring an 8K × 4K HDRI on both: the sun within tolerance, and how long each took.
#[test]
fn an_8k_hdri_is_measured_on_the_gpu() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let (asset, source) = extract(equirectangular(8192, 4096, clear_sky), 0.0);
    let started = Instant::now();
    let cpu = sun(&asset, &source).unwrap();
    let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let SkySource::Equirectangular(image) = &source else {
        unreachable!()
    };
    ackee_asset::sky::sun_gpu(&mut jobs, &asset, image).unwrap();
    let started = Instant::now();
    let gpu = ackee_asset::sky::sun_gpu(&mut jobs, &asset, image)
        .unwrap()
        .unwrap();
    let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let apart = gpu.direction.angle_between(cpu.direction).to_degrees();
    eprintln!(
        "8192 x 4096 on {}: the sun {apart:.4} degrees apart; measuring (sun and lux) CPU \
         {cpu_ms:.0} ms, GPU {gpu_ms:.0} ms",
        jobs.adapter_name()
    );
    assert!(apart <= SUN_DIRECTION_TOLERANCE_DEGREES);
}

/// A 16K × 8K HDRI (1.6 GB of floats) measured on the GPU in bands, never resident whole:
/// its sun found within 0.5 degrees. The CPU's measure of it needs another 4 GB, so this
/// one only times the GPU: `cargo test -p ackee_asset --test gpu_sky -- --ignored`.
#[test]
#[ignore = "measures a 16K image: 1.6 GB, run by hand"]
fn a_16k_hdri_is_measured_on_the_gpu_in_bands() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let (asset, source) = extract(equirectangular(16384, 8192, clear_sky), 0.0);
    let SkySource::Equirectangular(image) = &source else {
        unreachable!()
    };
    let started = Instant::now();
    let gpu = ackee_asset::sky::sun_gpu(&mut jobs, &asset, image)
        .unwrap()
        .unwrap();
    let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let truth = gpu.direction.angle_between(sun_direction()).to_degrees();
    eprintln!(
        "16384 x 8192 on {}: the sun {truth:.4} degrees from the truth; GPU {gpu_ms:.0} ms",
        jobs.adapter_name()
    );
    assert!(truth < 0.5);
}
