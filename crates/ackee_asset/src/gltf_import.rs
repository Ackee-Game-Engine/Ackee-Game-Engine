//! glTF 2.0 import (`.gltf` with embedded or external buffers, and `.glb`).

use std::path::Path;

use gltf::image::Format;

use crate::AssetError;
use crate::mesh::{ImageData, MaterialData, MeshData, ModelData, Primitive};

/// Loads every triangle primitive of the default scene, with materials and images.
pub fn load_gltf(path: impl AsRef<Path>) -> Result<ModelData, AssetError> {
    let path = path.as_ref();
    let (document, buffers, images) = gltf::import(path).map_err(|source| AssetError::Gltf {
        path: path.to_owned(),
        source,
    })?;

    let mut model = ModelData {
        images: images
            .into_iter()
            .map(|image| convert_image(path, image))
            .collect::<Result<_, _>>()?,
        materials: document.materials().map(convert_material).collect(),
        primitives: Vec::new(),
    };

    let scene = document
        .default_scene()
        .or_else(|| document.scenes().next());
    let Some(scene) = scene else {
        return Ok(model);
    };
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    for node in scene.nodes() {
        visit_node(path, &node, identity, &buffers, &mut model)?;
    }
    Ok(model)
}

fn visit_node(
    path: &Path,
    node: &gltf::Node<'_>,
    parent: [[f32; 4]; 4],
    buffers: &[gltf::buffer::Data],
    model: &mut ModelData,
) -> Result<(), AssetError> {
    let transform = mul_mat4(parent, node.transform().matrix());
    if let Some(mesh) = node.mesh() {
        for primitive in mesh.primitives() {
            if primitive.mode() != gltf::mesh::Mode::Triangles {
                return Err(AssetError::Unsupported {
                    path: path.to_owned(),
                    reason: format!(
                        "primitive mode {:?} (only triangles are supported)",
                        primitive.mode()
                    ),
                });
            }
            let reader =
                primitive.reader(|buffer| buffers.get(buffer.index()).map(|data| &data.0[..]));
            let positions: Vec<[f32; 3]> = reader
                .read_positions()
                .ok_or_else(|| AssetError::Unsupported {
                    path: path.to_owned(),
                    reason: "primitive has no POSITION attribute".into(),
                })?
                .collect();
            let vertex_count = positions.len();
            let indices: Vec<u32> = match reader.read_indices() {
                Some(indices) => indices.into_u32().collect(),
                None => (0..vertex_count as u32).collect(),
            };
            let normals = match reader.read_normals() {
                Some(normals) => normals.collect(),
                None => flat_normals(&positions, &indices),
            };
            let uvs = match reader.read_tex_coords(0) {
                Some(uvs) => uvs.into_f32().collect(),
                None => vec![[0.0, 0.0]; vertex_count],
            };
            model.primitives.push(Primitive {
                mesh: MeshData {
                    positions,
                    normals,
                    uvs,
                    indices,
                },
                material: primitive.material().index(),
                transform,
            });
        }
    }
    for child in node.children() {
        visit_node(path, &child, transform, buffers, model)?;
    }
    Ok(())
}

fn convert_material(material: gltf::Material<'_>) -> MaterialData {
    let pbr = material.pbr_metallic_roughness();
    MaterialData {
        name: material.name().map(str::to_owned),
        base_color_factor: pbr.base_color_factor(),
        base_color_texture: pbr
            .base_color_texture()
            .map(|info| info.texture().source().index()),
    }
}

fn convert_image(path: &Path, image: gltf::image::Data) -> Result<ImageData, AssetError> {
    let pixels = (image.width * image.height) as usize;
    let rgba8 = match image.format {
        Format::R8G8B8A8 => image.pixels,
        Format::R8G8B8 => image
            .pixels
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        Format::R8G8 => image
            .pixels
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        Format::R8 => image.pixels.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        other => {
            return Err(AssetError::Unsupported {
                path: path.to_owned(),
                reason: format!("image format {other:?}"),
            });
        }
    };
    debug_assert_eq!(rgba8.len(), pixels * 4);
    Ok(ImageData {
        width: image.width,
        height: image.height,
        rgba8,
    })
}

fn flat_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut normals = vec![[0.0; 3]; positions.len()];
    for tri in indices.as_chunks::<3>().0 {
        let [a, b, c] = [0, 1, 2].map(|i| positions[tri[i] as usize]);
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        for &i in tri {
            let v = &mut normals[i as usize];
            (0..3).for_each(|k| v[k] += n[k]);
        }
    }
    for n in &mut normals {
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if len > 0.0 {
            n.iter_mut().for_each(|v| *v /= len);
        }
    }
    normals
}

/// Column-major 4x4 multiply: `a * b`.
fn mul_mat4(a: [[f32; 4]; 4], b: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
    std::array::from_fn(|col| {
        std::array::from_fn(|row| (0..4).map(|k| a[k][row] * b[col][k]).sum())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mat4_multiply_composes_translations() {
        let t = |x: f32| {
            [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [x, 0.0, 0.0, 1.0],
            ]
        };
        assert_eq!(mul_mat4(t(1.0), t(2.0))[3][0], 3.0);
    }
}
