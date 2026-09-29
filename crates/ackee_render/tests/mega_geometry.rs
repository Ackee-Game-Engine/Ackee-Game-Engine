//! RTX Mega Geometry's prototype (ADR 0063): that a cluster BLAS built straight from virtual
//! geometry's pages hits the full-resolution surface, and that the proxy the ray scene traces
//! today does not.
//!
//! The comparison is against [`mega_geometry::reference_trace`], a CPU ray cast in `f64` over the
//! same level-0 clusters. The acceleration structures are the driver's, so the test holds them
//! to a tolerance, never to bytes.
//!
//! Skips (passes with a message) when there is no GPU adapter, or when the device has no
//! `VK_NV_cluster_acceleration_structure` (anything but a recent NVIDIA driver on Vulkan),
//! unless `ACKEE_REQUIRE_MEGA_GEOMETRY=1` is set.

use ackee_geometry::{PROXY_ERROR, Part};
use ackee_render::mega_geometry::{self, Hit, TopLevel};
use ackee_render::{RenderError, Renderer};

const AMPLITUDE: f32 = 0.004;
const FREQUENCY: f32 = 40.0;

fn required() -> bool {
    std::env::var_os("ACKEE_REQUIRE_MEGA_GEOMETRY").is_some()
}

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(32, 32)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// Whether two hits are the same answer: both misses, or both hits within `tolerance` metres.
fn same(a: &Hit, b: &Hit, tolerance: f32) -> bool {
    match (a.is_hit(), b.is_hit()) {
        (true, true) => (a.t - b.t).abs() <= tolerance,
        (false, false) => true,
        _ => false,
    }
}

#[test]
fn cluster_blas_hits_the_full_resolution_surface() {
    // A renderer that did not ask is made exactly as before, with neither extension.
    if std::env::var_os("ACKEE_MEGA_GEOMETRY").is_none() {
        let Some(plain) = headless_renderer() else {
            return;
        };
        assert_eq!(
            mega_geometry::enabled(plain.device()),
            mega_geometry::Enabled::default(),
            "a renderer that did not ask for RTX Mega Geometry has its extensions"
        );
    }

    mega_geometry::allow_mega_geometry(true);
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let enabled = mega_geometry::enabled(renderer.device());
    if !enabled.clusters {
        let support = mega_geometry::probe(renderer.adapter());
        assert!(
            !required(),
            "ACKEE_REQUIRE_MEGA_GEOMETRY is set and the device has no cluster acceleration \
             structures: {support:?}"
        );
        eprintln!(
            "skipping: no cluster acceleration structures on this device ({})",
            support.reason.as_deref().unwrap_or("not enabled")
        );
        return;
    }

    let mesh = mega_geometry::bumpy_sphere(96, 192, AMPLITUDE, FREQUENCY);
    let dag = ackee_geometry::build(&[Part {
        mesh: mesh.clone(),
        material: 0,
    }])
    .expect("a DAG");
    let level_zero: Vec<u32> = (0..dag.clusters.len() as u32)
        .filter(|&i| dag.clusters[i as usize].level == 0)
        .collect();
    let rays = mega_geometry::test_rays(64, 4096, AMPLITUDE);
    let cpu = mega_geometry::reference_trace(&dag, &level_zero, &rays);
    assert!(
        cpu.iter().filter(|h| h.is_hit()).count() > rays.len() / 2,
        "the test rays mostly miss the sphere"
    );

    let (device, queue) = (renderer.device(), renderer.queue());
    let clusters =
        mega_geometry::trace_clusters(device, queue, &dag, &level_zero, &rays, TopLevel::Tlas)
            .expect("the cluster BLAS traces");
    assert_eq!(clusters.clusters as usize, level_zero.len());
    assert_eq!(clusters.triangles as usize, mesh.triangle_count());
    assert!(clusters.clas_bytes > 0 && clusters.blas_bytes > 0);

    // Every ray gets the CPU's answer on the full-resolution clusters: the same hit or miss,
    // at the same distance, on the same triangle of the same cluster. A ray through an edge
    // shared by two triangles may name either, so identity is held to 99%.
    let mismatched: Vec<usize> = (0..rays.len())
        .filter(|&i| !same(&cpu[i], &clusters.hits[i], 1e-4))
        .collect();
    assert!(
        mismatched.len() * 1000 <= rays.len(),
        "{} of {} rays disagree with the CPU (first: ray {:?}, cpu {:?}, gpu {:?})",
        mismatched.len(),
        rays.len(),
        mismatched.first().map(|&i| rays[i]),
        mismatched.first().map(|&i| cpu[i]),
        mismatched.first().map(|&i| clusters.hits[i]),
    );
    let both: Vec<usize> = (0..rays.len())
        .filter(|&i| cpu[i].is_hit() && clusters.hits[i].is_hit())
        .collect();
    let identical = both
        .iter()
        .filter(|&&i| {
            cpu[i].geometry == clusters.hits[i].geometry
                && cpu[i].primitive == clusters.hits[i].primitive
        })
        .count();
    assert!(
        identical * 100 >= both.len() * 99,
        "only {identical} of {} hits name the CPU's cluster and triangle",
        both.len()
    );

    // The partitioned TLAS over the same BLAS answers exactly as the TLAS does.
    if enabled.partitioned {
        let partitioned = mega_geometry::trace_clusters(
            device,
            queue,
            &dag,
            &level_zero,
            &rays,
            TopLevel::Partitioned,
        )
        .expect("the partitioned TLAS traces");
        assert_eq!(partitioned.hits, clusters.hits);
    }

    // The proxy the ray scene builds for a virtual mesh today is a centimetre away from the
    // surface, which is more than these bumps: rays skimming the silhouette hit a bump the
    // proxy does not have, or pass a bump the proxy has filled in. The cluster BLAS answers
    // those as the full-resolution surface does.
    let proxy = dag.cut_mesh(PROXY_ERROR);
    assert!(proxy.triangle_count() < mesh.triangle_count() / 4);
    let today = mega_geometry::trace_triangles(device, queue, &proxy, &rays, TopLevel::Tlas)
        .expect("the proxy traces");
    let only_full_resolution: Vec<usize> = (0..rays.len())
        .filter(|&i| cpu[i].is_hit() != today.hits[i].is_hit())
        .collect();
    assert!(
        !only_full_resolution.is_empty(),
        "no ray tells the proxy from the full-resolution surface; the test mesh is too smooth"
    );
    let recovered = only_full_resolution
        .iter()
        .filter(|&&i| same(&cpu[i], &clusters.hits[i], 1e-4))
        .count();
    assert!(
        recovered * 100 >= only_full_resolution.len() * 99,
        "the cluster BLAS answers only {recovered} of the {} rays the proxy gets wrong",
        only_full_resolution.len()
    );
    eprintln!(
        "{} rays: {} off the CPU by more than 0.1 mm, {identical} of {} hits on the CPU's \
         triangle; cluster BLAS {} CLAS, {:.3} + {:.3} ms, {} KiB; proxy wrong on {} rays, the \
         clusters right on {recovered}",
        rays.len(),
        mismatched.len(),
        both.len(),
        clusters.clusters,
        clusters.clas_build_ms,
        clusters.blas_build_ms,
        clusters.bottom_bytes() / 1024,
        only_full_resolution.len(),
    );
}
