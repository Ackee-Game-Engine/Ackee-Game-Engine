//! Building a model's cluster DAG: the bridge from an imported [`ModelData`] to
//! [`ackee_geometry`].
//!
//! `ackee_geometry` knows nothing about glTF, materials or textures — it takes a triangle list
//! over a flat vertex array and gives back a DAG. This is where a model becomes that: every
//! primitive placed by its node transform, given the vertex layout the geometry arena uses, and
//! handed over with the material it is drawn with.
//!
//! One asset, every primitive. A model drawn as virtual geometry is *one* streamed mesh however
//! many primitives its file has, because the cut the GPU picks is over the whole surface: a
//! statue whose plinth is a separate primitive should not have two independent levels of detail
//! popping against each other. Materials keep them apart inside the DAG
//! ([`ackee_geometry::dag`]), which is all the separation a draw needs.

use ackee_geometry::displace::{Displacement, displace};
use ackee_geometry::{Mesh, Part, Vertex, VirtualGeometry};
use glam::{Mat4, Vec2, Vec3};

use crate::mesh::{ImageData, MeshData, ModelData, Primitive};

/// Builds the cluster DAG over every static primitive of a model, or `None` when it has none:
/// an empty file, or one that is entirely skinned.
///
/// Skinned primitives are left out for the same reason they get no meshlets: their vertices are
/// posed by a skeleton, so a cluster's bounding sphere would describe the rest pose and its
/// error would be measured against a shape the animation had moved.
pub fn build(model: &ModelData) -> Option<VirtualGeometry> {
    let parts: Vec<Part> = model
        .primitives
        .iter()
        .filter(|primitive| !primitive.mesh.is_skinned())
        .map(|primitive| Part {
            mesh: placed(
                &primitive.mesh,
                Mat4::from_cols_array_2d(&primitive.transform),
            ),
            material: primitive.material.unwrap_or(0) as u32,
        })
        .collect();
    ackee_geometry::build(&parts)
}

/// [`build`] with displacement baked into the triangles first (Phase 86f, ADR 0122): every
/// static primitive subdivided and pushed along its normal by `height`'s red channel at its
/// first UV set (`ackee_geometry::displace`), so the DAG draws the relief as geometry -- real
/// silhouettes and self-occlusion -- for what parallax costs, measured on the island's rock.
/// The displacement's scale and edge length are in the model's own units, after its node
/// transforms.
pub fn build_displaced(
    model: &ModelData,
    displacement: &Displacement,
    height: &ImageData,
) -> Option<VirtualGeometry> {
    let parts: Vec<Part> = model
        .primitives
        .iter()
        .filter(|primitive| !primitive.mesh.is_skinned())
        .map(|primitive| Part {
            mesh: displace(
                &placed(
                    &primitive.mesh,
                    Mat4::from_cols_array_2d(&primitive.transform),
                ),
                displacement,
                |uv| sample_height(height, uv),
            ),
            material: primitive.material.unwrap_or(0) as u32,
        })
        .collect();
    ackee_geometry::build(&parts)
}

/// A height map's red channel at a UV, filtered bilinearly and wrapped, 0 to 1.
pub fn sample_height(height: &ImageData, uv: Vec2) -> f32 {
    if height.width == 0 || height.height == 0 {
        return 0.5;
    }
    let (w, h) = (height.width as f32, height.height as f32);
    let x = (uv.x * w - 0.5).rem_euclid(w);
    let y = (uv.y * h - 0.5).rem_euclid(h);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let at = |x: f32, y: f32| {
        let (x, y) = (x as u32 % height.width, y as u32 % height.height);
        f32::from(height.pixel(x, y)[0]) / 255.0
    };
    let top = at(x0, y0) * (1.0 - fx) + at(x0 + 1.0, y0) * fx;
    let bottom = at(x0, y0 + 1.0) * (1.0 - fx) + at(x0 + 1.0, y0 + 1.0) * fx;
    top * (1.0 - fy) + bottom * fy
}

