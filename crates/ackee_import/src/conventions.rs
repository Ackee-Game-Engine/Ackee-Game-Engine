//! Studio naming conventions (Unreal's), applied to every source format.
//!
//! - A mesh named `UCX_…` is a convex collision hull, `UBX_…` a box and `USP_…` a sphere.
//!   They are taken out of the model: they are never drawn.
//! - Meshes named `…_LOD0` to `…_LODn` are levels of detail. Level 0 stays the model, and the
//!   coarser levels become models of their own.
//! - A node named `SOCKET_…` is an attachment point. Below a bone of a skinned model it is a
//!   weightless joint of the skeleton, which is what a socket is to the animation system;
//!   anywhere else it is recorded by name and transform, since a static model has no
//!   skeleton to carry it.
//!
//! The prefixes and the suffix are matched without regard to case, as exporters differ.
//! Names are the primitives' — an FBX's node names, an OBJ's object names, a glTF's mesh
//! names — so a mesh with several materials is one collider or one level, not several.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_asset::{MaterialData, ModelData, Primitive, TextureRef};
use glam::Mat4;
use serde_json::Value;

use crate::{ColliderKind, ImportedSocket, SourceModel};

/// The collision prefixes and what each makes.
pub const COLLISION_PREFIXES: [(&str, ColliderKind); 3] = [
    ("UCX_", ColliderKind::Convex),
    ("UBX_", ColliderKind::Box),
    ("USP_", ColliderKind::Sphere),
];

/// The prefix of a socket node.
pub const SOCKET_PREFIX: &str = "SOCKET_";

fn strip_prefix_ignore_case<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    let head = name.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &name[prefix.len()..])
}

/// Which kind of collision a mesh's name makes it, if any.
pub fn collider_kind(name: &str) -> Option<ColliderKind> {
    COLLISION_PREFIXES
        .iter()
        .find(|(prefix, _)| strip_prefix_ignore_case(name, prefix).is_some())
        .map(|&(_, kind)| kind)
}

/// The level of detail a mesh's name gives it (`Rock_LOD2` is 2), if any.
pub fn lod_level(name: &str) -> Option<u32> {
    let head = name.trim_end_matches(|c: char| c.is_ascii_digit());
    if head.len() == name.len() {
        return None;
    }
    let suffix = head.get(head.len().checked_sub(4)?..)?;
    if !suffix.eq_ignore_ascii_case("_LOD") {
        return None;
    }
    name[head.len()..].parse().ok()
}

/// A socket's name without its prefix, for a node named `SOCKET_…`.
pub fn socket_name(name: &str) -> Option<&str> {
    strip_prefix_ignore_case(name, SOCKET_PREFIX).filter(|rest| !rest.is_empty())
}

/// Takes the collision meshes and the coarser levels out of the model.
pub(crate) fn apply(source: &mut SourceModel) {
    let name_of = |p: &Primitive| p.name.clone().unwrap_or_default();

    // Collision: one entry per name, in the order the names first appear, baked into the
    // model's frame (a collision mesh under a bone takes the bone's rest pose) and stripped of
    // everything but its triangles.
    let palette = crate::space::rest_palette(&source.model);
    let mut collision: Vec<(String, ColliderKind, ModelData)> = Vec::new();
    for primitive in &source.model.primitives {
        let name = name_of(primitive);
        let Some(kind) = collider_kind(&name) else {
            continue;
        };
        let mesh = crate::space::baked(primitive, &palette);
        let mut baked = Primitive::new(mesh, None, Mat4::IDENTITY.to_cols_array_2d());
        baked.name = Some(name.clone());
        match collision.iter_mut().find(|(n, _, _)| *n == name) {
            Some((_, _, model)) => model.primitives.push(baked),
            None => {
                let model = ModelData {
                    primitives: vec![baked],
                    ..Default::default()
                };
                collision.push((name, kind, model));
            }
        }
    }

    // Levels: level 0 stays, the rest are grouped by number, finest first.
    let mut levels: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (index, primitive) in source.model.primitives.iter().enumerate() {
        let name = name_of(primitive);
        if collider_kind(&name).is_some() {
            continue;
        }
        if let Some(level) = lod_level(&name)
            && level > 0
        {
            levels.entry(level).or_default().push(index);
        }
    }
    let lods: Vec<ModelData> = levels
        .values()
        .map(|primitives| extract(&source.model, primitives))
        .collect();

    if collision.is_empty() && lods.is_empty() {
        return;
    }
    source.model.primitives.retain(|primitive| {
        let name = name_of(primitive);
        collider_kind(&name).is_none() && lod_level(&name).is_none_or(|level| level == 0)
    });
    source.lods = lods;
    source.collision = collision
        .into_iter()
        .map(|(_, kind, model)| (kind, model))
        .collect();
    // The model is no longer the file.
    source.copy_as_is = false;
}

