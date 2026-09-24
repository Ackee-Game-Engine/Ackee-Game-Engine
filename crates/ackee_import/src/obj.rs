//! OBJ sources, with the MTL they name, read through tobj.
//!
//! An OBJ has no units and no up axis. It is taken as metres, Y up, which is what Blender,
//! Maya and most exporters write by default; the import settings' `scale` and `up_axis` are
//! there for the rest. Each object (and each run of faces under one `usemtl`) becomes a
//! primitive named after its object, so the naming conventions apply to OBJ as to FBX. OBJ
//! has no empty nodes, so it carries no sockets.
//!
//! **Normals.** Where a mesh has none, they are generated **smooth with a crease angle**: a
//! vertex takes the area-weighted average of the faces around its position that are within
//! 60 degrees of the face it belongs to. A curved surface comes out smooth and a box keeps its
//! edges, which neither all-flat nor all-smooth normals manage; OBJ's own smoothing groups
//! (`s`) are not passed on by tobj, and the angle stands in for them.
//!
//! **Materials.** `Kd` is the base colour (linear, as Blender writes it) and `map_Kd` its
//! texture; `map_Bump`, `bump` or `norm` the normal map; `Ke` the emission; `d` (or `Tr`)
//! the opacity. The PBR extension — `Pr`, `Pm`, `map_Pr`, `map_Pm` — gives roughness and
//! metallic, packed into one map where they have maps. Without it a material is a dielectric
//! whose roughness comes from `Ns` the way Blender writes it (`Ns = (1 - roughness)² × 1000`).
//!
//! Texture coordinates flip to glTF's top-left origin; vertex colours (the `v x y z r g b`
//! extension) are taken as sRGB and stored linear.

use std::collections::HashMap;
use std::path::Path;

use ackee_asset::{AlphaMode, MaterialData, MeshData, ModelData, Primitive, TextureRef};
use glam::{Mat4, Vec3};

use crate::material_maps::{Images, srgb_to_linear};
use crate::{ImportError, ImportSettings, SourceFormat, SourceModel};

/// Faces meeting at less than this share a normal where the file gives none.
const CREASE_DEGREES: f32 = 60.0;

pub(crate) fn read(path: &Path, _settings: &ImportSettings) -> Result<SourceModel, ImportError> {
    let options = tobj::LoadOptions {
        triangulate: true,
        single_index: true,
        ignore_points: true,
        ignore_lines: true,
    };
    let (objects, materials) = tobj::load_obj(path, &options)
        .map_err(|error| ImportError::source(path, format!("not an OBJ tobj can read: {error}")))?;
    let mut warnings = Vec::new();
    let materials = match materials {
        Ok(materials) => materials,
        Err(error) => {
            // tobj reports an OBJ that names no MTL the same way as one whose MTL is missing;
            // only the second is worth a line.
            if names_mtl(path) {
                warnings.push(format!(
                    "the MTL the OBJ names could not be read ({error}); its meshes keep the \
                     default material"
                ));
            }
            Vec::new()
        }
    };
    let mut images = Images::new(path);
    let mut model = ModelData {
        materials: materials
            .iter()
            .map(|material| convert_material(material, &mut images))
            .collect(),
        ..Default::default()
    };
    for object in &objects {
        let Some(mesh) = convert_mesh(&object.mesh) else {
            continue;
        };
        let material = object
            .mesh
            .material_id
            .filter(|&id| id < model.materials.len());
        let mut primitive = Primitive::new(mesh, material, Mat4::IDENTITY.to_cols_array_2d());
        primitive.name = Some(object.name.clone());
        model.primitives.push(primitive);
    }
    if model.primitives.is_empty() {
        return Err(ImportError::source(path, "the OBJ has no faces"));
    }
    warnings.append(&mut images.warnings);
    crate::material_maps::finish(images, &mut model);
    Ok(SourceModel {
        format: SourceFormat::Obj,
        model,
        lods: Vec::new(),
        collision: Vec::new(),
        sockets: Vec::new(),
        warnings,
        copy_as_is: false,
    })
}