/// The proxy: a cut of the DAG as an ordinary model, for everything that cannot walk one.
///
/// Physics, the light bake, the editor's picking, a ray's acceleration structure and a
/// Downlevel GPU all want the same thing — the model at a detail a machine holds all of — and
/// they all want it as a mesh rather than as a cluster DAG. So it is cooked once, beside the
/// asset, at [`ackee_geometry::PROXY_ERROR`].
///
/// The materials come from the model it was built from, so a proxy shades like the model does.
/// It is one primitive: a cut is one surface, and the material indices are the DAG's, which the
/// proxy has no way to carry per triangle.
pub fn proxy(model: &ModelData, dag: &VirtualGeometry) -> ModelData {
    let cut = dag.cut_mesh(ackee_geometry::PROXY_ERROR);
    let mut mesh = MeshData {
        positions: cut.vertices.iter().map(|v| v.position).collect(),
        normals: cut.vertices.iter().map(|v| v.normal).collect(),
        tangents: cut.vertices.iter().map(|v| v.tangent).collect(),
        uvs: cut.vertices.iter().map(|v| v.uv).collect(),
        uvs1: cut.vertices.iter().map(|v| v.uv1).collect(),
        indices: cut.indices,
        ..Default::default()
    };
    mesh.build_meshlets();
    ModelData {
        primitives: vec![Primitive::new(
            mesh,
            model.primitives.first().and_then(|p| p.material),
            Mat4::IDENTITY.to_cols_array_2d(),
        )],
        materials: model.materials.clone(),
        images: model.images.clone(),
        copyright: model.copyright.clone(),
        ..Default::default()
    }
}

