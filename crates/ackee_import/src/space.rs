//! Where a model's vertices are in its own frame: through each primitive's transform, or
//! through the skeleton at rest for a skinned one.
//!
//! Colliders, bounds and generated levels all want the model as it stands when placed, which
//! for a rigid primitive is its transform and for a skinned one is the rest pose. Skinning
//! here is the renderer's linear blend over all eight influences, so a hull is built around
//! the shape the player sees and not around the vertices as a file happened to store them.

use ackee_asset::{MeshData, ModelData, Primitive};
use glam::{Mat4, Vec3};

/// The skinning matrices of the model's skeleton at rest, or none for a static model.
pub(crate) fn rest_palette(model: &ModelData) -> Vec<Mat4> {
    model
        .skeleton
        .as_ref()
        .map(|skeleton| skeleton.palette(&skeleton.rest_pose()))
        .unwrap_or_default()
}

/// Each vertex's matrix into the model's frame.
fn vertex_matrix(primitive: &Primitive, palette: &[Mat4], vertex: usize) -> Mat4 {
    let mesh = &primitive.mesh;
    if !mesh.is_skinned() {
        return Mat4::from_cols_array_2d(&primitive.transform);
    }
    let mut blended = Mat4::ZERO;
    let mut total = 0.0;
    let sets = [
        (&mesh.joints, &mesh.weights),
        (&mesh.joints1, &mesh.weights1),
        (&mesh.joints2, &mesh.weights2),
    ];
    for (joints, weights) in sets {
        let (Some(joints), Some(weights)) = (joints.get(vertex), weights.get(vertex)) else {
            continue;
        };
        for (&joint, &weight) in joints.iter().zip(weights) {
            if weight > 0.0 {
                let matrix = palette
                    .get(joint as usize)
                    .copied()
                    .unwrap_or(Mat4::IDENTITY);
                blended += matrix * weight;
                total += weight;
            }
        }
    }
    if total > 0.0 {
        blended * (1.0 / total)
    } else {
        Mat4::IDENTITY
    }
}

/// The primitive's positions in the model's frame.
pub(crate) fn positions(primitive: &Primitive, palette: &[Mat4]) -> Vec<Vec3> {
    primitive
        .mesh
        .positions
        .iter()
        .enumerate()
        .map(|(vertex, &p)| vertex_matrix(primitive, palette, vertex).transform_point3(p.into()))
        .collect()
}

/// The primitive as plain triangles in the model's frame: positions, normals and indices,
/// with no skin, no transform and nothing else. What a collision mesh is written as.
pub(crate) fn baked(primitive: &Primitive, palette: &[Mat4]) -> MeshData {
    let mesh = &primitive.mesh;
    let mut out = MeshData {
        positions: Vec::with_capacity(mesh.positions.len()),
        indices: mesh.indices.clone(),
        ..Default::default()
    };
    let has_normals = mesh.normals.len() == mesh.positions.len();
    let mut mirrored = false;
    for (vertex, &p) in mesh.positions.iter().enumerate() {
        let matrix = vertex_matrix(primitive, palette, vertex);
        mirrored = matrix.determinant() < 0.0;
        out.positions
            .push(matrix.transform_point3(p.into()).to_array());
        if has_normals {
            let normal = matrix
                .inverse()
                .transpose()
                .transform_vector3(mesh.normals[vertex].into())
                .normalize_or_zero();
            out.normals.push(normal.to_array());
        }
    }
    // A mirroring transform turns every triangle inside out; swap two corners back. Skinned
    // vertices are never mirrored in practice, so the last vertex's matrix speaks for all.
    if mirrored {
        for triangle in out.indices.as_chunks_mut::<3>().0 {
            triangle.swap(1, 2);
        }
    }
    out
}

/// The corners of the box around every vertex of the model, in its frame. `None` for a model
/// with no vertices.
pub(crate) fn bounds(model: &ModelData) -> Option<(Vec3, Vec3)> {
    let palette = rest_palette(model);
    let mut points = model
        .primitives
        .iter()
        .flat_map(|primitive| positions(primitive, &palette));
    let first = points.next()?;
    Some(points.fold((first, first), |(min, max), p| (min.min(p), max.max(p))))
}

/// How many triangles the model draws.
pub(crate) fn triangles(model: &ModelData) -> usize {
    model
        .primitives
        .iter()
        .map(|primitive| primitive.mesh.indices.len() / 3)
        .sum()
}