/// Whether the OBJ has an `mtllib` line.
fn names_mtl(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|text| {
        text.lines()
            .any(|line| line.trim_start().starts_with("mtllib"))
    })
}

fn convert_mesh(mesh: &tobj::Mesh) -> Option<MeshData> {
    if mesh.indices.len() < 3 {
        return None;
    }
    let count = mesh.positions.len() / 3;
    let positions: Vec<[f32; 3]> = mesh
        .positions
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| [p[0], p[1], p[2]])
        .collect();
    let uvs: Vec<[f32; 2]> = if mesh.texcoords.len() == count * 2 {
        mesh.texcoords
            .as_chunks::<2>()
            .0
            .iter()
            .map(|uv| [uv[0], 1.0 - uv[1]])
            .collect()
    } else {
        Vec::new()
    };
    let colors: Vec<[f32; 4]> = if mesh.vertex_color.len() == count * 3 {
        mesh.vertex_color
            .as_chunks::<3>()
            .0
            .iter()
            .map(|c| {
                [
                    srgb_to_linear(c[0]),
                    srgb_to_linear(c[1]),
                    srgb_to_linear(c[2]),
                    1.0,
                ]
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut out = MeshData {
        positions,
        uvs,
        colors,
        indices: mesh.indices.clone(),
        ..Default::default()
    };
    if mesh.normals.len() == count * 3 {
        out.normals = mesh
            .normals
            .as_chunks::<3>()
            .0
            .iter()
            .map(|n| Vec3::from_array(*n).normalize_or_zero().to_array())
            .collect();
    } else {
        creased_normals(&mut out, CREASE_DEGREES);
    }
    Some(out)
}

/// Normals for a mesh that has none: each corner takes the area-weighted normal of the faces
/// at its position within `crease` degrees of its own face. Corners of one vertex that come
/// out different are split into their own vertices, so a hard edge stays hard.
pub(crate) fn creased_normals(mesh: &mut MeshData, crease: f32) {
    let cos_crease = crease.to_radians().cos();
    let triangles: Vec<[u32; 3]> = mesh.indices.as_chunks::<3>().0.to_vec();
    // Area-weighted face normals (the cross product's length is twice the area).
    let faces: Vec<Vec3> = triangles
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| Vec3::from(mesh.positions[i as usize]));
            (b - a).cross(c - a)
        })
        .collect();
    // The faces around each position, welded by exact bits.
    let key = |i: u32| mesh.positions[i as usize].map(|f| (f + 0.0).to_bits());
    let mut around: HashMap<[u32; 3], Vec<usize>> = HashMap::new();
    for (face, triangle) in triangles.iter().enumerate() {
        for &corner in triangle {
            around.entry(key(corner)).or_default().push(face);
        }
    }
    let source = mesh.clone();
    let mut out = MeshData {
        indices: Vec::with_capacity(mesh.indices.len()),
        ..Default::default()
    };
    let mut made: HashMap<(u32, [u32; 3]), u32> = HashMap::new();
    for (face, triangle) in triangles.iter().enumerate() {
        let own = faces[face].normalize_or_zero();
        for &corner in triangle {
            let mut sum = Vec3::ZERO;
            for &other in &around[&key(corner)] {
                if faces[other].normalize_or_zero().dot(own) >= cos_crease {
                    sum += faces[other];
                }
            }
            let normal = sum.normalize_or(own);
            let bits = normal.to_array().map(|f| (f + 0.0).to_bits());
            let next = out.positions.len() as u32;
            let index = *made.entry((corner, bits)).or_insert_with(|| {
                let i = corner as usize;
                out.positions.push(source.positions[i]);
                out.normals.push(normal.to_array());
                if let Some(uv) = source.uvs.get(i) {
                    out.uvs.push(*uv);
                }
                if let Some(color) = source.colors.get(i) {
                    out.colors.push(*color);
                }
                next
            });
            out.indices.push(index);
        }
    }
    *mesh = out;
}