/// One primitive as a [`Mesh`] in the model's own space.
///
/// The transform is applied here rather than at draw time because the DAG is one surface: two
/// primitives that meet in model space have to meet in the builder too, or their shared edge is
/// a boundary in neither and the grouping never joins them.
fn placed(mesh: &MeshData, transform: Mat4) -> Mesh {
    // Normals and tangents are directions, so they take the inverse transpose; a uniform scale
    // makes that the rotation, and a non-uniform one is why it is not simply the matrix.
    let directions = Mat4::from_mat3(glam::Mat3::from_mat4(transform).inverse().transpose());
    let vertices = (0..mesh.positions.len())
        .map(|at| {
            let position = transform.transform_point3(Vec3::from(mesh.positions[at]));
            let normal = mesh
                .normals
                .get(at)
                .map(|&n| {
                    directions
                        .transform_vector3(Vec3::from(n))
                        .normalize_or(Vec3::Y)
                })
                .unwrap_or(Vec3::Y);
            // An imported mesh without tangents gets them generated on the way to the GPU; a
            // cluster page holds whatever the mesh had, and a placeholder along X is what the
            // vertex path would have used too.
            let tangent = mesh
                .tangents
                .get(at)
                .copied()
                .unwrap_or([1.0, 0.0, 0.0, 1.0]);
            let direction = directions
                .transform_vector3(Vec3::new(tangent[0], tangent[1], tangent[2]))
                .normalize_or(Vec3::X);
            Vertex {
                position: position.to_array(),
                normal: normal.to_array(),
                uv: mesh.uvs.get(at).copied().unwrap_or([0.0, 0.0]),
                tangent: [direction.x, direction.y, direction.z, tangent[3]],
                uv1: mesh.uvs1.get(at).copied().unwrap_or([0.0, 0.0]),
            }
        })
        .collect();
    Mesh {
        vertices,
        indices: mesh.indices.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Primitive;

    /// A displaced model's DAG holds the subdivided triangles, and its bounds have grown by the
    /// relief: a flat plane under a height of one all over rises by half the scale.
    #[test]
    fn a_displaced_model_clusters_its_relief() {
        let plane = ModelData {
            primitives: vec![Primitive::new(
                MeshData::plane(2.0, 1.0),
                Some(0),
                Mat4::IDENTITY.to_cols_array_2d(),
            )],
            ..Default::default()
        };
        let white = ImageData {
            width: 2,
            height: 2,
            rgba8: vec![255; 16],
        };
        let settings = Displacement {
            max_edge: 0.1,
            max_levels: 6,
            scale: 0.4,
        };
        let flat = build(&plane).expect("a DAG");
        let raised = build_displaced(&plane, &settings, &white).expect("a DAG");
        assert!(raised.source_triangles > flat.source_triangles * 100);
        assert!(
            (raised.bounds_max[1] - 0.2).abs() < 1e-4,
            "{:?}",
            raised.bounds_max
        );
        assert!((sample_height(&white, Vec2::new(0.3, 0.7)) - 1.0).abs() < 1e-6);
    }

    /// A sphere of enough triangles to need several levels.
    fn model(primitives: usize) -> ModelData {
        ModelData {
            primitives: (0..primitives)
                .map(|at| {
                    Primitive::new(
                        MeshData::sphere(1.0, 64, 48),
                        Some(at),
                        Mat4::from_translation(Vec3::X * at as f32 * 4.0).to_cols_array_2d(),
                    )
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_model_becomes_a_dag_in_its_own_space() {
        let model = model(1);
        let dag = build(&model).expect("a DAG");
        assert!(dag.levels > 3, "{} levels", dag.levels);
        assert_eq!(
            dag.source_triangles as usize,
            model.primitives[0].mesh.indices.len() / 3
        );
        // The sphere is radius 1 at the origin, so its bounds are near the unit box.
        for axis in 0..3 {
            assert!(
                (dag.bounds_min[axis] + 1.0).abs() < 0.05,
                "{:?}",
                dag.bounds_min
            );
            assert!(
                (dag.bounds_max[axis] - 1.0).abs() < 0.05,
                "{:?}",
                dag.bounds_max
            );
        }
    }

    /// Every primitive is in the DAG, placed by its node transform: a model whose parts sit
    /// four metres apart comes out spanning them, not stacked at the origin.
    #[test]
    fn every_primitive_is_placed_and_keeps_its_material() {
        let dag = build(&model(3)).expect("a DAG");
        assert_eq!(dag.materials, 3);
        assert!(dag.bounds_max[0] > 8.0, "{:?}", dag.bounds_max);
        for material in 0..3 {
            assert!(
                dag.clusters.iter().any(|c| c.material == material),
                "material {material} has no clusters"
            );
        }
    }

    #[test]
    fn skinned_primitives_stay_on_the_vertex_path() {
        let mut model = model(1);
        let mesh = &mut model.primitives[0].mesh;
        mesh.joints = vec![[0; 4]; mesh.positions.len()];
        mesh.weights = vec![[1.0, 0.0, 0.0, 0.0]; mesh.positions.len()];
        assert!(build(&model).is_none());
    }

    /// The proxy is the same model at a coarser detail, with the materials it shades with.
    #[test]
    fn the_proxy_is_one_mesh_of_the_model() {
        let model = model(1);
        let dag = build(&model).expect("a DAG");
        let proxy = proxy(&model, &dag);
        assert_eq!(proxy.primitives.len(), 1);
        assert_eq!(proxy.materials.len(), model.materials.len());
        let mesh = &proxy.primitives[0].mesh;
        assert!(!mesh.indices.is_empty());
        assert!(
            mesh.indices.len() / 3 < model.primitives[0].mesh.indices.len() / 3,
            "the proxy is no coarser than the model"
        );
        assert!(
            mesh.meshlets.is_some(),
            "the proxy is drawn by the vertex path and culled like any other mesh"
        );
        assert_eq!(mesh.normals.len(), mesh.positions.len());
    }

    #[test]
    fn a_model_with_nothing_in_it_is_not_an_error() {
        assert!(build(&ModelData::default()).is_none());
    }
}
