//! Building surfaces out of grids of rings, and the small shaping functions the figure is
//! drawn with.
//!
//! Every surface of the base human is a grid: `rings[i][j]` is ring `i`, side `j`, and the
//! sides wrap. A ring may collapse to a point, which is what makes a dome or a pole. Each
//! surface lands in its own rectangle of the texture atlas, so `u` runs around the rings and
//! `v` along them, and the seam column is duplicated so that `u` can reach 1.
//!
//! Adapted from `crates/ackee_engine/examples/make_character_assets/mesh.rs`, this
//! repository's own code, with the parts the creator needs added: welding by position so that
//! a seam stays watertight through a morph, and a vertex-to-surface table so that a slider
//! knows what it is displacing.

use std::collections::BTreeMap;

use ackee_asset::MeshData;
use glam::Vec3;

/// A rectangle of the texture atlas, in UV space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chart {
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
}

impl Chart {
    pub const fn new(u0: f32, v0: f32, u1: f32, v1: f32) -> Self {
        Self { u0, v0, u1, v1 }
    }

    /// The chart's UV for a point `s` around the rings and `t` along them (both 0 to 1).
    pub fn uv(&self, s: f32, t: f32) -> [f32; 2] {
        [
            self.u0 + (self.u1 - self.u0) * s,
            self.v0 + (self.v1 - self.v0) * t,
        ]
    }

    /// Whether a texel's UV falls inside the chart.
    pub fn contains(&self, uv: [f32; 2]) -> bool {
        uv[0] >= self.u0 && uv[0] <= self.u1 && uv[1] >= self.v0 && uv[1] <= self.v1
    }

    /// Where `uv` falls inside the chart, 0 to 1 on each axis. Outside the chart the value
    /// runs past that range, which callers guard with [`Chart::contains`].
    pub fn local(&self, uv: [f32; 2]) -> [f32; 2] {
        [
            (uv[0] - self.u0) / (self.u1 - self.u0),
            (uv[1] - self.v0) / (self.v1 - self.v0),
        ]
    }
}

/// A position rounded to a tenth of a millimetre, so that vertices meant to coincide do.
///
/// Welding is by this key everywhere in the crate: smooth normals average across it, the neck
/// seam's watertightness is measured by it, and the simplifier builds its topology over it.
/// Rounding rather than comparing bits is what lets two surfaces that were computed by
/// different arithmetic — the head's grid and the neck's top ring — still meet.
pub fn weld_key(p: Vec3) -> [i32; 3] {
    [
        (p.x * 10_000.0).round() as i32,
        (p.y * 10_000.0).round() as i32,
        (p.z * 10_000.0).round() as i32,
    ]
}

/// A surface while it is being built: positions, texture coordinates and triangles, with no
/// normals or skin weights yet.
#[derive(Debug, Default, Clone)]
pub struct Build {
    pub positions: Vec<Vec3>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    /// Which group of bones each vertex is skinned to, as an index the caller gives meaning
    /// to. Binding happens once the whole surface is built, so it is recorded rather than
    /// resolved here.
    pub groups: Vec<u16>,
}

impl Build {
    /// Adds a grid of rings. `rings[i]` must all be the same length; the sides wrap around and
    /// the seam column is repeated so the chart's `u` covers 0 to 1. Triangles are wound so
    /// they face away from the middle of what they enclose.
    pub fn add_grid(&mut self, rings: &[Vec<Vec3>], chart: Chart, group: u16) {
        let first = self.indices.len();
        let sides = rings[0].len();
        let base = self.positions.len() as u32;
        let columns = sides + 1;
        for (i, ring) in rings.iter().enumerate() {
            let t = i as f32 / (rings.len() - 1).max(1) as f32;
            for j in 0..columns {
                self.positions.push(ring[j % sides]);
                self.uvs.push(chart.uv(j as f32 / sides as f32, t));
                self.groups.push(group);
            }
        }
        for i in 0..rings.len() - 1 {
            for j in 0..sides {
                let a = base + (i * columns + j) as u32;
                let b = a + 1;
                let c = a + columns as u32;
                let d = c + 1;
                // A pole ring makes degenerate triangles; leave them out.
                if self.positions[a as usize] != self.positions[b as usize] {
                    self.indices.extend_from_slice(&[a, b, d]);
                }
                if self.positions[c as usize] != self.positions[d as usize] {
                    self.indices.extend_from_slice(&[a, d, c]);
                }
            }
        }
        self.face_outward(first);
    }