/// A model of some of `model`'s primitives, with the materials and images they use and the
/// skeleton they are bound to.
pub(crate) fn extract(model: &ModelData, primitives: &[usize]) -> ModelData {
    let mut out = ModelData {
        skeleton: model.skeleton.clone(),
        morph_names: model.morph_names.clone(),
        morph_defaults: model.morph_defaults.clone(),
        variants: model.variants.clone(),
        copyright: model.copyright.clone(),
        ..Default::default()
    };
    let mut material_map: BTreeMap<usize, usize> = BTreeMap::new();
    let mut image_map: BTreeMap<usize, usize> = BTreeMap::new();
    let mut remap_material = |index: usize, out: &mut ModelData| -> usize {
        if let Some(&mapped) = material_map.get(&index) {
            return mapped;
        }
        let mut material: MaterialData = model.materials[index].clone();
        let mut remap_texture = |texture: &mut Option<TextureRef>| {
            if let Some(texture) = texture {
                let mapped = *image_map.entry(texture.image).or_insert_with(|| {
                    out.images.push(model.images[texture.image].clone());
                    out.images.len() - 1
                });
                texture.image = mapped;
            }
        };
        remap_texture(&mut material.base_color_texture);
        remap_texture(&mut material.metallic_roughness_texture);
        remap_texture(&mut material.normal_texture);
        remap_texture(&mut material.occlusion_texture);
        remap_texture(&mut material.emissive_texture);
        remap_texture(&mut material.clearcoat_texture);
        remap_texture(&mut material.sheen_texture);
        remap_texture(&mut material.layer_texture);
        out.materials.push(material);
        let mapped = out.materials.len() - 1;
        material_map.insert(index, mapped);
        mapped
    };
    for &index in primitives {
        let mut primitive = model.primitives[index].clone();
        primitive.material = primitive
            .material
            .filter(|&m| m < model.materials.len())
            .map(|m| remap_material(m, &mut out));
        for (_, material) in &mut primitive.variant_materials {
            if *material < model.materials.len() {
                *material = remap_material(*material, &mut out);
            }
        }
        out.primitives.push(primitive);
    }
    out
}

/// The `SOCKET_` nodes of a glTF that the importer did not keep as joints, with their
/// transforms in the model's frame. The glTF importer only keeps the nodes it draws or
/// animates, so an empty socket node is read from the document here.
pub(crate) fn gltf_sockets(path: &Path, source: &mut SourceModel) {
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    let Some(json) = gltf_json(&bytes) else {
        return;
    };
    let Some(nodes) = json.get("nodes").and_then(Value::as_array) else {
        return;
    };
    let joints: Vec<&str> = source
        .model
        .skeleton
        .iter()
        .flat_map(|s| s.joints.iter().map(|j| j.name.as_str()))
        .collect();
    let scene = json.get("scene").and_then(Value::as_u64).unwrap_or(0) as usize;
    let roots: Vec<usize> = json
        .get("scenes")
        .and_then(|scenes| scenes.get(scene))
        .and_then(|scene| scene.get("nodes"))
        .and_then(Value::as_array)
        .map(|roots| {
            roots
                .iter()
                .filter_map(Value::as_u64)
                .map(|i| i as usize)
                .collect()
        })
        .unwrap_or_default();
    let mut stack: Vec<(usize, Mat4, usize)> = roots
        .into_iter()
        .rev()
        .map(|i| (i, Mat4::IDENTITY, 0))
        .collect();
    while let Some((index, parent, depth)) = stack.pop() {
        // A malformed file could name a node twice in its own subtree.
        if depth > nodes.len() {
            break;
        }
        let Some(node) = nodes.get(index) else {
            continue;
        };
        let world = parent * node_matrix(node);
        if let Some(name) = node.get("name").and_then(Value::as_str)
            && let Some(socket) = socket_name(name)
            && !joints.contains(&name)
        {
            source.sockets.push(ImportedSocket {
                name: socket.to_owned(),
                transform: world.to_cols_array_2d(),
            });
        }
        if let Some(children) = node.get("children").and_then(Value::as_array) {
            for child in children.iter().rev().filter_map(Value::as_u64) {
                stack.push((child as usize, world, depth + 1));
            }
        }
    }
}

fn gltf_json(bytes: &[u8]) -> Option<Value> {
    let text = if bytes.starts_with(b"glTF") {
        let length = u32::from_le_bytes(bytes.get(12..16)?.try_into().ok()?) as usize;
        bytes.get(20..20 + length)?
    } else {
        bytes
    };
    serde_json::from_slice(text).ok()
}

fn node_matrix(node: &Value) -> Mat4 {
    let floats = |key: &str| -> Option<Vec<f32>> {
        node.get(key)?
            .as_array()?
            .iter()
            .map(|v| v.as_f64().map(|f| f as f32))
            .collect()
    };
    if let Some(m) = floats("matrix").filter(|m| m.len() == 16) {
        return Mat4::from_cols_slice(&m);
    }
    let translation = floats("translation")
        .filter(|t| t.len() == 3)
        .map_or(glam::Vec3::ZERO, |t| glam::Vec3::from_slice(&t));
    let rotation = floats("rotation")
        .filter(|r| r.len() == 4)
        .map_or(glam::Quat::IDENTITY, |r| glam::Quat::from_slice(&r));
    let scale = floats("scale")
        .filter(|s| s.len() == 3)
        .map_or(glam::Vec3::ONE, |s| glam::Vec3::from_slice(&s));
    Mat4::from_scale_rotation_translation(scale, rotation, translation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(collider_kind("UCX_Rock_00"), Some(ColliderKind::Convex));
        assert_eq!(collider_kind("ubx_crate"), Some(ColliderKind::Box));
        assert_eq!(collider_kind("USP_Ball"), Some(ColliderKind::Sphere));
        assert_eq!(collider_kind("Rock"), None);
        assert_eq!(lod_level("Rock_LOD0"), Some(0));
        assert_eq!(lod_level("Rock_lod12"), Some(12));
        assert_eq!(lod_level("Rock_LOD"), None);
        assert_eq!(lod_level("RockLOD1"), None);
        assert_eq!(lod_level("LOD1"), None);
        assert_eq!(socket_name("SOCKET_Muzzle"), Some("Muzzle"));
        assert_eq!(socket_name("Socket_grip"), Some("grip"));
        assert_eq!(socket_name("SOCKET_"), None);
        assert_eq!(socket_name("Muzzle"), None);
    }
}
