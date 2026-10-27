//! The colliders an import gives a model, from `import.collider` and the source's named
//! collision meshes.
//!
//! Shapes that are numbers — a box, a sphere — go straight into the model's settings. Shapes
//! that are meshes name a glTF: the model itself where it is one rigid primitive already in
//! the model's frame (the physics reads a file's first primitive), or a file written beside
//! it holding the triangles in that frame.

use ackee_asset::{MeshData, ModelData, Primitive};
use ackee_scene::format::ShapeDesc;
use glam::{Mat3, Mat4, Quat, Vec3};

use crate::space;
use crate::{ColliderImport, ColliderKind, ImportedCollider};

/// A collider before its mesh, if it has one, is written.
pub(crate) struct Planned {
    pub(crate) collider: ImportedCollider,
    /// The file to write for a mesh shape, by its name's suffix after the model's stem
    /// (`_UCX0`, `_collision`), and what to write; the shape's `mesh` is filled in with the
    /// file's path once it is known. `None` for a shape with no mesh, or one that names the
    /// model itself.
    pub(crate) mesh: Option<(String, ModelData)>,
    /// The shape names the model's own file.
    pub(crate) uses_model: bool,
}

/// What `mode` makes of `model` and the named collision meshes.
pub(crate) fn plan(
    mode: ColliderImport,
    model: &ModelData,
    collision: &[(ColliderKind, ModelData)],
) -> Vec<Planned> {
    match mode {
        ColliderImport::None => Vec::new(),
        ColliderImport::Convention => {
            let mut hulls = 0;
            collision
                .iter()
                .filter_map(|(kind, mesh)| match kind {
                    ColliderKind::Convex => {
                        let suffix = format!("_UCX{hulls}");
                        hulls += 1;
                        Some(mesh_shape(true, suffix, merged(mesh)))
                    }
                    ColliderKind::Box => oriented_box(mesh).map(shape_only),
                    ColliderKind::Sphere => sphere(mesh).map(shape_only),
                })
                .collect()
        }
        ColliderImport::Box => space::bounds(model)
            .map(|(min, max)| {
                shape_only(ImportedCollider {
                    shape: ShapeDesc::Cuboid {
                        half_extents: ((max - min) * 0.5).to_array(),
                    },
                    transform: Mat4::from_translation((min + max) * 0.5).to_cols_array_2d(),
                })
            })
            .into_iter()
            .collect(),
        ColliderImport::Convex | ColliderImport::Mesh => {
            let convex = mode == ColliderImport::Convex;
            if is_its_own_mesh(model) {
                return vec![Planned {
                    collider: ImportedCollider {
                        shape: mesh_desc(convex, String::new()),
                        transform: Mat4::IDENTITY.to_cols_array_2d(),
                    },
                    mesh: None,
                    uses_model: true,
                }];
            }
            let palette = space::rest_palette(model);
            let mut baked = ModelData::default();
            for primitive in &model.primitives {
                baked.primitives.push(Primitive::new(
                    space::baked(primitive, &palette),
                    None,
                    Mat4::IDENTITY.to_cols_array_2d(),
                ));
            }
            if baked.primitives.is_empty() {
                return Vec::new();
            }
            vec![mesh_shape(convex, "_collision".into(), merged(&baked))]
        }
        ColliderImport::Decompose => decomposed(model),
    }
}

/// The model's convex pieces, each a hull file of its own (`_UCX0` onwards).
fn decomposed(model: &ModelData) -> Vec<Planned> {
    let whole = merged(model);
    let Some(primitive) = whole.primitives.first() else {
        return Vec::new();
    };
    let vertices: Vec<Vec3> = primitive
        .mesh
        .positions
        .iter()
        .map(|&p| Vec3::from_array(p))
        .collect();
    let indices: Vec<[u32; 3]> = primitive.mesh.indices.as_chunks::<3>().0.to_vec();
    let hulls = ackee_physics::convex_decomposition(
        &vertices,
        &indices,
        &ackee_physics::DecompositionSettings::default(),
    );
    hulls
        .into_iter()
        .enumerate()
        .map(|(index, (points, triangles))| {
            let mesh = MeshData {
                normals: vec![[0.0, 1.0, 0.0]; points.len()],
                positions: points.iter().map(|p| p.to_array()).collect(),
                indices: triangles.into_iter().flatten().collect(),
                ..Default::default()
            };
            let hull = ModelData {
                primitives: vec![Primitive::new(
                    mesh,
                    None,
                    Mat4::IDENTITY.to_cols_array_2d(),
                )],
                ..Default::default()
            };
            mesh_shape(true, format!("_UCX{index}"), hull)
        })
        .collect()
}

