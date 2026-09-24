//! What the settings do to a model once it is read: the unit scale and up axis, merging,
//! and tangents.
//!
//! Importers hand over models in meters with Y up, as the file itself declared them (an FBX
//! records both; glTF is defined that way; OBJ is taken as meters, Y up). The settings then
//! apply on top: `scale` multiplies, and `up_axis: Z` turns a model its file wrongly called
//! Y-up — or an OBJ from a Z-up tool — the right way up.

use ackee_asset::{MeshData, ModelData, Primitive};
use glam::{Mat4, Vec3};

use crate::{ImportSettings, SourceModel, TangentImport, UpAxis};

/// Applies the settings to everything the source held: the model, its named levels of detail
/// and its collision meshes.
pub fn apply_settings(source: &mut SourceModel, settings: &ImportSettings) {
    let frame = frame_of(settings);
    let models = std::iter::once(&mut source.model)
        .chain(source.lods.iter_mut())
        .chain(source.collision.iter_mut().map(|(_, model)| model));
    for model in models {
        if frame != Mat4::IDENTITY {
            transform_model(model, frame);
        }
        if settings.merge_meshes {
            merge_static(model);
        }
        bake_rigid(model);
        tangents(model, settings.tangents);
    }
}

/// The transform the settings put on the model.
pub fn frame_of(settings: &ImportSettings) -> Mat4 {
    let scale = if settings.scale.is_finite() && settings.scale > 0.0 {
        settings.scale
    } else {
        1.0
    };
    let up = match settings.up_axis {
        UpAxis::Auto | UpAxis::Y => Mat4::IDENTITY,
        // Z up, Y forward becomes Y up, -Z forward: a quarter turn about X.
        UpAxis::Z => Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2),
    };
    Mat4::from_scale(Vec3::splat(scale)) * up
}

/// Puts `frame` above everything in the model: rigid primitives take it in their transform,
/// and skinned ones through the skeleton's root, which every joint sits under. Inverse bind
/// matrices and morph deltas are in the mesh's own space and do not change.
pub fn transform_model(model: &mut ModelData, frame: Mat4) {
    for primitive in &mut model.primitives {
        if !primitive.mesh.is_skinned() {
            let transform = Mat4::from_cols_array_2d(&primitive.transform);
            primitive.transform = (frame * transform).to_cols_array_2d();
        }
    }
    if let Some(skeleton) = &mut model.skeleton {
        skeleton.root = frame * skeleton.root;
    }
}

/// Merges the rigid primitives that share a material into one, baking their transforms into
/// the vertices. Skinned and morphing primitives are left alone, and the merged primitive
/// takes the place of the first one it was made from, so the order stays the source's.
pub fn merge_static(model: &mut ModelData) {
    let mut merged: Vec<Primitive> = Vec::new();
    // Where each material's merged primitive is in `merged`.
    let mut slot: Vec<(Option<usize>, usize)> = Vec::new();
    for primitive in std::mem::take(&mut model.primitives) {
        let mergeable = !primitive.mesh.is_skinned()
            && primitive.mesh.morph_targets.is_empty()
            && primitive.variant_materials.is_empty();
        if !mergeable {
            merged.push(primitive);
            continue;
        }
        let baked = bake(
            &primitive.mesh,
            Mat4::from_cols_array_2d(&primitive.transform),
        );
        match slot
            .iter()
            .find(|(material, _)| *material == primitive.material)
        {
            Some(&(_, index)) => append(&mut merged[index].mesh, &baked),
            None => {
                slot.push((primitive.material, merged.len()));
                let mut first =
                    Primitive::new(baked, primitive.material, Mat4::IDENTITY.to_cols_array_2d());
                first.name = primitive.name;
                merged.push(first);
            }
        }
    }
    model.primitives = merged;
}

/// Bakes every rigid primitive's transform into its vertices, leaving the identity.
///
/// A glTF node's transform is where a file says a mesh sits, but the engine draws a model's
/// primitives in the model's own frame and does not read their nodes — so a Z-up FBX whose axis
/// change landed on a node, or any mesh offset from its parent, would be drawn in the wrong
/// place. Baking puts the placement where the engine reads it. Skinned primitives are placed by
/// their joints and are left alone.
pub fn bake_rigid(model: &mut ModelData) {
    for primitive in &mut model.primitives {
        if primitive.mesh.is_skinned() {
            continue;
        }
        let transform = Mat4::from_cols_array_2d(&primitive.transform);
        if transform != Mat4::IDENTITY {
            primitive.mesh = bake(&primitive.mesh, transform);
            primitive.transform = Mat4::IDENTITY.to_cols_array_2d();
        }
    }
}