fn convert_material(material: &tobj::Material, images: &mut Images) -> MaterialData {
    let param = |key: &str| material.unknown_param.get(key).map(|v| v.trim());
    let number =
        |key: &str| param(key).and_then(|v| v.split_whitespace().next()?.parse::<f32>().ok());
    let mut texture = |file: Option<&str>| -> Option<TextureRef> {
        let file = file_of(file?)?;
        images.file(&[file])
    };
    let diffuse = material.diffuse.unwrap_or([0.8; 3]);
    let opacity = material
        .dissolve
        .or_else(|| number("Tr").map(|t| 1.0 - t))
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    let mut out = MaterialData {
        name: Some(material.name.clone()),
        base_color_factor: [diffuse[0], diffuse[1], diffuse[2], opacity],
        metallic_factor: 0.0,
        ..Default::default()
    };
    out.base_color_texture = texture(material.diffuse_texture.as_deref());
    out.normal_texture = texture(material.normal_texture.as_deref().or(param("norm")));
    let emission = material.emissive.unwrap_or([0.0; 3]);
    out.emissive_texture = texture(param("map_Ke"));
    out.emissive_factor = if out.emissive_texture.is_some() && emission == [0.0; 3] {
        [1.0; 3]
    } else {
        emission
    };
    let rough_map = texture(param("map_Pr"));
    let metal_map = texture(param("map_Pm"));
    out.roughness_factor = match (rough_map, number("Pr"), material.shininess) {
        (Some(_), _, _) => 1.0,
        (None, Some(roughness), _) => roughness.clamp(0.0, 1.0),
        (None, None, Some(ns)) => roughness_from_ns(ns),
        (None, None, None) => 1.0,
    };
    out.metallic_factor = match (metal_map, number("Pm")) {
        (Some(_), _) => 1.0,
        (None, Some(metallic)) => metallic.clamp(0.0, 1.0),
        (None, None) => 0.0,
    };
    out.metallic_roughness_texture = images.metal_rough(metal_map, rough_map, false);
    if opacity < 1.0 {
        out.alpha_mode = AlphaMode::Blend;
    }
    out
}

/// The file an MTL map line names, after any options (`-bm 0.5 normal.png`): the text past
/// the last option and its values. A name with spaces survives where it follows no options.
fn file_of(line: &str) -> Option<&str> {
    let line = line.trim();
    if !line.starts_with('-') {
        return (!line.is_empty()).then_some(line);
    }
    line.split_whitespace().last()
}

/// Blender writes `Ns = (1 - roughness)² × 1000`; this reads it back.
fn roughness_from_ns(ns: f32) -> f32 {
    if !ns.is_finite() {
        return 1.0;
    }
    (1.0 - (ns.clamp(0.0, 1000.0) / 1000.0).sqrt()).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_lines_lose_their_options() {
        assert_eq!(file_of("wood grain.png"), Some("wood grain.png"));
        assert_eq!(file_of("-bm 0.5 normal.png"), Some("normal.png"));
        assert_eq!(file_of("  "), None);
    }

    #[test]
    fn ns_reads_back_blenders_roughness() {
        assert!((roughness_from_ns(250.0) - 0.5).abs() < 1e-6);
        assert_eq!(roughness_from_ns(0.0), 1.0);
        assert_eq!(roughness_from_ns(1000.0), 0.0);
    }

    #[test]
    fn a_cube_keeps_its_edges_and_a_fan_is_smooth() {
        let mut cube = MeshData::cube(1.0);
        cube.normals.clear();
        cube.tangents.clear();
        creased_normals(&mut cube, CREASE_DEGREES);
        // Every normal is one of the six face normals.
        for n in &cube.normals {
            let axis = n.iter().filter(|c| c.abs() > 0.999).count();
            assert_eq!(axis, 1, "{n:?}");
        }
        // A shallow fan: every face within the crease, so the centre is shared.
        let mut fan = MeshData {
            positions: vec![
                [0.0, 0.1, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                [-1.0, 0.0, 0.0],
            ],
            indices: vec![0, 2, 1, 0, 3, 2],
            ..Default::default()
        };
        creased_normals(&mut fan, CREASE_DEGREES);
        assert_eq!(fan.positions.len(), 4);
    }
}