    /// Flips the triangles added since `first` if they face the middle of what they enclose.
    fn face_outward(&mut self, first: usize) {
        let corners: Vec<u32> = self.indices[first..].to_vec();
        if corners.is_empty() {
            return;
        }
        let centre = corners
            .iter()
            .map(|&i| self.positions[i as usize])
            .sum::<Vec3>()
            / corners.len() as f32;
        let mut outward = 0.0;
        for triangle in self.indices[first..].chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|k| self.positions[triangle[k] as usize]);
            outward += (b - a).cross(c - a).dot((a + b + c) / 3.0 - centre);
        }
        if outward < 0.0 {
            for triangle in self.indices[first..].chunks_mut(3) {
                triangle.swap(1, 2);
            }
        }
    }

    /// The finished surface: positions, texture coordinates, triangles and smooth normals.
    pub fn into_mesh(self) -> MeshData {
        let mut mesh = MeshData {
            positions: self.positions.iter().map(Vec3::to_array).collect(),
            uvs: self.uvs,
            indices: self.indices,
            ..Default::default()
        };
        smooth_normals(&mut mesh);
        finish(&mut mesh);
        mesh
    }
}

/// Area-weighted smooth normals, averaged again across vertices that share a position so that
/// chart seams and poles stay smooth and two surfaces that meet agree on their shading.
///
/// The sum per welded position goes through an ordered map: adding floats in a hash map's
/// order would make the normals depend on where the allocator put things.
pub fn smooth_normals(mesh: &mut MeshData) {
    let mut normals = vec![Vec3::ZERO; mesh.positions.len()];
    for triangle in mesh.indices.chunks(3) {
        let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(mesh.positions[triangle[k] as usize]));
        // Not normalised: the cross product's length is twice the area, which weights large
        // faces more than the slivers around a pole.
        let normal = (b - a).cross(c - a);
        for &corner in triangle {
            normals[corner as usize] += normal;
        }
    }
    let mut shared: BTreeMap<[i32; 3], Vec3> = BTreeMap::new();
    for (position, normal) in mesh.positions.iter().zip(&normals) {
        *shared
            .entry(weld_key(Vec3::from(*position)))
            .or_insert(Vec3::ZERO) += *normal;
    }
    mesh.normals = mesh
        .positions
        .iter()
        .map(|p| {
            shared[&weld_key(Vec3::from(*p))]
                .normalize_or(Vec3::Y)
                .to_array()
        })
        .collect();
}

/// Regenerates the tangents from the positions, normals and texture coordinates.
pub fn finish(mesh: &mut MeshData) {
    mesh.tangents =
        ackee_asset::generate_tangents(&mesh.positions, &mesh.normals, &mesh.uvs, &mesh.indices);
}

/// A ring of `sides` points around `centre`, `radius(angle)` out along `x` and `z`. Angle 0
/// is along `+x` and turns towards `+z`.
pub fn ring(
    centre: Vec3,
    x: Vec3,
    z: Vec3,
    sides: usize,
    radius: impl Fn(f32) -> (f32, f32),
) -> Vec<Vec3> {
    (0..sides)
        .map(|side| {
            let angle = side as f32 / sides as f32 * std::f32::consts::TAU;
            let (rx, rz) = radius(angle);
            centre + x * (angle.cos() * rx) + z * (angle.sin() * rz)
        })
        .collect()
}

/// A rounded rectangle-ish cross section: `power` 2 is an ellipse, higher is squarer.
pub fn superellipse(angle: f32, rx: f32, rz: f32, power: f32) -> (f32, f32) {
    let (sin, cos) = angle.sin_cos();
    let scale = (cos.abs().powf(power) + sin.abs().powf(power)).powf(-1.0 / power);
    (rx * scale, rz * scale)
}

/// Eases 0 to 1 over `edge0` to `edge1`, flat outside. Works either way round, so
/// `smoothstep(1.0, 0.0, x)` eases back down.
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A bump that is 1 at the centre and 0 at `radius` and beyond, eased in between.
pub fn falloff(distance: f32, radius: f32) -> f32 {
    smoothstep(1.0, 0.0, (distance / radius).clamp(0.0, 1.0))
}

/// Eased interpolation of a curve given as (position, value) pairs, sorted by position.
pub fn curve(points: &[(f32, f32)], at: f32) -> f32 {
    if at <= points[0].0 {
        return points[0].1;
    }
    for pair in points.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        if at <= x1 {
            let t = (at - x0) / (x1 - x0);
            return y0 + (y1 - y0) * t * t * (3.0 - 2.0 * t);
        }
    }
    points[points.len() - 1].1
}

/// Samples a path through control points, each carrying a radius and a depth ratio.
pub fn sweep(points: &[(Vec3, f32, f32)], steps: usize) -> Vec<(Vec3, f32, f32)> {
    (0..=steps)
        .map(|step| {
            let t = step as f32 / steps as f32 * (points.len() - 1) as f32;
            let index = (t.floor() as usize).min(points.len() - 2);
            let f = t - index as f32;
            let eased = f * f * (3.0 - 2.0 * f);
            let (p0, r0, d0) = points[index];
            let (p1, r1, d1) = points[index + 1];
            (
                p0.lerp(p1, eased),
                r0 + (r1 - r0) * eased,
                d0 + (d1 - d0) * eased,
            )
        })
        .collect()
}

