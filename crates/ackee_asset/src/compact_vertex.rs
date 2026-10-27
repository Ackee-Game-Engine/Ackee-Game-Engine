//! Smaller vertices, opt-in per model (Phase 75e): octahedral normals and tangents in four
//! bytes each, texture coordinates in half floats and skin weights in sixteenths of sixteen
//! bits, which takes a vertex from the renderer's 56 bytes to 28 and a skinned one's weights
//! from 72 bytes to 48.
//!
//! A unit vector is a point on the octahedron |x| + |y| + |z| = 1, folded flat onto a square
//! (Cigolle et al., "A Survey of Efficient Representations for Independent Unit Vectors",
//! 2014), and that square in two signed 16-bit numbers is within a fiftieth of a degree of
//! the vector everywhere. A tangent is the same with the bitangent's sign in the lowest bit of its
//! second number. Texture coordinates are IEEE half floats: exact for the texel corners of a
//! 2048 map within the 0–1 square, and a 4096th of a tile near 2 for a UDIM or a tiling map.
//!
//! [`quantize_mesh`] puts a mesh's attributes onto exactly the values the compact layout
//! decodes to, which is how the cook gives the precision up once, visibly and the same in every
//! language: a model whose settings say `compact_vertices: true` is cooked that way, and every
//! other model keeps its bytes. Positions stay 32-bit floats, which collision, the BLAS and
//! parity read exactly.

use block_compression::half::f16;

use crate::mesh::MeshData;

/// Bytes a vertex takes in the renderer's full layout: position, normal, UV, tangent, UV1.
pub const FULL_VERTEX_BYTES: usize = 56;
/// Bytes a vertex takes in the compact layout: position (12), normal (4), tangent (4), UV (4),
/// UV1 (4).
pub const COMPACT_VERTEX_BYTES: usize = 28;
/// Bytes a skinned vertex's joints and weights take in the full layout (three sets of four
/// 16-bit joints and four f32 weights).
pub const FULL_SKIN_BYTES: usize = 72;
/// The same with 16-bit weights.
pub const COMPACT_SKIN_BYTES: usize = 48;

/// One vertex in the compact layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CompactVertex {
    pub position: [u32; 3],
    pub normal: [i16; 2],
    pub tangent: [i16; 2],
    pub uv: [u16; 2],
    pub uv1: [u16; 2],
}

fn sign_not_zero(v: f32) -> f32 {
    if v >= 0.0 { 1.0 } else { -1.0 }
}

fn to_snorm16(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

fn from_snorm16(q: i16) -> f32 {
    (f32::from(q) / 32767.0).max(-1.0)
}

/// A unit vector folded onto the octahedron's square, in two signed 16-bit numbers: of the
/// codes around the rounded one, the one that decodes nearest `n` (the "precise" encoding),
/// which also makes a decoded vector encode back to its own code.
pub fn oct_encode(n: [f32; 3]) -> [i16; 2] {
    nearest_code(n, false)
}

/// [`oct_encode`] among codes whose second number is even, which leaves its lowest bit free.
fn nearest_code(n: [f32; 3], even: bool) -> [i16; 2] {
    let rounded = oct_round(n);
    // By squared distance, which is exactly zero for the code a decoded vector came from, so
    // no rounding of a dot product near one can prefer a neighbour.
    let mut best = (f32::INFINITY, rounded);
    for dy in [0i32, -1, 1, -2, 2] {
        for dx in [0i32, -1, 1] {
            let x = i32::from(rounded[0]) + dx;
            let y = i32::from(rounded[1]) + dy;
            if !(-32767..=32767).contains(&x) || !(-32767..=32767).contains(&y) {
                continue;
            }
            if even && y % 2 != 0 {
                continue;
            }
            let code = [x as i16, y as i16];
            let d = oct_decode(code);
            let far = (d[0] - n[0]).powi(2) + (d[1] - n[1]).powi(2) + (d[2] - n[2]).powi(2);
            if far < best.0 {
                best = (far, code);
            }
        }
    }
    best.1
}

/// The octahedral code of `n`, rounded.
fn oct_round(n: [f32; 3]) -> [i16; 2] {
    let l1 = n[0].abs() + n[1].abs() + n[2].abs();
    if !l1.is_finite() || l1 <= 0.0 {
        return [0, 32767];
    }
    let (mut x, mut y) = (n[0] / l1, n[1] / l1);
    if n[2] < 0.0 {
        let (px, py) = (x, y);
        x = (1.0 - py.abs()) * sign_not_zero(px);
        y = (1.0 - px.abs()) * sign_not_zero(py);
    }
    [to_snorm16(x), to_snorm16(y)]
}

/// The unit vector two numbers of [`oct_encode`] stand for.
pub fn oct_decode(q: [i16; 2]) -> [f32; 3] {
    let (x, y) = (from_snorm16(q[0]), from_snorm16(q[1]));
    let z = 1.0 - x.abs() - y.abs();
    let (x, y) = match z < 0.0 {
        true => (
            (1.0 - y.abs()) * sign_not_zero(x),
            (1.0 - x.abs()) * sign_not_zero(y),
        ),
        false => (x, y),
    };
    let length = (x * x + y * y + z * z).sqrt();
    [x / length, y / length, z / length]
}

/// A tangent (xyz, and the bitangent's sign in w) in four bytes: [`oct_encode`] with the sign
/// in the second number's lowest bit (set for negative).
pub fn tangent_encode(t: [f32; 4]) -> [i16; 2] {
    let [x, y] = nearest_code([t[0], t[1], t[2]], true);
    [x, y | i16::from(t[3] < 0.0)]
}

/// The tangent [`tangent_encode`] stands for: unit xyz, and w of exactly ±1.
pub fn tangent_decode(q: [i16; 2]) -> [f32; 4] {
    let negative = q[1] & 1 == 1;
    let [x, y, z] = oct_decode([q[0], q[1] & !1]);
    [x, y, z, if negative { -1.0 } else { 1.0 }]
}

fn to_half(uv: [f32; 2]) -> [u16; 2] {
    uv.map(|v| f16::from_f32(v).to_bits())
}

fn from_half(q: [u16; 2]) -> [f32; 2] {
    q.map(|v| f16::from_bits(v).to_f32())
}

/// The mesh's vertices in the compact layout. Missing normals face +Y, missing tangents +X,
/// missing UVs are zero and a missing second set repeats the first, as the renderer fills them.
pub fn pack(mesh: &MeshData) -> Vec<CompactVertex> {
    (0..mesh.positions.len())
        .map(|i| {
            let uv = mesh.uvs.get(i).copied().unwrap_or_default();
            CompactVertex {
                position: mesh.positions[i].map(f32::to_bits),
                normal: oct_encode(mesh.normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0])),
                tangent: tangent_encode(
                    mesh.tangents
                        .get(i)
                        .copied()
                        .unwrap_or([1.0, 0.0, 0.0, 1.0]),
                ),
                uv: to_half(uv),
                uv1: to_half(mesh.uvs1.get(i).copied().unwrap_or(uv)),
            }
        })
        .collect()
}

