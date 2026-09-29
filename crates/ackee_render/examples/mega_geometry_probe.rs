//! RTX Mega Geometry on this machine, for ADR 0063 and `docs/perf.md`.
//!
//! Creates the renderer's device the way the windowed player would with RTX Mega Geometry asked
//! for ([`mega_geometry::allow_mega_geometry`]), and prints what the driver offers of
//! `VK_NV_cluster_acceleration_structure` and `VK_NV_partitioned_acceleration_structure`, their
//! limits, and whether the device came up with them.
//!
//! `--bench` then builds the prototype's scene — a bumpy sphere clustered by Phase 18's DAG
//! builder — and traces the same rays against:
//!
//! - a cluster BLAS of the level-0 (full-resolution) clusters, under a TLAS and under a
//!   partitioned TLAS;
//! - the level-0 clusters of one page alone, which is what streaming a page in costs;
//! - a cluster BLAS of the proxy's cut, which is what a cluster BLAS of a coarser resident cut
//!   costs;
//! - a triangle BLAS of the full mesh, which is what the ray scene would build to reach full
//!   detail today;
//! - a triangle BLAS of the proxy, which is what the ray scene builds for a virtual mesh today.
//!
//! GPU times are from timestamps around each step, each measured on its second run.
//!
//! ```text
//! cargo run -p ackee_render --example mega_geometry_probe -- [--bench] [--rings 512]
//!     [--grid 1024] [--rim 65536] [--amplitude 0.004] [--frequency 40]
//! ```

use std::time::Instant;

use ackee_geometry::{PROXY_ERROR, Part};
use ackee_render::Renderer;
use ackee_render::mega_geometry::{self, Report, TopLevel};

struct Options {
    bench: bool,
    rings: usize,
    grid: u32,
    rim: u32,
    amplitude: f32,
    frequency: f32,
}

