//! Displacement baked into the triangles (Phase 86f, ADR 0122): a mesh subdivided until its
//! edges are short enough, every vertex pushed along its normal by a height map, and the result
//! handed to the cluster DAG like any other source mesh.
//!
//! Unreal tessellates and displaces at run time. A cluster DAG makes the baked form cheap to
//! draw instead: the subdivided mesh is millions of triangles, and the traversal draws the few
//! thousand a frame can see the difference of, so a rock seen from across a valley costs what
//! an undisplaced one does and a rock under the camera has real silhouettes and real
//! self-occlusion rather than parallax's illusion of them. What it costs is disk and cook time,
//! which `docs/perf.md` measures beside the frame.
//!
//! # Watertight across seams
//!
//! A mesh shares a vertex between triangles wherever it can, and splits one wherever an
//! attribute must differ: a UV seam, a hard edge. Displacing the two halves of a split vertex by
//! their own UVs' heights along their own normals tears the surface open along every seam. So
//! the height and the direction are taken per *position*, not per vertex: every vertex at one
//! position moves by the mean of their heights along the mean of their normals, and a seam stays
//! closed. Subdivision is split the same way: an edge's midpoint is shared by the two triangles
//! either side of it whenever their corners share positions, whatever their vertex indices.

use std::collections::BTreeMap;

use glam::{Vec2, Vec3};

use crate::{Mesh, Vertex};

/// How a mesh is displaced.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Displacement {
    /// The longest an edge may be once subdivided, in the mesh's units. Halved until every
    /// edge is at most this long, or [`Displacement::max_levels`] is reached.
    pub max_edge: f32,
    /// Times the mesh may be subdivided at most: each time is four times the triangles.
    pub max_levels: u32,
    /// How far a height of one moves a vertex, in the mesh's units. The map's 0.5 is the
    /// surface as modelled; 0 is `scale / 2` inside it and 1 the same outside.
    pub scale: f32,
}

impl Default for Displacement {
    fn default() -> Self {
        Self {
            max_edge: 0.02,
            max_levels: 6,
            scale: 0.05,
        }
    }
}

/// A position's bit pattern, so equal positions are one key and the map is deterministic.
fn key(p: [f32; 3]) -> [u32; 3] {
    p.map(|c| (c + 0.0).to_bits())
}

/// The midpoint of two vertices, every attribute halfway.
fn midpoint(a: &Vertex, b: &Vertex) -> Vertex {
    let mix = |x: &[f32], y: &[f32], out: &mut [f32]| {
        for ((o, p), q) in out.iter_mut().zip(x).zip(y) {
            *o = (p + q) * 0.5;
        }
    };
    let mut v = *a;
    mix(&a.position, &b.position, &mut v.position);
    mix(&a.normal, &b.normal, &mut v.normal);
    mix(&a.uv, &b.uv, &mut v.uv);
    mix(&a.tangent, &b.tangent, &mut v.tangent);
    mix(&a.uv1, &b.uv1, &mut v.uv1);
    // The handedness is a sign, not something to average.
    v.tangent[3] = a.tangent[3];
    v
}

/// One level of midpoint subdivision: every triangle into four. A midpoint is shared by every
/// triangle whose edge has the same two corner *vertices*, so attributes stay continuous where
/// the mesh's were, and the position is the same either side of a seam because a midpoint's
/// position depends only on the two corner positions.
fn subdivide(mesh: &Mesh) -> Mesh {
    let mut out = Mesh {
        vertices: mesh.vertices.clone(),
        indices: Vec::with_capacity(mesh.indices.len() * 4),
    };
    let mut midpoints: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    let mut middle = |out: &mut Mesh, a: u32, b: u32| -> u32 {
        let edge = (a.min(b), a.max(b));
        *midpoints.entry(edge).or_insert_with(|| {
            let v = midpoint(
                &mesh.vertices[edge.0 as usize],
                &mesh.vertices[edge.1 as usize],
            );
            out.vertices.push(v);
            out.vertices.len() as u32 - 1
        })
    };
    for [a, b, c] in mesh.triangles() {
        let ab = middle(&mut out, a, b);
        let bc = middle(&mut out, b, c);
        let ca = middle(&mut out, c, a);
        out.indices
            .extend_from_slice(&[a, ab, ca, ab, b, bc, ca, bc, c, ab, bc, ca]);
    }
    out
}

