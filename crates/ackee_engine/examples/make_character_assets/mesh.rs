//! Mesh building for the character: ring grids (tubes, domes and sculpted spheres), atlas
//! charts, smooth normals and skin weights.
//!
//! Every surface is a grid of rings: `rings[i][j]` is ring `i`, side `j`, and the sides wrap.
//! A ring may collapse to a point (a pole), which makes domes and spheres. Each part lands in
//! its own rectangle of the texture atlas, so `u` runs around the rings and `v` along them.

use ackee_engine::core::math::Vec3;

/// A rectangle of the texture atlas, in UV space.
#[derive(Clone, Copy, Debug)]
pub struct Chart {
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
}

impl Chart {
    /// The chart's UV for a point `s` around the rings and `t` along them (both 0 to 1).
    fn uv(&self, s: f32, t: f32) -> [f32; 2] {
        [
            self.u0 + (self.u1 - self.u0) * s,
            self.v0 + (self.v1 - self.v0) * t,
        ]
    }
}

/// Which surface a vertex belongs to. The texture pass paints each one differently.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Part {
    Skin = 0,
    Face = 1,
    Shirt = 2,
    Trousers = 3,
    Shoe = 4,
    Hair = 5,
    Eye = 6,
    Lid = 7,
}

/// A bone of the skeleton. `head` is its position in the bind pose (the glTF joint's model
/// position); `tail` is where it points, which is what skin weights measure distance to.
#[derive(Clone, Copy, Debug)]
pub struct Bone {
    pub name: &'static str,
    pub parent: Option<usize>,
    pub head: Vec3,
    pub tail: Vec3,
}

/// The character's mesh while it is being built.
#[derive(Default, Debug)]
pub struct Mesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<[f32; 2]>,
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
    pub parts: Vec<u8>,
    pub indices: Vec<u32>,
}

impl Mesh {
    /// Adds a grid of rings as a surface. `rings[i]` must all have the same length; the sides
    /// wrap around, and the seam column is duplicated so the chart's `u` runs 0 to 1.
    ///
    /// Vertices are weighted to the nearest of `bones` (indices into `skeleton`), and the
    /// winding is flipped if the faces end up pointing at the part's centre.
    pub fn add_grid(
        &mut self,
        rings: &[Vec<Vec3>],
        chart: Chart,
        part: Part,
        bones: &[usize],
        skeleton: &[Bone],
    ) {
        let first = self.indices.len();
        let sides = rings[0].len();
        let base = self.positions.len() as u32;
        let columns = sides + 1;
        for (i, ring) in rings.iter().enumerate() {
            let t = i as f32 / (rings.len() - 1).max(1) as f32;
            for j in 0..columns {
                let position = ring[j % sides];
                let (joints, weights) = skin(position, bones, skeleton);
                self.positions.push(position);
                self.normals.push(Vec3::ZERO);
                self.uvs.push(chart.uv(j as f32 / sides as f32, t));
                self.joints.push(joints);
                self.weights.push(weights);
                self.parts.push(part as u8);
            }
        }
        for i in 0..rings.len() - 1 {
            for j in 0..sides {
                let a = base + (i * columns + j) as u32;
                let b = a + 1;
                let c = a + columns as u32;
                let d = c + 1;
                // Skip the degenerate triangles of a pole ring.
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

    /// Flips the triangles added since `first` if they face the centre of what they enclose.
    fn face_outward(&mut self, first: usize) {
        let vertices: Vec<u32> = self.indices[first..].to_vec();
        if vertices.is_empty() {
            return;
        }
        let centre = vertices
            .iter()
            .map(|&i| self.positions[i as usize])
            .sum::<Vec3>()
            / vertices.len() as f32;
        let mut outward = 0.0;
        for triangle in self.indices[first..].chunks(3) {
            let [a, b, c] = [
                self.positions[triangle[0] as usize],
                self.positions[triangle[1] as usize],
                self.positions[triangle[2] as usize],
            ];
            let normal = (b - a).cross(c - a);
            outward += normal.dot((a + b + c) / 3.0 - centre);
        }
        if outward < 0.0 {
            for triangle in self.indices[first..].chunks_mut(3) {
                triangle.swap(1, 2);
            }
        }
    }

    /// Area-weighted smooth normals, averaged again across vertices that share a position so
    /// that chart seams and poles stay smooth.
    pub fn smooth_normals(&mut self) {
        self.normals.fill(Vec3::ZERO);
        for triangle in self.indices.chunks(3) {
            let [a, b, c] = [
                self.positions[triangle[0] as usize],
                self.positions[triangle[1] as usize],
                self.positions[triangle[2] as usize],
            ];
            // Not normalized: the cross product's length is twice the area, which weights
            // large faces more.
            let normal = (b - a).cross(c - a);
            for &index in triangle {
                self.normals[index as usize] += normal;
            }
        }
        let mut shared: std::collections::HashMap<[i32; 3], Vec3> =
            std::collections::HashMap::new();
        for (position, normal) in self.positions.iter().zip(&self.normals) {
            *shared.entry(key(*position)).or_insert(Vec3::ZERO) += *normal;
        }
        for (position, normal) in self.positions.iter().zip(&mut self.normals) {
            *normal = shared[&key(*position)].normalize_or(Vec3::Y);
        }
    }

    pub fn triangles(&self) -> impl Iterator<Item = [u32; 3]> + '_ {
        self.indices.chunks(3).map(|t| [t[0], t[1], t[2]])
    }
}

/// A position rounded to a tenth of a millimetre, so vertices that were meant to coincide do.
fn key(p: Vec3) -> [i32; 3] {
    [
        (p.x * 10_000.0).round() as i32,
        (p.y * 10_000.0).round() as i32,
        (p.z * 10_000.0).round() as i32,
    ]
}

/// The four bones that pull hardest on `position`, normalized. Influence falls off with the
/// cube of the distance to the bone's segment, which keeps joints smooth without letting a
/// far-off bone (the other leg, say) reach across.
fn skin(position: Vec3, bones: &[usize], skeleton: &[Bone]) -> ([u16; 4], [f32; 4]) {
    let mut scored: Vec<(f32, usize)> = bones
        .iter()
        .map(|&index| {
            let bone = &skeleton[index];
            let distance = point_to_segment(position, bone.head, bone.tail);
            (1.0 / (distance + 0.02).powi(3), index)
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.truncate(4);
    let total: f32 = scored.iter().map(|(weight, _)| weight).sum();
    let mut joints = [0u16; 4];
    let mut weights = [0.0f32; 4];
    for (slot, (weight, index)) in scored.iter().enumerate() {
        joints[slot] = *index as u16;
        weights[slot] = weight / total;
    }
    (joints, weights)
}

fn point_to_segment(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let along = b - a;
    let length_squared = along.length_squared();
    let t = if length_squared > 1e-9 {
        ((p - a).dot(along) / length_squared).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + along * t)
}

/// A ring of `sides` points around `centre`, `radius(angle)` out along `x` and `z`. Angle 0 is
/// along `+x` and turns towards `+z`.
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

/// Eases 0 to 1 over `edge0` to `edge1`, flat outside.
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A bump that is 1 at the centre and 0 at `radius` and beyond, eased in between.
pub fn falloff(distance: f32, radius: f32) -> f32 {
    smoothstep(1.0, 0.0, (distance / radius).clamp(0.0, 1.0))
}

/// Linear interpolation of a curve given as (position, value) pairs, sorted by position.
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