fn mesh_desc(convex: bool, mesh: String) -> ShapeDesc {
    if convex {
        ShapeDesc::ConvexHull { mesh }
    } else {
        ShapeDesc::TriMesh { mesh }
    }
}

fn mesh_shape(convex: bool, suffix: String, model: ModelData) -> Planned {
    Planned {
        collider: ImportedCollider {
            shape: mesh_desc(convex, String::new()),
            transform: Mat4::IDENTITY.to_cols_array_2d(),
        },
        mesh: Some((suffix, model)),
        uses_model: false,
    }
}

fn shape_only(collider: ImportedCollider) -> Planned {
    Planned {
        collider,
        mesh: None,
        uses_model: false,
    }
}

/// Whether the physics can read the model's own file as the collision mesh: one rigid
/// primitive with nothing between its vertices and the model's frame.
fn is_its_own_mesh(model: &ModelData) -> bool {
    matches!(&model.primitives[..], [only]
        if !only.mesh.is_skinned() && only.transform == Mat4::IDENTITY.to_cols_array_2d())
}

/// All of a model's triangles as one primitive, positions and normals only, which is what a
/// collision mesh file holds: the physics reads a file's first primitive.
fn merged(model: &ModelData) -> ModelData {
    let palette = space::rest_palette(model);
    let mut mesh = MeshData::default();
    for primitive in &model.primitives {
        let part = space::baked(primitive, &palette);
        let base = mesh.positions.len() as u32;
        mesh.positions.extend_from_slice(&part.positions);
        if part.normals.len() == part.positions.len() {
            mesh.normals.extend_from_slice(&part.normals);
        } else {
            mesh.normals
                .extend(std::iter::repeat_n([0.0, 1.0, 0.0], part.positions.len()));
        }
        mesh.indices.extend(part.indices.iter().map(|i| i + base));
    }
    let mut primitive = Primitive::new(mesh, None, Mat4::IDENTITY.to_cols_array_2d());
    primitive.name = model.primitives.first().and_then(|p| p.name.clone());
    ModelData {
        primitives: vec![primitive],
        ..Default::default()
    }
}

fn points(model: &ModelData) -> Vec<Vec3> {
    let palette = space::rest_palette(model);
    model
        .primitives
        .iter()
        .flat_map(|primitive| space::positions(primitive, &palette))
        .collect()
}

/// The box a `UBX_` mesh is: turned the way its faces face, when they make a box, and lined
/// up with the model's axes otherwise.
fn oriented_box(model: &ModelData) -> Option<ImportedCollider> {
    let points = points(model);
    if points.is_empty() {
        return None;
    }
    let axes = box_axes(model).unwrap_or(Mat3::IDENTITY);
    let local: Vec<Vec3> = points.iter().map(|&p| axes.transpose() * p).collect();
    let (min, max) = local.iter().fold((local[0], local[0]), |(min, max), &p| {
        (min.min(p), max.max(p))
    });
    let centre = axes * ((min + max) * 0.5);
    let rotation = Quat::from_mat3(&axes).normalize();
    Some(ImportedCollider {
        shape: ShapeDesc::Cuboid {
            half_extents: ((max - min) * 0.5).to_array(),
        },
        transform: Mat4::from_rotation_translation(rotation, centre).to_cols_array_2d(),
    })
}