fn options() -> Options {
    let mut options = Options {
        bench: false,
        rings: 512,
        grid: 1024,
        rim: 65_536,
        amplitude: 0.004,
        frequency: 40.0,
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        let value = || args.get(i + 1).cloned().unwrap_or_default();
        match args[i].as_str() {
            "--bench" => options.bench = true,
            "--rings" => {
                options.rings = value().parse().expect("--rings N");
                i += 1;
            }
            "--grid" => {
                options.grid = value().parse().expect("--grid N");
                i += 1;
            }
            "--rim" => {
                options.rim = value().parse().expect("--rim N");
                i += 1;
            }
            "--amplitude" => {
                options.amplitude = value().parse().expect("--amplitude METRES");
                i += 1;
            }
            "--frequency" => {
                options.frequency = value().parse().expect("--frequency N");
                i += 1;
            }
            other => panic!("unknown argument {other}"),
        }
        i += 1;
    }
    options
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn row(report: &Report, rays: usize) {
    println!(
        "{:<58} {:>9} {:>7} {:>8.3} {:>8.3} {:>8.3} {:>8.3} {:>9.2} {:>9.2} {:>8.2} {:>8.2}",
        report.path,
        report.triangles,
        report.clusters,
        report.clas_build_ms,
        report.blas_build_ms,
        report.top_build_ms,
        report.trace_ms,
        mib(report.bottom_bytes()),
        mib(report.clas_reserved_bytes + report.blas_bytes),
        mib(report.scratch_bytes),
        if report.hits.is_empty() {
            0.0
        } else {
            rays as f64 / (report.trace_ms.max(1e-6) * 1e3)
        },
    );
}

/// How far `b`'s answers are from `a`'s: rays one hits and the other misses, and the largest
/// and mean difference in distance where both hit.
fn compare(a: &[mega_geometry::Hit], b: &[mega_geometry::Hit]) -> (usize, f32, f32) {
    let mut disagree = 0;
    let (mut worst, mut sum, mut both) = (0.0f32, 0.0f64, 0usize);
    for (a, b) in a.iter().zip(b) {
        match (a.is_hit(), b.is_hit()) {
            (true, true) => {
                let d = (a.t - b.t).abs();
                worst = worst.max(d);
                sum += f64::from(d);
                both += 1;
            }
            (false, false) => {}
            _ => disagree += 1,
        }
    }
    (disagree, worst, (sum / both.max(1) as f64) as f32)
}

fn main() {
    let options = options();
    mega_geometry::allow_mega_geometry(true);
    let renderer = pollster::block_on(Renderer::headless(64, 64)).expect("a renderer");
    let adapter = renderer.adapter();
    let info = adapter.get_info();
    let support = mega_geometry::probe(adapter);
    let enabled = mega_geometry::enabled(renderer.device());
    println!("adapter        {} ({:?})", info.name, info.backend);
    println!("driver         {} {}", info.driver, info.driver_info);
    println!("vulkan api     {}", support.api_version);
    println!(
        "clusters       extension {:?}, feature {}, enabled on the device {}",
        support.cluster_extension, support.cluster_feature, enabled.clusters
    );
    println!("               {:?}", support.cluster);
    println!(
        "partitioned    extension {:?}, feature {}, enabled on the device {}, max partitions {}",
        support.partitioned_extension,
        support.partitioned_feature,
        enabled.partitioned,
        support.max_partition_count
    );
    if let Some(reason) = &support.reason {
        println!("reason         {reason}");
    }
    if !options.bench {
        return;
    }
    if !enabled.clusters {
        println!("no cluster acceleration structures on this device; nothing to bench");
        return;
    }

    let segments = options.rings * 2;
    let mesh = mega_geometry::bumpy_sphere(
        options.rings,
        segments,
        options.amplitude,
        options.frequency,
    );
    let started = Instant::now();
    let dag = ackee_geometry::build(&[Part {
        mesh: mesh.clone(),
        material: 0,
    }])
    .expect("a DAG");
    println!(
        "\nmesh           {} triangles, DAG {} clusters over {} levels in {} pages, built in {:.1} s",
        mesh.triangle_count(),
        dag.clusters.len(),
        dag.levels,
        dag.pages.len(),
        started.elapsed().as_secs_f64()
    );
    let level_zero: Vec<u32> = (0..dag.clusters.len() as u32)
        .filter(|&i| dag.clusters[i as usize].level == 0)
        .collect();
    let proxy_cut = dag.cut(PROXY_ERROR);
    let proxy = dag.cut_mesh(PROXY_ERROR);
    println!(
        "proxy          {} triangles in {} clusters (cut at {} m)",
        proxy.triangle_count(),
        proxy_cut.len(),
        PROXY_ERROR
    );
    let rays = mega_geometry::test_rays(options.grid, options.rim, options.amplitude);
    println!("rays           {}", rays.len());

    let (device, queue) = (renderer.device(), renderer.queue());
    let mut reports = Vec::new();
    let run = |label: &str, result: Result<Report, String>| match result {
        Ok(mut report) => {
            report.path = format!("{label}: {}", report.path);
            Some(report)
        }
        Err(error) => {
            println!("{label}: failed: {error}");
            None
        }
    };
    reports.extend(run(
        "full",
        mega_geometry::trace_clusters(device, queue, &dag, &level_zero, &rays, TopLevel::Tlas),
    ));
    if enabled.partitioned {
        reports.extend(run(
            "full",
            mega_geometry::trace_clusters(
                device,
                queue,
                &dag,
                &level_zero,
                &rays,
                TopLevel::Partitioned,
            ),
        ));
    }
    // What streaming one page in costs: its clusters' CLAS alone (no rays traced), which with
    // the BLAS row above is a page's whole rebuild.
    let page = dag.clusters[level_zero[level_zero.len() / 2] as usize].page;
    let one_page: Vec<u32> = level_zero
        .iter()
        .copied()
        .filter(|&i| dag.clusters[i as usize].page == page)
        .collect();
    reports.extend(run(
        "one page",
        mega_geometry::trace_clusters(device, queue, &dag, &one_page, &[], TopLevel::Tlas),
    ));
    reports.extend(run(
        "proxy cut",
        mega_geometry::trace_clusters(device, queue, &dag, &proxy_cut, &rays, TopLevel::Tlas),
    ));
    reports.extend(run(
        "full",
        mega_geometry::trace_triangles(device, queue, &mesh, &rays, TopLevel::Tlas),
    ));
    reports.extend(run(
        "proxy",
        mega_geometry::trace_triangles(device, queue, &proxy, &rays, TopLevel::Tlas),
    ));

    println!(
        "\n{:<58} {:>9} {:>7} {:>8} {:>8} {:>8} {:>8} {:>9} {:>9} {:>8} {:>8}",
        "path",
        "tris",
        "CLAS",
        "CLAS ms",
        "BLAS ms",
        "top ms",
        "trace ms",
        "AS MiB",
        "resv MiB",
        "scr MiB",
        "Mrays/s"
    );
    for report in &reports {
        row(report, rays.len());
    }

    // Everyone against the full triangle BLAS, which is ground truth on the GPU.
    if let Some(truth) = reports
        .iter()
        .find(|r| r.path.starts_with("full: triangle"))
    {
        println!(
            "\nagainst the full-resolution triangle BLAS (rays that disagree on hit/miss, worst and mean |Δt| in mm):"
        );
        for report in reports.iter().filter(|r| !r.hits.is_empty()) {
            let (disagree, worst, mean) = compare(&truth.hits, &report.hits);
            println!(
                "  {:<58} {:>7} {:>10.4} {:>10.5}",
                report.path,
                disagree,
                worst * 1000.0,
                mean * 1000.0
            );
        }
    }
}
