//! Tangent generation for normal mapping, using MikkTSpace as the glTF specification asks
//! for when a file has no tangents.

use crate::mesh::MeshData;

/// Per-vertex tangents for an indexed triangle mesh: `xyz` is the unit tangent (the
/// direction of increasing U) and `w` is +1 or -1, the sign of the bitangent
/// `cross(normal, tangent) * w` (the glTF convention).
///
/// Without texture coordinates, or for vertices MikkTSpace can't assign (those only on
/// degenerate triangles), the tangent is an arbitrary unit vector perpendicular to the
/// normal.
pub fn generate_tangents(
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    uvs: &[[f32; 2]],
    indices: &[u32],
) -> Vec<[f32; 4]> {
    let fallback = |i: usize| perpendicular(normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]));
    let mut tangents: Vec<[f32; 4]> = (0..positions.len()).map(fallback).collect();
    if uvs.len() != positions.len() || normals.len() != positions.len() {
        return tangents;
    }
    let mut geometry = Geometry {
        positions,
        normals,
        uvs,
        triangles: indices.as_chunks::<3>().0,
        tangents: &mut tangents,
    };
    // The only error type is uninhabited: generation can't fail.
    let _ = bevy_mikktspace::generate_tangents(&mut geometry);
    tangents
}

impl MeshData {
    /// Whether every vertex has a tangent.
    pub fn has_tangents(&self) -> bool {
        !self.positions.is_empty() && self.tangents.len() == self.positions.len()
    }

    /// Replaces the tangents with ones generated from the positions, normals, first UV set
    /// and indices (see [`generate_tangents`]).
    pub fn generate_tangents(&mut self) {
        self.tangents = generate_tangents(&self.positions, &self.normals, &self.uvs, &self.indices);
    }
}

/// A unit vector perpendicular to `normal`, with `w = 1`.
fn perpendicular(normal: [f32; 3]) -> [f32; 4] {
    let [x, y, z] = normal;
    // Cross with the axis least aligned with the normal.
    let t = if x.abs() <= y.abs() && x.abs() <= z.abs() {
        [0.0, z, -y]
    } else if y.abs() <= z.abs() {
        [-z, 0.0, x]
    } else {
        [y, -x, 0.0]
    };
    let length = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt();
    if length > 0.0 {
        [t[0] / length, t[1] / length, t[2] / length, 1.0]
    } else {
        [1.0, 0.0, 0.0, 1.0]
    }
}

struct Geometry<'a> {
    positions: &'a [[f32; 3]],
    normals: &'a [[f32; 3]],
    uvs: &'a [[f32; 2]],
    triangles: &'a [[u32; 3]],
    tangents: &'a mut [[f32; 4]],
}

impl Geometry<'_> {
    fn vertex(&self, face: usize, vert: usize) -> usize {
        self.triangles[face][vert] as usize
    }
}

impl bevy_mikktspace::Geometry for Geometry<'_> {
    fn num_faces(&self) -> usize {
        self.triangles.len()
    }

    fn num_vertices_of_face(&self, _face: usize) -> usize {
        3
    }

    fn position(&self, face: usize, vert: usize) -> [f32; 3] {
        self.positions[self.vertex(face, vert)]
    }

    fn normal(&self, face: usize, vert: usize) -> [f32; 3] {
        self.normals[self.vertex(face, vert)]
    }

    fn tex_coord(&self, face: usize, vert: usize) -> [f32; 2] {
        self.uvs[self.vertex(face, vert)]
    }

    fn set_tangent(
        &mut self,
        tangent_space: Option<bevy_mikktspace::TangentSpace>,
        face: usize,
        vert: usize,
    ) {
        if let Some(space) = tangent_space {
            let vertex = self.vertex(face, vert);
            self.tangents[vertex] = space.tangent_encoded();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }

    fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    }

    #[test]
    fn plane_tangents_follow_u_and_v() {
        // The plane's U runs along +X and V along +Z, so the bitangent is +Z.
        let plane = MeshData::plane(2.0, 1.0);
        assert!(plane.has_tangents());
        for (tangent, normal) in plane.tangents.iter().zip(&plane.normals) {
            let t = [tangent[0], tangent[1], tangent[2]];
            assert!((dot(t, [1.0, 0.0, 0.0]) - 1.0).abs() < 1e-5, "{tangent:?}");
            let bitangent = cross(*normal, t).map(|v| v * tangent[3]);
            assert!((dot(bitangent, [0.0, 0.0, 1.0]) - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn tangents_are_unit_and_perpendicular_to_normals() {
        for mesh in [
            MeshData::cube(1.0),
            MeshData::sphere(0.5, 16, 8),
            MeshData::capsule(0.3, 0.5, 12, 4),
        ] {
            assert!(mesh.has_tangents());
            for (tangent, normal) in mesh.tangents.iter().zip(&mesh.normals) {
                let t = [tangent[0], tangent[1], tangent[2]];
                assert!((dot(t, t) - 1.0).abs() < 1e-3, "{tangent:?}");
                assert!(dot(t, *normal).abs() < 1e-3, "{tangent:?} vs {normal:?}");
                assert!(tangent[3].abs() == 1.0);
            }
        }
    }

    #[test]
    fn meshes_without_uvs_get_perpendicular_tangents() {
        let normals = [[0.0, 1.0, 0.0], [0.0, 0.0, -1.0], [0.6, 0.8, 0.0]];
        let tangents = generate_tangents(&[[0.0; 3]; 3], &normals, &[], &[0, 1, 2]);
        for (tangent, normal) in tangents.iter().zip(normals) {
            let t = [tangent[0], tangent[1], tangent[2]];
            assert!((dot(t, t) - 1.0).abs() < 1e-5);
            assert!(dot(t, normal).abs() < 1e-5);
        }
    }
}