/// Puts `mesh`'s normals, tangents, texture coordinates and skin weights onto exactly the
/// values the compact layout holds, so what is drawn from it later is what is drawn now.
/// Positions, indices, joints and morph targets are left as they are.
pub fn quantize_mesh(mesh: &mut MeshData) {
    for n in &mut mesh.normals {
        *n = oct_decode(oct_encode(*n));
    }
    for t in &mut mesh.tangents {
        *t = tangent_decode(tangent_encode(*t));
    }
    for uv in mesh.uvs.iter_mut().chain(&mut mesh.uvs1) {
        *uv = from_half(to_half(*uv));
    }
    for set in [&mut mesh.weights, &mut mesh.weights1, &mut mesh.weights2] {
        for w in set.iter_mut().flatten() {
            *w = f32::from((w.clamp(0.0, 1.0) * 65535.0).round() as u16) / 65535.0;
        }
    }
}

/// What a mesh's vertices take on the GPU in the full layout and in the compact one, in bytes,
/// skin included.
pub fn vertex_bytes(mesh: &MeshData) -> (usize, usize) {
    let count = mesh.positions.len();
    let skin = usize::from(mesh.is_skinned());
    (
        count * (FULL_VERTEX_BYTES + skin * FULL_SKIN_BYTES),
        count * (COMPACT_VERTEX_BYTES + skin * COMPACT_SKIN_BYTES),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The angle between two vectors in degrees, in f64 and by atan2, which (unlike the acos
    /// of an f32 dot product) can tell a thousandth of a degree from nothing.
    fn angle(a: [f32; 3], b: [f32; 3]) -> f32 {
        let [a, b] = [a, b].map(|v| v.map(f64::from));
        let cross = [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ];
        let sin = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
        let cos = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        sin.atan2(cos).to_degrees() as f32
    }

    #[test]
    fn octahedral_vectors_come_back_within_a_fiftieth_of_a_degree() {
        let mut worst = 0.0f32;
        for i in 0..64 {
            for j in 0..128 {
                let theta = std::f32::consts::PI * (i as f32 + 0.5) / 64.0;
                let phi = std::f32::consts::TAU * j as f32 / 128.0;
                let n = [
                    theta.sin() * phi.cos(),
                    theta.sin() * phi.sin(),
                    theta.cos(),
                ];
                worst = worst.max(angle(n, oct_decode(oct_encode(n))));
            }
        }
        for n in [
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
            [1.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
        ] {
            worst = worst.max(angle(n, oct_decode(oct_encode(n))));
        }
        assert!(worst < 0.02, "{worst}°");
    }

    #[test]
    fn tangents_keep_their_handedness() {
        for w in [1.0, -1.0] {
            let t = [0.6, 0.0, -0.8, w];
            let back = tangent_decode(tangent_encode(t));
            assert_eq!(back[3], w);
            assert!(angle([t[0], t[1], t[2]], [back[0], back[1], back[2]]) < 0.01);
        }
    }

    #[test]
    fn quantizing_is_idempotent_and_matches_the_packed_layout() {
        let mut mesh = MeshData::sphere(1.0, 16, 8);
        mesh.tangents = vec![[1.0, 0.0, 0.0, -1.0]; mesh.positions.len()];
        let mut once = mesh.clone();
        quantize_mesh(&mut once);
        let mut twice = once.clone();
        quantize_mesh(&mut twice);
        assert_eq!(once, twice, "the values are already on the layout's grid");
        // Packing the quantized mesh gives the layout the original packs to. (On the fold's
        // seam two codes stand for one vector, so the decoded values are what is compared.)
        for (a, b) in pack(&once).iter().zip(&pack(&mesh)) {
            assert_eq!(oct_decode(a.normal), oct_decode(b.normal));
            assert_eq!(tangent_decode(a.tangent), tangent_decode(b.tangent));
            assert_eq!((a.position, a.uv, a.uv1), (b.position, b.uv, b.uv1));
        }
        assert_eq!(once.positions, mesh.positions);
        let (full, compact) = vertex_bytes(&mesh);
        assert_eq!(full, compact * 2);
    }
}
