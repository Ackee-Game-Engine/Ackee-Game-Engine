//! How long a cluster DAG takes to build, for sizing a scene's assets.
//!
//! cargo run --release -p ackee_geometry --example time_build -- [triangles]

use ackee_geometry::{Mesh, Part, Vertex};

fn main() {
    let wanted: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(200_000);
    let n = ((wanted / 2) as f64).sqrt() as usize;
    let mut mesh = Mesh::default();
    for z in 0..=n {
        for x in 0..=n {
            let (u, v) = (x as f32 / n as f32, z as f32 / n as f32);
            mesh.vertices.push(Vertex {
                position: [u * 10.0, (u * 12.0).sin() * (v * 9.0).cos(), v * 10.0],
                normal: [0.0, 1.0, 0.0],
                uv: [u, v],
                tangent: [1.0, 0.0, 0.0, 1.0],
                uv1: [u, v],
            });
        }
    }
    let row = (n + 1) as u32;
    for z in 0..n as u32 {
        for x in 0..n as u32 {
            let a = z * row + x;
            mesh.indices
                .extend_from_slice(&[a, a + row, a + row + 1, a, a + row + 1, a + 1]);
        }
    }
    let triangles = mesh.triangle_count();
    let started = std::time::Instant::now();
    let dag = ackee_geometry::build(&[Part { mesh, material: 0 }]).expect("a DAG");
    println!(
        "{triangles} triangles -> {} clusters over {} levels in {} pages, {:.1}s",
        dag.clusters.len(),
        dag.levels,
        dag.pages.len(),
        started.elapsed().as_secs_f32()
    );
}
