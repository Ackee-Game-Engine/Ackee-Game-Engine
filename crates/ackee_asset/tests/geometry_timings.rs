//! Phase 57g's "measured first": how long the cook's other geometry tasks take on the CPU --
//! meshlet building and virtual geometry's cluster grouping and simplification -- on the
//! samples' largest meshes, so the roadmap can say whether either is worth a GPU path.
//! `cargo test --release -p ackee_asset --test geometry_timings -- --ignored --nocapture`.

use std::time::Instant;

fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
#[ignore = "a measurement, run by hand"]
fn meshlets_and_virtual_geometry_are_timed() {
    for name in [
        "samples/character_assets/models/character.glb",
        "samples/portrait_assets/Ada.glb",
        "samples/import_gallery_assets/models/knot.glb",
    ] {
        let Ok(model) = ackee_asset::load_gltf(root().join(name)) else {
            eprintln!("{name}: not here");
            continue;
        };
        let triangles: usize = model
            .primitives
            .iter()
            .map(|p| p.mesh.indices.len() / 3)
            .sum();
        let started = Instant::now();
        let meshlets: usize = model
            .primitives
            .iter()
            .filter_map(|p| ackee_asset::meshlets::build_from_bind_pose(&p.mesh))
            .map(|m| m.meshlets.len())
            .sum();
        let meshlet_ms = started.elapsed().as_secs_f64() * 1000.0;
        let started = Instant::now();
        let dag = ackee_asset::virtual_geometry::build(&model);
        let dag_ms = started.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "{name}: {triangles} triangles; {meshlets} meshlets in {meshlet_ms:.1} ms; virtual \
             geometry ({}) in {dag_ms:.1} ms",
            match &dag {
                Some(dag) => format!("{} clusters", dag.clusters.len()),
                None => "none".to_owned(),
            }
        );
    }
}

/// Virtual geometry's grouping and simplification on a dense static mesh: a rolling surface
/// of half a million triangles, the size of a scanned rock or statue.
#[test]
#[ignore = "a measurement, run by hand"]
fn virtual_geometry_on_half_a_million_triangles_is_timed() {
    use ackee_geometry::{Mesh, Vertex, dag};
    let n = 500u32;
    let mut vertices = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            let (x, z) = (i as f32 / n as f32, j as f32 / n as f32);
            vertices.push(Vertex {
                position: [x, 0.05 * (x * 30.0).sin() * (z * 23.0).cos(), z],
                normal: [0.0, 1.0, 0.0],
                uv: [x, z],
                tangent: [1.0, 0.0, 0.0, 1.0],
                uv1: [x, z],
            });
        }
    }
    let mut indices = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let a = j * (n + 1) + i;
            indices.extend([a, a + n + 1, a + 1, a + 1, a + n + 1, a + n + 2]);
        }
    }
    let parts = [dag::Part {
        mesh: Mesh { vertices, indices },
        material: 0,
    }];
    let started = Instant::now();
    let built = dag::build(&parts).expect("a DAG");
    eprintln!(
        "{} triangles: virtual geometry ({} clusters, {} groups) in {:.0} ms",
        n * n * 2,
        built.clusters.len(),
        built.groups.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );
}