/// Three perpendicular axes from the directions a mesh's triangles face, if it has two
/// perpendicular ones: a box modelled turned has them, and a box is what `UBX_` promises.
fn box_axes(model: &ModelData) -> Option<Mat3> {
    let palette = space::rest_palette(model);
    let mut normals: Vec<Vec3> = Vec::new();
    for primitive in &model.primitives {
        let positions = space::positions(primitive, &palette);
        for triangle in primitive.mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = triangle.map(|i| positions.get(i as usize).copied());
            let (Some(a), Some(b), Some(c)) = (a, b, c) else {
                continue;
            };
            if let Some(normal) = (b - a).cross(c - a).try_normalize() {
                normals.push(normal);
            }
        }
    }
    let first = *normals.first()?;
    let second = normals
        .iter()
        .copied()
        .find(|n| n.dot(first).abs() < 1e-3)?;
    let third = first.cross(second);
    // Keep the frame as close to the model's axes as the box allows, so a box that is not
    // turned comes out with no rotation: each column takes the model axis it is nearest.
    let mut columns = [first, second, third];
    let mut frame = [Vec3::ZERO; 3];
    for (slot, axis) in [Vec3::X, Vec3::Y, Vec3::Z].iter().enumerate() {
        let (best, _) = columns
            .iter()
            .enumerate()
            .filter(|(_, c)| **c != Vec3::ZERO)
            .max_by(|a, b| a.1.dot(*axis).abs().total_cmp(&b.1.dot(*axis).abs()))?;
        let column = columns[best];
        frame[slot] = if column.dot(*axis) < 0.0 {
            -column
        } else {
            column
        };
        columns[best] = Vec3::ZERO;
    }
    // A right-handed frame, so it is a rotation.
    frame[2] = frame[0].cross(frame[1]);
    Some(Mat3::from_cols(frame[0], frame[1], frame[2]))
}

/// The sphere a `USP_` mesh is: centred on its bounds, reaching its farthest vertex.
fn sphere(model: &ModelData) -> Option<ImportedCollider> {
    let points = points(model);
    let first = *points.first()?;
    let (min, max) = points
        .iter()
        .fold((first, first), |(min, max), &p| (min.min(p), max.max(p)));
    let centre = (min + max) * 0.5;
    let radius = points
        .iter()
        .map(|p| p.distance(centre))
        .fold(0.0f32, f32::max);
    Some(ImportedCollider {
        shape: ShapeDesc::Ball { radius },
        transform: Mat4::from_translation(centre).to_cols_array_2d(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube_at(transform: Mat4) -> ModelData {
        let mut model = ModelData::default();
        model.primitives.push(Primitive::new(
            MeshData::cube(2.0),
            None,
            transform.to_cols_array_2d(),
        ));
        model
    }

    #[test]
    fn a_turned_box_is_found_turned() {
        let turn = Quat::from_rotation_y(0.5);
        let model = cube_at(Mat4::from_rotation_translation(
            turn,
            Vec3::new(1.0, 2.0, 3.0),
        ));
        let collider = oriented_box(&model).unwrap();
        let ShapeDesc::Cuboid { half_extents } = collider.shape else {
            panic!("{:?}", collider.shape);
        };
        for h in half_extents {
            assert!((h - 1.0).abs() < 1e-4, "{half_extents:?}");
        }
        let (_, rotation, translation) =
            Mat4::from_cols_array_2d(&collider.transform).to_scale_rotation_translation();
        assert!(translation.abs_diff_eq(Vec3::new(1.0, 2.0, 3.0), 1e-4));
        // The same turn, or one a quarter turn from it (a box's axes are interchangeable).
        let angle = rotation.angle_between(turn);
        let quarter = std::f32::consts::FRAC_PI_2;
        assert!(
            (angle % quarter).min(quarter - angle % quarter) < 1e-3,
            "{angle}"
        );
    }

    #[test]
    fn an_upright_box_has_no_rotation() {
        let model = cube_at(Mat4::IDENTITY);
        let collider = oriented_box(&model).unwrap();
        let (_, rotation, _) =
            Mat4::from_cols_array_2d(&collider.transform).to_scale_rotation_translation();
        assert!(rotation.abs_diff_eq(Quat::IDENTITY, 1e-5), "{rotation}");
    }

    #[test]
    fn a_sphere_reaches_its_farthest_vertex() {
        let mut model = ModelData::default();
        model.primitives.push(Primitive::new(
            MeshData::sphere(0.5, 16, 8),
            None,
            Mat4::from_translation(Vec3::Y).to_cols_array_2d(),
        ));
        let collider = sphere(&model).unwrap();
        let ShapeDesc::Ball { radius } = collider.shape else {
            panic!();
        };
        assert!((radius - 0.5).abs() < 1e-3, "{radius}");
    }
}
