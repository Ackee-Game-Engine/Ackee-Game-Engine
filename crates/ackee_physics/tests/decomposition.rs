//! Convex decomposition for collision (Phase 75f): a concave mesh becomes a few hulls that
//! together fill about what it does, a convex one stays one hull, and the same mesh gives the
//! same hulls every time.

use ackee_core::math::Vec3;
use ackee_physics::{DecompositionSettings, convex_decomposition};

/// The triangles of an axis-aligned box from `min` to `max`, outward.
fn cuboid(min: Vec3, max: Vec3, vertices: &mut Vec<Vec3>, indices: &mut Vec<[u32; 3]>) {
    let base = vertices.len() as u32;
    for i in 0..8 {
        vertices.push(Vec3::new(
            if i & 1 == 0 { min.x } else { max.x },
            if i & 2 == 0 { min.y } else { max.y },
            if i & 4 == 0 { min.z } else { max.z },
        ));
    }
    for face in [
        [0, 2, 3, 1],
        [4, 5, 7, 6],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 4, 6, 2],
        [1, 3, 7, 5],
    ] {
        indices.push([base + face[0], base + face[1], base + face[2]]);
        indices.push([base + face[0], base + face[2], base + face[3]]);
    }
}

/// An L: a 2 × 1 × 1 slab with a 1 × 1 × 1 block standing on one end, as one closed surface
/// made of its two boxes.
fn l_shape() -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    cuboid(
        Vec3::ZERO,
        Vec3::new(2.0, 1.0, 1.0),
        &mut vertices,
        &mut indices,
    );
    cuboid(
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(1.0, 2.0, 1.0),
        &mut vertices,
        &mut indices,
    );
    (vertices, indices)
}

/// A hull's volume, from its triangles.
fn volume(points: &[Vec3], triangles: &[[u32; 3]]) -> f32 {
    triangles
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| points[i as usize]);
            a.dot(b.cross(c)) / 6.0
        })
        .sum::<f32>()
        .abs()
}

#[test]
fn a_concave_mesh_becomes_hulls_that_fill_it() {
    let (vertices, indices) = l_shape();
    let hulls = convex_decomposition(&vertices, &indices, &DecompositionSettings::default());
    assert!(
        hulls.len() >= 2,
        "an L is not convex: {} hulls",
        hulls.len()
    );
    let total: f32 = hulls.iter().map(|(p, t)| volume(p, t)).sum();
    // The L holds 3 cubic metres; its single hull would hold 3.5.
    assert!((total - 3.0).abs() < 0.35, "the hulls hold {total}");
    for (points, _) in &hulls {
        for p in points {
            assert!(p.cmpge(Vec3::splat(-0.05)).all() && p.cmple(Vec3::splat(2.05)).all());
            assert!(
                !(p.x > 1.05 && p.y > 1.05),
                "nothing in the L's missing corner: {p}"
            );
        }
    }
}

#[test]
fn a_convex_mesh_stays_one_hull() {
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    cuboid(
        Vec3::ZERO,
        Vec3::new(1.0, 2.0, 3.0),
        &mut vertices,
        &mut indices,
    );
    let hulls = convex_decomposition(&vertices, &indices, &DecompositionSettings::default());
    assert_eq!(hulls.len(), 1);
    // The hull is of the voxels, which reach up to a voxel past the faces: a little over 6.
    let held = volume(&hulls[0].0, &hulls[0].1);
    assert!((6.0..6.6).contains(&held), "{held}");
}

#[test]
fn the_same_mesh_gives_the_same_hulls() {
    let (vertices, indices) = l_shape();
    let settings = DecompositionSettings {
        max_hulls: 4,
        ..Default::default()
    };
    let first = convex_decomposition(&vertices, &indices, &settings);
    for _ in 0..3 {
        let again = convex_decomposition(&vertices, &indices, &settings);
        assert_eq!(first.len(), again.len());
        for ((a, at), (b, bt)) in first.iter().zip(&again) {
            assert_eq!(at, bt);
            let bits = |p: &[Vec3]| {
                p.iter()
                    .flat_map(|v| v.to_array().map(f32::to_bits))
                    .collect::<Vec<_>>()
            };
            assert_eq!(bits(a), bits(b), "point for point");
        }
    }
    assert!(convex_decomposition(&vertices[..3], &indices[..1], &settings).is_empty());
}