/// The mesh with `transform` baked into its positions, normals and tangents.
fn bake(mesh: &MeshData, transform: Mat4) -> MeshData {
    let mut mesh = mesh.clone();
    if transform == Mat4::IDENTITY {
        return mesh;
    }
    let normal_matrix = transform.inverse().transpose();
    for p in &mut mesh.positions {
        *p = transform.transform_point3(Vec3::from(*p)).into();
    }
    for n in &mut mesh.normals {
        *n = normal_matrix
            .transform_vector3(Vec3::from(*n))
            .normalize_or_zero()
            .into();
    }
    for t in &mut mesh.tangents {
        let v = transform
            .transform_vector3(Vec3::new(t[0], t[1], t[2]))
            .normalize_or_zero();
        // A mirroring transform flips the bitangent.
        let w = if transform.determinant() < 0.0 {
            -t[3]
        } else {
            t[3]
        };
        *t = [v.x, v.y, v.z, w];
    }
    if transform.determinant() < 0.0 {
        for triangle in mesh.indices.as_chunks_mut::<3>().0 {
            triangle.swap(1, 2);
        }
    }
    mesh.meshlets = None;
    mesh
}

/// Appends `other` to `mesh`. Attributes one side has and the other lacks are filled with
/// defaults, so the merged mesh keeps every attribute either had.
fn append(mesh: &mut MeshData, other: &MeshData) {
    let base = mesh.positions.len() as u32;
    let (before, after) = (mesh.positions.len(), other.positions.len());
    fn extend<T: Clone>(a: &mut Vec<T>, b: &[T], before: usize, after: usize, fill: T) {
        if a.is_empty() && b.is_empty() {
            return;
        }
        a.resize(before, fill.clone());
        if b.is_empty() {
            a.extend(std::iter::repeat_n(fill, after));
        } else {
            a.extend_from_slice(b);
        }
    }
    extend(
        &mut mesh.normals,
        &other.normals,
        before,
        after,
        [0.0, 1.0, 0.0],
    );
    extend(
        &mut mesh.tangents,
        &other.tangents,
        before,
        after,
        [1.0, 0.0, 0.0, 1.0],
    );
    extend(&mut mesh.uvs, &other.uvs, before, after, [0.0, 0.0]);
    extend(&mut mesh.uvs1, &other.uvs1, before, after, [0.0, 0.0]);
    extend(&mut mesh.colors, &other.colors, before, after, [1.0; 4]);
    mesh.positions.extend_from_slice(&other.positions);
    mesh.indices.extend(other.indices.iter().map(|i| i + base));
    mesh.meshlets = None;
}

/// Tangents where a mesh has UVs and normals to build them from: kept where the source had
/// them unless the settings say to rebuild, generated where it had none.
fn tangents(model: &mut ModelData, mode: TangentImport) {
    for primitive in &mut model.primitives {
        let mesh = &mut primitive.mesh;
        let buildable = !mesh.uvs.is_empty()
            && mesh.normals.len() == mesh.positions.len()
            && mesh.uvs.len() == mesh.positions.len();
        let wanted = match mode {
            TangentImport::Keep => mesh.tangents.len() != mesh.positions.len(),
            TangentImport::Regenerate => true,
        };
        if buildable && wanted {
            mesh.generate_tangents();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(offset: f32) -> MeshData {
        let mut mesh = MeshData::plane(1.0, 1.0);
        for p in &mut mesh.positions {
            p[0] += offset;
        }
        mesh
    }

    #[test]
    fn merging_keeps_every_triangle_and_bakes_transforms() {
        let mut model = ModelData::default();
        let shift = Mat4::from_translation(Vec3::new(0.0, 5.0, 0.0)).to_cols_array_2d();
        model.primitives.push(Primitive::new(
            quad(0.0),
            Some(0),
            Mat4::IDENTITY.to_cols_array_2d(),
        ));
        model.primitives.push(Primitive::new(
            quad(2.0),
            Some(1),
            Mat4::IDENTITY.to_cols_array_2d(),
        ));
        model
            .primitives
            .push(Primitive::new(quad(4.0), Some(0), shift));
        let triangles: usize = model.primitives.iter().map(|p| p.mesh.indices.len()).sum();
        merge_static(&mut model);
        assert_eq!(model.primitives.len(), 2);
        assert_eq!(model.primitives[0].material, Some(0));
        assert_eq!(model.primitives[1].material, Some(1));
        let merged: usize = model.primitives.iter().map(|p| p.mesh.indices.len()).sum();
        assert_eq!(merged, triangles);
        let top = model.primitives[0]
            .mesh
            .positions
            .iter()
            .map(|p| p[1])
            .fold(f32::MIN, f32::max);
        assert_eq!(top, 5.0);
    }

    #[test]
    fn z_up_turns_a_quarter_about_x() {
        let settings = ImportSettings {
            up_axis: UpAxis::Z,
            scale: 2.0,
            ..Default::default()
        };
        let up = frame_of(&settings).transform_point3(Vec3::Z);
        assert!((up - Vec3::new(0.0, 2.0, 0.0)).length() < 1e-6, "{up}");
    }
}
