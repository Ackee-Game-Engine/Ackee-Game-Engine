//! Times a scene's light probe bake on the CPU and on the GPU, for `docs/perf.md`.
//!
//! ```text
//! cargo run --release -p ackee_bake --example gpu_bake_bench -- samples/lights_assets/level.ron
//!     [--samples 2048] [--bounces 4] [--runs 3] [--no-cpu]
//! ```
//!
//! Every volume of the scene is baked as `ackee bake` bakes it (a keyframed volume once per
//! hour), at its own samples and bounces unless they are given. The scene is loaded once and
//! the GPU device opened once, outside the times; the GPU is timed `--runs` times (the best is
//! reported, and every run must be the same bytes), the CPU once. Nothing is written.

use std::path::PathBuf;
use std::time::Instant;

use ackee_asset::probes::ProbeVolumeData;
use ackee_bake::SkyTime;
use ackee_bake::gpu::{GpuBaker, GpuTimings};
use ackee_bake::scene::{BakeScene, VolumeRequest, gather, gather_at};
use ackee_bake::tracer::{BakeSettings, bake_volume};
use ackee_scene::format::SceneFile;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let mut path = None;
    let (mut samples, mut bounces, mut runs, mut cpu) = (None, None, 3u32, true);
    while let Some(arg) = args.next() {
        let mut number = |name: &str| -> Result<u32, String> {
            args.next()
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| format!("{name} needs a number"))
        };
        match arg.as_str() {
            "--samples" => samples = Some(number("--samples")?),
            "--bounces" => bounces = Some(number("--bounces")?),
            "--runs" => runs = number("--runs")?.max(1),
            "--no-cpu" => cpu = false,
            _ => path = Some(PathBuf::from(arg)),
        }
    }
    let path = path.ok_or("usage: gpu_bake_bench <scene.ron> [--samples N] [--bounces N]")?;
    let root = path
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .to_owned();
    let file = SceneFile::load(&path)
        .and_then(|scene| scene.resolve_prefabs(&root))
        .map_err(|e| e.to_string())?;

    // The bakes `Baker::bake_scene` would make: each still volume once, each keyframed one
    // once per hour with the sun where the hour puts it.
    let (still, volumes) = gather(&file, &root)?;
    let mut jobs: Vec<(String, BakeScene, VolumeRequest)> = Vec::new();
    for volume in &volumes {
        let name = volume.name.clone().unwrap_or_else(|| "light probes".into());
        if volume.desc.times.is_empty() {
            jobs.push((name.clone(), still.clone(), volume.clone()));
        }
        for hour in volume.desc.keyframe_hours() {
            let (lit, _) = gather_at(&file, &root, Some(SkyTime::from_scene(&file, hour)))?;
            jobs.push((
                format!("{name} at {}", ackee_bake::format_hour(hour)),
                lit,
                volume.clone(),
            ));
        }
    }

    let opened = Instant::now();
    let mut gpu = GpuBaker::new()?;
    println!(
        "{}: opened in {:.0} ms",
        gpu.adapter_name(),
        opened.elapsed().as_secs_f64() * 1000.0
    );
    let (mut cpu_total, mut gpu_total, mut probes) = (0.0f64, 0.0f64, 0usize);
    for (name, scene, volume) in &jobs {
        let counts = ProbeVolumeData::counts_for(volume.desc.size, volume.desc.spacing);
        let settings = BakeSettings {
            samples: samples.unwrap_or(volume.desc.samples).max(1),
            bounces: bounces.unwrap_or(volume.desc.bounces),
            ..Default::default()
        };
        let count = ProbeVolumeData::probe_count(counts);
        probes += count;
        let cpu_ms = cpu.then(|| {
            let started = Instant::now();
            let _ = bake_volume(scene, volume.min(), volume.max(), counts, settings);
            started.elapsed().as_secs_f64() * 1000.0
        });
        let mut best: Option<(f64, GpuTimings)> = None;
        let mut first: Option<ProbeVolumeData> = None;
        for run in 0..runs {
            // A fresh device each run (opened outside the time), so that every run tabulates
            // its atmosphere as a bake does rather than finding the last run's table.
            if run > 0 {
                gpu = GpuBaker::new()?;
            }
            let started = Instant::now();
            let (data, timings) =
                gpu.bake_volume_timed(scene, volume.min(), volume.max(), counts, settings)?;
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            match &first {
                Some(first) if *first != data => {
                    return Err(format!("{name}: run {run} differs from the first"));
                }
                Some(_) => {}
                None => first = Some(data),
            }
            if best.as_ref().is_none_or(|(b, _)| ms < *b) {
                best = Some((ms, timings));
            }
        }
        let (gpu_ms, t) = best.expect("at least one run");
        cpu_total += cpu_ms.unwrap_or(0.0);
        gpu_total += gpu_ms;
        println!(
            "{name}: {count} probes, {} samples, {} bounces ({} triangles, {} lights) | CPU {} \
             | GPU {gpu_ms:.0} ms ({:.0} probes/s): sky table {:.0}, lengths {:.0}, chain \
             {:.1}, paths {:.0}, sums {:.1} ms in {} dispatches (slowest {:.1} ms)",
            settings.samples,
            settings.bounces,
            scene.bvh.triangles().len(),
            scene.directional.len() + scene.local.len(),
            cpu_ms.map_or("-".to_owned(), |ms| format!(
                "{ms:.0} ms ({:.0} probes/s)",
                count as f64 / ms * 1000.0
            )),
            count as f64 / gpu_ms * 1000.0,
            t.sky_ms,
            t.lengths_ms,
            t.chain_ms,
            t.shade_ms,
            t.reduce_ms,
            t.dispatches,
            t.slowest_ms,
        );
    }
    println!(
        "all: {probes} probes | CPU {cpu_total:.0} ms | GPU {gpu_total:.0} ms ({:.1}x)",
        if gpu_total > 0.0 && cpu {
            cpu_total / gpu_total
        } else {
            0.0
        }
    );
    Ok(())
}