/// Rings swept along a path of (position, radius, depth ratio) samples. The rings turn with
/// the path, so elbows and knees stay round; an end may be pinched shut into a cap.
pub fn limb(
    path: &[(Vec3, f32, f32)],
    sides: usize,
    cap_start: bool,
    cap_end: bool,
) -> Vec<Vec<Vec3>> {
    let mut rings = Vec::new();
    for (index, &(centre, radius, depth)) in path.iter().enumerate() {
        let previous = path[index.saturating_sub(1)].0;
        let next = path[(index + 1).min(path.len() - 1)].0;
        let along = (next - previous).normalize_or(Vec3::NEG_Y);
        let x = along.cross(Vec3::Z).normalize_or(Vec3::X);
        let z = x.cross(along).normalize_or(Vec3::Z);
        let closed = (cap_start && index == 0) || (cap_end && index == path.len() - 1);
        let scale = if closed { 0.001 } else { 1.0 };
        rings.push(ring(centre, x, z, sides, |angle| {
            superellipse(angle, radius * scale, radius * depth * scale, 2.2)
        }));
    }
    rings
}

/// Binds every vertex to the four bones of its group that pull hardest on it.
///
/// Influence falls off with the cube of the distance to the bone's own segment, which keeps a
/// joint smooth without letting a far-off bone — the other leg, say — reach across. Only the
/// bones of the vertex's group are considered, which is why a surface says what it is near.
/// `segments` is one (head, tail) pair per joint of the skeleton, in joint order.
pub fn bind(
    mesh: &mut MeshData,
    groups: &[u16],
    candidates: &[Vec<usize>],
    segments: &[(Vec3, Vec3)],
) {
    mesh.joints.clear();
    mesh.weights.clear();
    for (vertex, position) in mesh.positions.iter().enumerate() {
        let p = Vec3::from(*position);
        let bones = &candidates[groups[vertex] as usize];
        let mut scored: Vec<(f32, usize)> = bones
            .iter()
            .map(|&joint| {
                let (head, tail) = segments[joint];
                (
                    1.0 / (point_to_segment(p, head, tail) + 0.02).powi(3),
                    joint,
                )
            })
            .collect();
        // Ties break on the joint index, so the binding depends on nothing but the geometry.
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        scored.truncate(4);
        let total: f32 = scored.iter().map(|(weight, _)| weight).sum();
        let mut joints = [0u16; 4];
        let mut weights = [0.0f32; 4];
        for (slot, (weight, joint)) in scored.iter().enumerate() {
            joints[slot] = *joint as u16;
            weights[slot] = weight / total;
        }
        mesh.joints.push(joints);
        mesh.weights.push(weights);
    }
}

/// The distance from `p` to the segment `a`..`b`.
pub fn point_to_segment(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let along = b - a;
    let length_squared = along.length_squared();
    let t = if length_squared > 1e-9 {
        ((p - a).dot(along) / length_squared).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + along * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grid_closes_around_its_seam_and_faces_outward() {
        let mut build = Build::default();
        let rings: Vec<Vec<Vec3>> = (0..=4)
            .map(|i| {
                ring(
                    Vec3::new(0.0, i as f32 * 0.25, 0.0),
                    Vec3::X,
                    Vec3::Z,
                    8,
                    |_| (0.5, 0.5),
                )
            })
            .collect();
        build.add_grid(&rings, Chart::new(0.0, 0.0, 1.0, 1.0), 0);
        let mesh = build.into_mesh();
        // The repeated seam column shares its position with the first, and therefore its
        // normal: the shading crosses the seam without a crease.
        assert_eq!(mesh.positions[0], mesh.positions[8]);
        assert_eq!(mesh.normals[0], mesh.normals[8]);
        for triangle in mesh.indices.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(mesh.positions[triangle[k] as usize]));
            let outward = (b - a)
                .cross(c - a)
                .dot((a + b + c) / 3.0 - Vec3::new(0.0, 0.5, 0.0));
            assert!(outward > 0.0, "a triangle faces inward");
        }
    }

    #[test]
    fn welding_brings_together_what_rounds_to_the_same_tenth_of_a_millimetre() {
        assert_eq!(
            weld_key(Vec3::new(0.10000, 1.0, 0.0)),
            weld_key(Vec3::new(0.100002, 1.0, 0.0))
        );
        assert_ne!(
            weld_key(Vec3::new(0.1000, 1.0, 0.0)),
            weld_key(Vec3::new(0.1002, 1.0, 0.0))
        );
    }
}