/// The longest edge of a mesh.
fn longest_edge(mesh: &Mesh) -> f32 {
    mesh.triangles()
        .flat_map(|[a, b, c]| [(a, b), (b, c), (c, a)])
        .map(|(a, b)| {
            Vec3::from(mesh.vertices[a as usize].position)
                .distance(Vec3::from(mesh.vertices[b as usize].position))
        })
        .fold(0.0, f32::max)
}

/// Subdivides `mesh` until its edges are short enough and pushes every vertex along its normal
/// by `height` (0 to 1, sampled at a UV of the first set), keeping the surface closed across
/// seams. Normals are recomputed from the displaced surface, and tangents made perpendicular
/// to them again.
pub fn displace(mesh: &Mesh, settings: &Displacement, height: impl Fn(Vec2) -> f32) -> Mesh {
    let mut out = mesh.clone();
    let max_edge = settings.max_edge.max(1e-6);
    for _ in 0..settings.max_levels {
        if longest_edge(&out) <= max_edge {
            break;
        }
        out = subdivide(&out);
    }

    // The height and the direction per position: the mean over every vertex at it.
    let mut at: BTreeMap<[u32; 3], (f32, Vec3, u32)> = BTreeMap::new();
    for v in &out.vertices {
        let entry = at.entry(key(v.position)).or_insert((0.0, Vec3::ZERO, 0));
        entry.0 += height(Vec2::from(v.uv)).clamp(0.0, 1.0);
        entry.1 += Vec3::from(v.normal);
        entry.2 += 1;
    }
    for v in &mut out.vertices {
        let (sum, normal, count) = at[&key(v.position)];
        let offset = (sum / count as f32 - 0.5) * settings.scale;
        let direction = normal.normalize_or_zero();
        v.position = (Vec3::from(v.position) + direction * offset).to_array();
    }

    // The displaced surface's own normals, area-weighted, per position so seams shade alike.
    let mut normals: BTreeMap<[u32; 3], Vec3> = BTreeMap::new();
    for [a, b, c] in out.triangles() {
        let p = [a, b, c].map(|i| Vec3::from(out.vertices[i as usize].position));
        let face = (p[1] - p[0]).cross(p[2] - p[0]);
        for i in [a, b, c] {
            *normals
                .entry(key(out.vertices[i as usize].position))
                .or_insert(Vec3::ZERO) += face;
        }
    }
    for v in &mut out.vertices {
        let original = Vec3::from(v.normal);
        let n = normals[&key(v.position)].normalize_or(original);
        v.normal = n.to_array();
        let t = Vec3::new(v.tangent[0], v.tangent[1], v.tangent[2]);
        let t = (t - n * n.dot(t)).normalize_or(t);
        v.tangent = [t.x, t.y, t.z, v.tangent[3]];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cube of 24 vertices: split at every edge, as a cube with hard edges and its own UVs
    /// per face is, which is the seam case at its worst.
    fn cube() -> Mesh {
        let mut mesh = Mesh::default();
        let faces = [
            (Vec3::X, Vec3::Y),
            (Vec3::NEG_X, Vec3::Y),
            (Vec3::Y, Vec3::Z),
            (Vec3::NEG_Y, Vec3::Z),
            (Vec3::Z, Vec3::Y),
            (Vec3::NEG_Z, Vec3::Y),
        ];
        for (normal, up) in faces {
            let right = up.cross(normal);
            let base = mesh.vertices.len() as u32;
            for (u, v) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
                let p = normal * 0.5 + right * (u - 0.5) + up * (v - 0.5);
                mesh.vertices.push(Vertex {
                    position: p.to_array(),
                    normal: normal.to_array(),
                    uv: [u, v],
                    tangent: [right.x, right.y, right.z, 1.0],
                    uv1: [0.0, 0.0],
                });
            }
            mesh.indices
                .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        mesh
    }

    /// Edges by position, with how many triangles use each: a closed surface uses every edge
    /// exactly twice.
    fn edges_by_position(mesh: &Mesh) -> BTreeMap<([u32; 3], [u32; 3]), u32> {
        let mut edges = BTreeMap::new();
        for [a, b, c] in mesh.triangles() {
            for (x, y) in [(a, b), (b, c), (c, a)] {
                let (p, q) = (
                    key(mesh.vertices[x as usize].position),
                    key(mesh.vertices[y as usize].position),
                );
                *edges.entry((p.min(q), p.max(q))).or_insert(0) += 1;
            }
        }
        edges
    }

    #[test]
    fn edges_end_up_short_enough_and_the_count_is_four_times_a_level() {
        let settings = Displacement {
            max_edge: 0.2,
            max_levels: 8,
            scale: 0.0,
        };
        let out = displace(&cube(), &settings, |_| 0.5);
        assert!(longest_edge(&out) <= 0.2, "{}", longest_edge(&out));
        // The diagonal of a face is the longest edge, 1.41: three halvings bring it to 0.18.
        assert_eq!(out.triangle_count(), 12 * 4usize.pow(3));
        // A height of one half is the surface as modelled.
        for v in &out.vertices {
            assert!(
                Vec3::from(v.position).abs().max_element() <= 0.5 + 1e-6,
                "{:?}",
                v.position
            );
        }
    }

    /// Every edge of the displaced cube, by position, is used by exactly two triangles: the
    /// faces' split vertices moved together, so no seam opened.
    #[test]
    fn a_displaced_surface_stays_closed_across_its_seams() {
        let settings = Displacement {
            max_edge: 0.15,
            max_levels: 8,
            scale: 0.2,
        };
        // A height that differs on the two sides of every seam: the UVs there are different.
        let out = displace(&cube(), &settings, |uv| (uv.x * 7.3 + uv.y * 3.1).fract());
        let edges = edges_by_position(&out);
        let open: Vec<_> = edges.iter().filter(|(_, n)| **n != 2).collect();
        assert!(
            open.is_empty(),
            "{} edges are not shared by two triangles",
            open.len()
        );
    }

    #[test]
    fn displacement_moves_along_the_normal_by_the_scale() {
        let settings = Displacement {
            max_edge: 10.0,
            max_levels: 0,
            scale: 0.3,
        };
        // A single quad facing +Z, its own mesh, no seams.
        let mut quad = Mesh::default();
        for (u, v) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
            quad.vertices.push(Vertex {
                position: [u, v, 0.0],
                normal: [0.0, 0.0, 1.0],
                uv: [u, v],
                tangent: [1.0, 0.0, 0.0, 1.0],
                uv1: [0.0, 0.0],
            });
        }
        quad.indices = vec![0, 1, 2, 0, 2, 3];
        let up = displace(&quad, &settings, |_| 1.0);
        let down = displace(&quad, &settings, |_| 0.0);
        for (a, b) in up.vertices.iter().zip(&down.vertices) {
            assert!((a.position[2] - 0.15).abs() < 1e-6);
            assert!((b.position[2] + 0.15).abs() < 1e-6);
            assert!((Vec3::from(a.normal) - Vec3::Z).length() < 1e-5);
        }
    }

    #[test]
    fn the_same_mesh_displaces_to_the_same_bits() {
        let settings = Displacement::default();
        let height = |uv: Vec2| (uv.x * 13.0).sin() * 0.5 + 0.5;
        let a = displace(&cube(), &settings, height);
        let b = displace(&cube(), &settings, height);
        assert_eq!(a.indices, b.indices);
        assert!(a.vertices == b.vertices);
    }
}
