//! glTF 2.0 import (`.gltf` with embedded or external buffers, and `.glb`).
//!
//! A character file is more than one skinned mesh: a body, eyes, lashes and clothes, each
//! its own skin over the same armature, with things parented to bones and fifty-two morph
//! targets on the face. The importer keeps all of it. Every skin is merged into one
//! [`Skeleton`]; the nodes below joints come along as weightless joints, which is what a
//! socket is; a mesh parented to a bone is bound rigidly to it; and a file whose nodes are
//! animated without any skin gets a skeleton of its nodes, so a door or a turret imports
//! with its clips instead of without them.

use std::collections::HashMap;
use std::path::Path;

use gltf::image::Format;

use glam::{Mat4, Quat, Vec3};

use crate::AssetError;
use crate::animation::{
    AnimationClip, Channel, Joint, JointPose, Keyframes, MAX_JOINTS, MorphChannel, Skeleton,
};
use crate::mesh::{
    AlphaMode, ImageData, MaterialData, MeshData, ModelData, MorphTarget, Primitive, TextureRef,
};

/// Loads every triangle primitive of the default scene, with materials and images.
///
/// Files in a mounted pack are usually cooked models (see [`crate::cooked`]); a packed `.glb`
/// or self-contained `.gltf` also works.
pub fn load_gltf(path: impl AsRef<Path>) -> Result<ModelData, AssetError> {
    load(path.as_ref(), false).map(|(model, _)| model)
}

/// [`load_gltf`], leaving unread the images a loose glTF keeps in files of their own beside it
/// (a relative `uri`): what wants the model's geometry or materials, and reads an image file
/// itself only if and when it needs one.
///
/// Returns the model and, for each of its images, the file it is in where it was left unread,
/// in which case the model's image at that index is an empty placeholder (0 × 0, no texels).
/// Images inside the file (a `.glb`'s binary chunk, a `data:` URI) are decoded as
/// [`load_gltf`] decodes them, as is every image of a packed or cooked model, whose list is all
/// `None`.
///
/// A model's images are most of what it weighs: a vehicle's 4096-pixel sheets are 64 MiB each
/// decoded, against a few MiB of triangles, and every level of detail beside it names the same
/// sheets. A cache of models that decodes them per model holds each sheet once per file that
/// names it, and after the GPU has them nothing reads them again (ADR 0161).
pub fn load_gltf_deferred(
    path: impl AsRef<Path>,
) -> Result<(ModelData, Vec<Option<std::path::PathBuf>>), AssetError> {
    load(path.as_ref(), true)
}

/// The files a loose glTF keeps its images in, each image's or `None` where it is inside the
/// file, with what its materials use each for ([`crate::cooked::model_image_usages`]'s usage of
/// the model [`load_gltf_deferred`] would import): read from the file's JSON alone. For a cook
/// that wants to know which image files models use, and for what, before it imports them.
pub fn gltf_image_files(
    path: impl AsRef<Path>,
) -> Result<Vec<(Option<std::path::PathBuf>, crate::TextureUsage)>, AssetError> {
    let path = path.as_ref();
    let base = path.parent().unwrap_or_else(|| Path::new("./"));
    let bytes = std::fs::read(path).map_err(|source| AssetError::Io {
        path: path.to_owned(),
        source,
    })?;
    let document =
        gltf::Gltf::from_slice_without_validation(&bytes).map_err(|source| AssetError::Gltf {
            path: path.to_owned(),
            source,
        })?;
    let mut usages = vec![crate::TextureUsage::default(); document.images().len()];
    let usage = |color, normal, data| crate::TextureUsage {
        color,
        normal,
        data,
        ..Default::default()
    };
    for material in document.materials() {
        let pbr = material.pbr_metallic_roughness();
        let slots = [
            (
                pbr.base_color_texture().map(|t| t.texture()),
                usage(true, false, false),
            ),
            (
                material.emissive_texture().map(|t| t.texture()),
                usage(true, false, false),
            ),
            (
                material.normal_texture().map(|t| t.texture()),
                usage(false, true, false),
            ),
            (
                pbr.metallic_roughness_texture().map(|t| t.texture()),
                usage(false, false, true),
            ),
            (
                material.occlusion_texture().map(|t| t.texture()),
                usage(false, false, true),
            ),
        ];
        for (texture, use_) in slots {
            if let Some(slot) = texture.and_then(|t| usages.get_mut(t.source().index())) {
                *slot = slot.merge(use_);
            }
        }
    }
    Ok(document
        .images()
        .zip(usages)
        .map(|(image, usage)| {
            let file = match image.source() {
                gltf::image::Source::Uri { uri, .. } if !uri.contains(':') => {
                    Some(base.join(&*percent_decoded(uri)))
                }
                _ => None,
            };
            (file, usage)
        })
        .collect())
}

/// Whether `image` is the placeholder [`load_gltf_deferred`] leaves for an image it did not
/// read.
pub fn is_deferred_image(image: &crate::TextureData) -> bool {
    matches!(image, crate::TextureData::Image(image) if image.width == 0 && image.rgba8.is_empty())
}

fn load(
    path: &Path,
    defer: bool,
) -> Result<(ModelData, Vec<Option<std::path::PathBuf>>), AssetError> {
    let gltf_error = |source| AssetError::Gltf {
        path: path.to_owned(),
        source,
    };
    let packed = ackee_vfs::read_packed(path);
    if defer && packed.is_none() {
        let (document, buffers, images, files) = import_deferred(path)
            .map_err(|e| refused_extensions(path, None, &e).unwrap_or_else(|| gltf_error(e)))?;
        let mut model = import_document(path, &document, &buffers, Vec::new())?;
        model.images = images
            .into_iter()
            .map(|image| match image {
                Some(image) => convert_image(path, image).map(Into::into),
                None => Ok(crate::TextureData::Image(ImageData::default())),
            })
            .collect::<Result<_, _>>()?;
        return Ok((model, files));
    }
    let (document, buffers, images) = match packed {
        Some(bytes) => {
            let bytes = bytes.map_err(|source| AssetError::Io {
                path: path.to_owned(),
                source,
            })?;
            if crate::cooked::is_cooked_model(&bytes) {
                return crate::cooked::decode_model_at(&bytes, &path.to_string_lossy())
                    .map(|model| {
                        let files = vec![None; model.images.len()];
                        (model, files)
                    })
                    .map_err(|reason| AssetError::Unsupported {
                        path: path.to_owned(),
                        reason,
                    });
            }
            gltf::import_slice(&bytes).map_err(|e| {
                refused_extensions(path, Some(&bytes), &e).unwrap_or_else(|| gltf_error(e))
            })?
        }
        None => gltf::import(path)
            .map_err(|e| refused_extensions(path, None, &e).unwrap_or_else(|| gltf_error(e)))?,
    };
    let files = vec![None; images.len()];
    import_document(path, &document, &buffers, images).map(|model| (model, files))
}

/// Images read by [`load_gltf_deferred`], by index: decoded where the image is inside the file
/// or a URI other than a relative path, `None` where it is a file of its own, which is then
/// named in the second list.
type DeferredImport = (
    gltf::Document,
    Vec<gltf::buffer::Data>,
    Vec<Option<gltf::image::Data>>,
    Vec<Option<std::path::PathBuf>>,
);

/// `gltf::import` for a loose file, but for its images in files of their own, which are named
/// rather than read. A relative URI is percent-decoded and joined to the glTF's folder, as the
/// importer would have read it.
fn import_deferred(path: &Path) -> Result<DeferredImport, gltf::Error> {
    let base = path.parent().unwrap_or_else(|| Path::new("./"));
    let file = std::fs::File::open(path).map_err(gltf::Error::Io)?;
    let gltf::Gltf { document, blob } = gltf::Gltf::from_reader(std::io::BufReader::new(file))?;
    let buffers = gltf::import_buffers(&document, Some(base), blob)?;
    let mut images = Vec::new();
    let mut files = Vec::new();
    for image in document.images() {
        match image.source() {
            gltf::image::Source::Uri { uri, .. } if !uri.contains(':') => {
                images.push(None);
                files.push(Some(base.join(&*percent_decoded(uri))));
            }
            source => {
                images.push(Some(gltf::image::Data::from_source(
                    source,
                    Some(base),
                    &buffers,
                )?));
                files.push(None);
            }
        }
    }
    Ok((document, buffers, images, files))
}

/// A URI's path with its `%XX` escapes decoded, as glTF's relative URIs are written. An escape
/// that is not two hex digits, or bytes that are not UTF-8 once decoded, leave the URI as it is.
fn percent_decoded(uri: &str) -> std::borrow::Cow<'_, str> {
    if !uri.contains('%') {
        return uri.into();
    }
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = bytes.get(i + 1..i + 3)
            && let Ok(hex) = std::str::from_utf8(hex)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_or(uri.into(), Into::into)
}

/// A glTF refused for requiring an extension the loader does not read — meshopt, Draco,
/// quantization, KTX2 — is not a broken file but a compressed one, and `ackee import`
/// decodes it into a plain `.glb`. The error names the extensions and the fix rather than
/// a line of the validator's.
fn refused_extensions(
    path: &Path,
    bytes: Option<&[u8]>,
    error: &gltf::Error,
) -> Option<AssetError> {
    let gltf::Error::Validation(errors) = error else {
        return None;
    };
    if !errors
        .iter()
        .any(|(at, _)| at.as_str().starts_with("extensionsRequired"))
    {
        return None;
    }
    let read;
    let bytes = match bytes {
        Some(bytes) => bytes,
        None => {
            read = std::fs::read(path).ok()?;
            &read
        }
    };
    let document = gltf::Gltf::from_slice_without_validation(bytes).ok()?;
    let refused: Vec<&str> = document
        .extensions_required()
        .filter(|name| !gltf::json::extensions::ENABLED_EXTENSIONS.contains(name))
        .collect();
    Some(AssetError::Unsupported {
        path: path.to_owned(),
        reason: format!(
            "the file requires {}, which the engine does not load directly; \
             `ackee import` decodes it into a plain .glb",
            refused.join(", ")
        ),
    })
}

/// Imports a glTF held in memory (`.glb`, or a `.gltf` whose buffers are embedded); `path`
/// names it in errors. The character creator's bake and the tests' generated humans come
/// through here without touching the disk.
pub fn load_gltf_slice(path: impl AsRef<Path>, bytes: &[u8]) -> Result<ModelData, AssetError> {
    let path = path.as_ref();
    let (document, buffers, images) =
        gltf::import_slice(bytes).map_err(|source| AssetError::Gltf {
            path: path.to_owned(),
            source,
        })?;
    import_document(path, &document, &buffers, images)
}

fn import_document(
    path: &Path,
    document: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    images: Vec<gltf::image::Data>,
) -> Result<ModelData, AssetError> {
    let mut model = ModelData {
        images: images
            .into_iter()
            .map(|image| convert_image(path, image).map(Into::into))
            .collect::<Result<_, _>>()?,
        materials: document.materials().map(convert_material).collect(),
        variants: document
            .variants()
            .map(|variants| variants.map(|v| v.name().to_owned()).collect())
            .unwrap_or_default(),
        copyright: document.as_json().asset.copyright.clone(),
        ..Default::default()
    };

    let rig = Rig::build(document, buffers);
    if let Some(rig) = &rig
        && rig.skeleton.joints.len() > MAX_JOINTS
    {
        return Err(AssetError::Unsupported {
            path: path.to_owned(),
            reason: format!(
                "the skeleton has {} joints (the limit is {MAX_JOINTS}); remove helper and \
                 twist bones the mesh is not weighted to, or split the character",
                rig.skeleton.joints.len()
            ),
        });
    }

    let scene = document
        .default_scene()
        .or_else(|| document.scenes().next());
    if let Some(scene) = scene {
        for node in scene.nodes() {
            visit_node(path, &node, IDENTITY, buffers, rig.as_ref(), &mut model)?;
        }
    }
    // Defaults: a node's weights override its mesh's, and the first file order wins where
    // two meshes share a target name.
    model.morph_defaults = vec![0.0; model.morph_names.len()];
    for node in document.nodes() {
        let Some(mesh) = node.mesh() else { continue };
        let Some(weights) = node.weights().or(mesh.weights()) else {
            continue;
        };
        for (name, &weight) in target_names(&mesh).iter().zip(weights) {
            if let Some(index) = model.morph_index(name)
                && model.morph_defaults[index] == 0.0
            {
                model.morph_defaults[index] = weight;
            }
        }
    }

    if let Some(rig) = rig {
        model.animations = document
            .animations()
            .map(|animation| convert_animation(&animation, &rig, &model.morph_names, buffers))
            .filter(|clip| !clip.channels.is_empty() || !clip.morph_channels.is_empty())
            .collect();
        model.skeleton = Some(rig.skeleton);
    } else {
        // No skeleton, but a face can still be animated by weights alone.
        let rig = Rig::default();
        model.animations = document
            .animations()
            .map(|animation| convert_animation(&animation, &rig, &model.morph_names, buffers))
            .filter(|clip| !clip.morph_channels.is_empty())
            .collect();
    }
    Ok(model)
}

/// The names of a mesh's morph targets: `extras.targetNames` (what Blender and the glTF
/// sample models write), or `target<N>`.
fn target_names(mesh: &gltf::Mesh<'_>) -> Vec<String> {
    let count = mesh
        .primitives()
        .map(|p| p.morph_targets().len())
        .max()
        .unwrap_or(0);
    let named: Vec<String> = mesh
        .extras()
        .as_ref()
        .and_then(|raw| gltf::json::deserialize::from_str::<gltf::json::Value>(raw.get()).ok())
        .and_then(|extras| {
            extras.get("targetNames")?.as_array().map(|names| {
                names
                    .iter()
                    .filter_map(|n| n.as_str().map(str::to_owned))
                    .collect()
            })
        })
        .unwrap_or_default();
    (0..count)
        .map(|i| {
            named
                .get(i)
                .cloned()
                .unwrap_or_else(|| format!("target{i}"))
        })
        .collect()
}

/// The merged skeleton of a file, and how its nodes and skins map onto it.
#[derive(Default)]
struct Rig {
    skeleton: Skeleton,
    /// The joint that stands for each node (its own, never an alias).
    joint_of_node: HashMap<usize, usize>,
    /// Per skin: the merged joint for each of the skin's joints.
    skin_joints: Vec<Vec<u16>>,
    /// No skin in the file: the skeleton is the node tree, and every mesh is bound rigidly.
    rigid: bool,
}

impl Rig {
    /// `None` for a file with neither skins nor animated nodes: a static model.
    fn build(document: &gltf::Document, buffers: &[gltf::buffer::Data]) -> Option<Self> {
        let nodes: Vec<gltf::Node<'_>> = document.nodes().collect();
        let mut parents = vec![None; nodes.len()];
        for node in &nodes {
            for child in node.children() {
                parents[child.index()] = Some(node.index());
            }
        }

        let mut rig = Rig::default();
        let mut joint_nodes: Vec<usize> = Vec::new();
        let mut inverse_bind: Vec<Mat4> = Vec::new();
        // (parent joint, name) of the aliases, which have no node of their own.
        let mut aliases: HashMap<usize, (usize, String)> = HashMap::new();

        for skin in document.skins() {
            let binds: Vec<Mat4> = skin
                .reader(|buffer| buffers.get(buffer.index()).map(|data| &data.0[..]))
                .read_inverse_bind_matrices()
                .map(|matrices| matrices.map(|m| Mat4::from_cols_array_2d(&m)).collect())
                .unwrap_or_default();
            let mut remap = Vec::new();
            for (slot, node) in skin.joints().enumerate() {
                let bind = binds.get(slot).copied().unwrap_or(Mat4::IDENTITY);
                let joint = match rig.joint_of_node.get(&node.index()) {
                    None => {
                        let joint = joint_nodes.len();
                        rig.joint_of_node.insert(node.index(), joint);
                        joint_nodes.push(node.index());
                        inverse_bind.push(bind);
                        joint
                    }
                    Some(&joint) if inverse_bind[joint].abs_diff_eq(bind, 1e-5) => joint,
                    // The same bone bound differently by this skin (clothes modelled around
                    // a posed body, say). An alias rides on the bone with an identity pose,
                    // so it moves exactly as the bone does and carries the other bind.
                    Some(&joint) => {
                        let alias = joint_nodes.len();
                        let name =
                            format!("{}~skin{}", node.name().unwrap_or("joint"), skin.index());
                        aliases.insert(alias, (joint, name));
                        joint_nodes.push(usize::MAX);
                        inverse_bind.push(bind);
                        alias
                    }
                };
                remap.push(joint as u16);
            }
            rig.skin_joints.push(remap);
        }

        if joint_nodes.is_empty() {
            let animated = document.animations().any(|animation| {
                animation.channels().any(|channel| {
                    channel.target().property() != gltf::animation::Property::MorphTargetWeights
                })
            });
            if !animated {
                return None;
            }
            // Every node is a joint; the scene's roots are the skeleton's.
            rig.rigid = true;
            for node in &nodes {
                rig.joint_of_node.insert(node.index(), joint_nodes.len());
                joint_nodes.push(node.index());
                inverse_bind.push(Mat4::IDENTITY);
            }
        } else {
            // Nodes below a joint that no skin names: sockets, the bones between bones, and
            // the nodes of meshes parented to a bone.
            for node in &nodes {
                if rig.joint_of_node.contains_key(&node.index()) {
                    continue;
                }
                let mut ancestor = parents[node.index()];
                let mut below_joint = false;
                while let Some(index) = ancestor {
                    if rig.joint_of_node.contains_key(&index) {
                        below_joint = true;
                        break;
                    }
                    ancestor = parents[index];
                }
                if below_joint {
                    rig.joint_of_node.insert(node.index(), joint_nodes.len());
                    joint_nodes.push(node.index());
                    inverse_bind.push(Mat4::IDENTITY);
                }
            }
        }

        let mut root = Mat4::IDENTITY;
        let mut root_found = false;
        let joints = joint_nodes
            .iter()
            .enumerate()
            .map(|(joint, &node_index)| {
                if let Some((parent, name)) = aliases.get(&joint) {
                    return Joint {
                        name: name.clone(),
                        parent: Some(*parent),
                        rest: JointPose::default(),
                    };
                }
                let node = &nodes[node_index];
                // The nearest ancestor that is also a joint.
                let mut ancestor = parents[node_index];
                let mut above = Vec::new();
                let parent = loop {
                    match ancestor {
                        Some(index) => match rig.joint_of_node.get(&index) {
                            Some(&joint) => break Some(joint),
                            None => {
                                above.push(index);
                                ancestor = parents[index];
                            }
                        },
                        None => break None,
                    }
                };
                if parent.is_none() && !root_found {
                    root_found = true;
                    root = above.iter().rev().fold(Mat4::IDENTITY, |m, &i| {
                        m * Mat4::from_cols_array_2d(&nodes[i].transform().matrix())
                    });
                }
                Joint {
                    name: node
                        .name()
                        .map_or_else(|| format!("joint{}", node.index()), str::to_owned),
                    parent,
                    rest: pose(node),
                }
            })
            .collect();
        rig.skeleton = Skeleton {
            joints,
            inverse_bind,
            root,
        };
        Some(rig)
    }
}

fn visit_node(
    path: &Path,
    node: &gltf::Node<'_>,
    parent: [[f32; 4]; 4],
    buffers: &[gltf::buffer::Data],
    rig: Option<&Rig>,
    model: &mut ModelData,
) -> Result<(), AssetError> {
    let transform = mul_mat4(parent, node.transform().matrix());
    let skin = node.skin().map(|skin| skin.index());
    // A mesh without a skin whose node is a joint (parented to a bone, or any mesh of a
    // file that only animates nodes) follows that joint rigidly.
    let rigid_joint = match (skin, rig) {
        (None, Some(rig)) => rig.joint_of_node.get(&node.index()).copied(),
        _ => None,
    };
    if let Some(mesh) = node.mesh() {
        let names = target_names(&mesh);
        for name in &names {
            if model.morph_index(name).is_none() {
                model.morph_names.push(name.clone());
            }
        }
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
            let uvs1: Vec<[f32; 2]> = reader
                .read_tex_coords(1)
                .map(|uvs| uvs.into_f32().collect())
                .unwrap_or_default();
            let tangents = match reader.read_tangents() {
                Some(tangents) => tangents.collect(),
                None => {
                    // MikkTSpace with the UV set the normal map uses, as the glTF
                    // specification asks.
                    let normal_uv1 = primitive
                        .material()
                        .normal_texture()
                        .is_some_and(|t| t.tex_coord() == 1);
                    let tangent_uvs = if normal_uv1 && uvs1.len() == vertex_count {
                        &uvs1
                    } else {
                        &uvs
                    };
                    crate::generate_tangents(&positions, &normals, tangent_uvs, &indices)
                }
            };
            let colors: Vec<[f32; 4]> = reader
                .read_colors(0)
                .map(|colors| colors.into_rgba_f32().collect())
                .unwrap_or_default();
            let cloth: Vec<f32> = primitive
                // The crate keeps a custom attribute's name without its underscore.
                .get(&gltf::Semantic::Extras("CLOTH".into()))
                .and_then(|accessor| {
                    gltf::accessor::Iter::<f32>::new(accessor, |buffer| {
                        buffers.get(buffer.index()).map(|data| &data.0[..])
                    })
                })
                .map(|weights| weights.map(|w| w.clamp(0.0, 1.0)).collect())
                .filter(|weights: &Vec<f32>| weights.len() == vertex_count)
                .unwrap_or_default();

            let remap = skin.and_then(|skin| rig.and_then(|rig| rig.skin_joints.get(skin)));
            let mut influences = Influences::default();
            if let (Some(remap), Some(joints), Some(weights)) =
                (remap, reader.read_joints(0), reader.read_weights(0))
            {
                influences.joints = joints.into_u16().collect();
                influences.weights = weights.into_f32().collect();
                if let (Some(joints), Some(weights)) =
                    (reader.read_joints(1), reader.read_weights(1))
                {
                    influences.joints1 = joints.into_u16().collect();
                    influences.weights1 = weights.into_f32().collect();
                }
                if let (Some(joints), Some(weights)) =
                    (reader.read_joints(2), reader.read_weights(2))
                {
                    influences.joints2 = joints.into_u16().collect();
                    influences.weights2 = weights.into_f32().collect();
                }
                // Past twelve, Unreal's default and the Full tier's, a vertex keeps its twelve
                // strongest: a DCC tool with no influence cap writes `JOINTS_3` and on.
                let mut more = Vec::new();
                for set in 3.. {
                    let (Some(joints), Some(weights)) =
                        (reader.read_joints(set), reader.read_weights(set))
                    else {
                        break;
                    };
                    more.push((
                        joints.into_u16().collect::<Vec<_>>(),
                        weights.into_f32().collect::<Vec<_>>(),
                    ));
                }
                influences.keep_strongest(&more);
                influences.finish(remap);
            } else if let Some(joint) = rigid_joint {
                influences.joints = vec![[joint as u16, 0, 0, 0]; vertex_count];
                influences.weights = vec![[1.0, 0.0, 0.0, 0.0]; vertex_count];
            }
            let skinned = !influences.joints.is_empty();

            let morph_targets = reader
                .read_morph_targets()
                .enumerate()
                .map(|(i, (target_positions, target_normals, target_tangents))| {
                    let dense = |deltas: Option<gltf::accessor::Iter<'_, [f32; 3]>>| {
                        deltas.map(|d| d.collect::<Vec<_>>())
                    };
                    let target_positions =
                        dense(target_positions).unwrap_or_else(|| vec![[0.0; 3]; vertex_count]);
                    let target_normals = dense(target_normals);
                    let target_tangents = dense(target_tangents);
                    MorphTarget::from_dense(
                        names
                            .get(i)
                            .cloned()
                            .unwrap_or_else(|| format!("target{i}")),
                        &target_positions,
                        target_normals.as_deref(),
                        target_tangents.as_deref(),
                    )
                })
                .collect();

            let mut mesh_data = MeshData {
                positions,
                normals,
                tangents,
                uvs,
                uvs1,
                indices,
                joints: influences.joints,
                weights: influences.weights,
                joints1: influences.joints1,
                weights1: influences.weights1,
                joints2: influences.joints2,
                weights2: influences.weights2,
                colors,
                cloth,
                morph_targets,
                meshlets: None,
                skin_sections: Vec::new(),
            };
            // Loose files build their meshlets here; cooked models carry the ones cooking
            // built, so a game that ships cooked assets never pays for this at load. The skin
            // sections likewise, for the few meshes with more joints than a Downlevel palette.
            mesh_data.build_meshlets();
            mesh_data.build_skin_sections();
            let variant_materials = primitive
                .mappings()
                .flat_map(|mapping| {
                    let material = mapping.material().index();
                    mapping
                        .variants()
                        .iter()
                        .filter_map(move |&variant| Some((variant as usize, material?)))
                        .collect::<Vec<_>>()
                })
                .collect();
            model.primitives.push(Primitive {
                mesh: mesh_data,
                material: primitive.material().index(),
                // Skinned vertices are positioned by the skeleton, not the node.
                transform: if skinned { IDENTITY } else { transform },
                name: mesh.name().map(str::to_owned),
                variant_materials,
            });
        }
    }
    for child in node.children() {
        visit_node(path, &child, transform, buffers, rig, model)?;
    }
    Ok(())
}

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// One more set of four influences a vertex, as read from the file: joints and weights.
type InfluenceSet = (Vec<[u16; 4]>, Vec<[f32; 4]>);

/// The up to twelve joint influences of a primitive's vertices, as read from the file.
#[derive(Default)]
struct Influences {
    joints: Vec<[u16; 4]>,
    weights: Vec<[f32; 4]>,
    joints1: Vec<[u16; 4]>,
    weights1: Vec<[f32; 4]>,
    joints2: Vec<[u16; 4]>,
    weights2: Vec<[f32; 4]>,
}

impl Influences {
    /// Folds sets past the third into the twelve strongest influences of each vertex (by
    /// weight, ties in the file's order), which is all a vertex keeps. The weights are
    /// normalized afterwards with the rest, so what the dropped ones carried is shared out.
    fn keep_strongest(&mut self, more: &[InfluenceSet]) {
        let count = self.joints.len();
        let complete = |j: &Vec<[u16; 4]>, w: &Vec<[f32; 4]>| j.len() == count && w.len() == count;
        if more.is_empty()
            || !complete(&self.joints1, &self.weights1)
            || !complete(&self.joints2, &self.weights2)
            || !more.iter().all(|(j, w)| complete(j, w))
        {
            return;
        }
        for vertex in 0..count {
            let mut all: Vec<(u16, f32)> = [
                (&self.joints, &self.weights),
                (&self.joints1, &self.weights1),
                (&self.joints2, &self.weights2),
            ]
            .into_iter()
            .chain(more.iter().map(|(j, w)| (j, w)))
            .flat_map(|(j, w)| j[vertex].into_iter().zip(w[vertex]))
            .collect();
            all.sort_by(|a, b| b.1.total_cmp(&a.1));
            all.resize(12, (0, 0.0));
            for (set, (joints, weights)) in [
                (&mut self.joints, &mut self.weights),
                (&mut self.joints1, &mut self.weights1),
                (&mut self.joints2, &mut self.weights2),
            ]
            .into_iter()
            .enumerate()
            {
                joints[vertex] = std::array::from_fn(|i| all[set * 4 + i].0);
                weights[vertex] = std::array::from_fn(|i| all[set * 4 + i].1);
            }
        }
    }

    /// Maps the skin's joint indices onto the merged skeleton, normalizes the weights over
    /// all the influences, and drops the second and third sets where no vertex uses them.
    fn finish(&mut self, remap: &[u16]) {
        let map = |joints: &mut [u16; 4], weights: &[f32; 4]| {
            for (joint, &weight) in joints.iter_mut().zip(weights) {
                // An unweighted slot may hold any index (exporters leave junk there).
                *joint = if weight > 0.0 {
                    remap.get(*joint as usize).copied().unwrap_or(0)
                } else {
                    0
                };
            }
        };
        let eight = self.joints1.len() == self.joints.len()
            && self.weights1.len() == self.weights.len()
            && self.weights1.iter().flatten().any(|&w| w > 0.0);
        let twelve = eight
            && self.joints2.len() == self.joints.len()
            && self.weights2.len() == self.weights.len()
            && self.weights2.iter().flatten().any(|&w| w > 0.0);
        if !eight {
            self.joints1.clear();
            self.weights1.clear();
        }
        if !twelve {
            self.joints2.clear();
            self.weights2.clear();
        }
        for vertex in 0..self.joints.len().min(self.weights.len()) {
            let second: f32 = if eight {
                self.weights1[vertex].iter().sum()
            } else {
                0.0
            };
            let mut sum = self.weights[vertex].iter().sum::<f32>() + second;
            // Added only where there is a third set, so an eight-influence vertex is divided
            // by exactly the sum it always was.
            if twelve {
                sum += self.weights2[vertex].iter().sum::<f32>();
            }
            if sum > 0.0 {
                self.weights[vertex] = self.weights[vertex].map(|w| w / sum);
                if eight {
                    self.weights1[vertex] = self.weights1[vertex].map(|w| w / sum);
                }
                if twelve {
                    self.weights2[vertex] = self.weights2[vertex].map(|w| w / sum);
                }
            } else {
                self.weights[vertex] = [1.0, 0.0, 0.0, 0.0];
            }
            let weights = self.weights[vertex];
            map(&mut self.joints[vertex], &weights);
            if eight {
                let weights = self.weights1[vertex];
                map(&mut self.joints1[vertex], &weights);
            }
            if twelve {
                let weights = self.weights2[vertex];
                map(&mut self.joints2[vertex], &weights);
            }
        }
    }
}

fn pose(node: &gltf::Node<'_>) -> JointPose {
    let (translation, rotation, scale) = node.transform().decomposed();
    JointPose {
        translation: Vec3::from(translation),
        rotation: Quat::from_array(rotation),
        scale: Vec3::from(scale),
    }
}

/// Cubic spline keys store (in-tangent, value, out-tangent) one after another.
fn spline_keys<T: Copy>(values: Vec<T>) -> Vec<[T; 3]> {
    values.as_chunks::<3>().0.to_vec()
}

fn convert_animation(
    animation: &gltf::Animation<'_>,
    rig: &Rig,
    morph_names: &[String],
    buffers: &[gltf::buffer::Data],
) -> AnimationClip {
    use gltf::animation::Interpolation;
    use gltf::animation::util::ReadOutputs;

    let mut channels = Vec::new();
    let mut morph_channels = Vec::new();
    let mut duration: f32 = 0.0;
    for channel in animation.channels() {
        let node = channel.target().node();
        let reader = channel.reader(|buffer| buffers.get(buffer.index()).map(|data| &data.0[..]));
        let (Some(inputs), Some(outputs)) = (reader.read_inputs(), reader.read_outputs()) else {
            continue;
        };
        let times: Vec<f32> = inputs.collect();
        let interpolation = channel.sampler().interpolation();
        let cubic = interpolation == Interpolation::CubicSpline;
        let step = interpolation == Interpolation::Step;

        if let ReadOutputs::MorphTargetWeights(weights) = outputs {
            let Some(mesh) = node.mesh() else { continue };
            let names = target_names(&mesh);
            if names.is_empty() || times.is_empty() {
                continue;
            }
            let weights: Vec<f32> = weights.into_f32().collect();
            // Per key: one weight per target, or (in, value, out) runs of them.
            let stride = names.len() * if cubic { 3 } else { 1 };
            for (slot, name) in names.iter().enumerate() {
                let Some(target) = morph_names.iter().position(|n| n == name) else {
                    continue;
                };
                let key = |k: usize, part: usize| {
                    weights
                        .get(k * stride + part * names.len() + slot)
                        .copied()
                        .unwrap_or(0.0)
                };
                let keys = 0..times.len();
                morph_channels.push(MorphChannel {
                    target,
                    times: times.clone(),
                    values: keys.clone().map(|k| key(k, usize::from(cubic))).collect(),
                    tangents: if cubic {
                        keys.map(|k| [key(k, 0), key(k, 2)]).collect()
                    } else {
                        Vec::new()
                    },
                    step,
                });
            }
            duration = duration.max(times.last().copied().unwrap_or(0.0));
            continue;
        }

        let Some(&joint) = rig.joint_of_node.get(&node.index()) else {
            continue;
        };
        let values = match outputs {
            ReadOutputs::Translations(v) => {
                let v: Vec<Vec3> = v.map(Vec3::from).collect();
                if cubic {
                    Keyframes::CubicTranslation(spline_keys(v))
                } else {
                    Keyframes::Translation(v)
                }
            }
            ReadOutputs::Rotations(v) => {
                let v: Vec<Quat> = v.into_f32().map(Quat::from_array).collect();
                if cubic {
                    Keyframes::CubicRotation(spline_keys(v))
                } else {
                    Keyframes::Rotation(v)
                }
            }
            ReadOutputs::Scales(v) => {
                let v: Vec<Vec3> = v.map(Vec3::from).collect();
                if cubic {
                    Keyframes::CubicScale(spline_keys(v))
                } else {
                    Keyframes::Scale(v)
                }
            }
            ReadOutputs::MorphTargetWeights(_) => continue,
        };
        duration = duration.max(times.last().copied().unwrap_or(0.0));
        channels.push(Channel {
            joint,
            times,
            values,
            step,
        });
    }
    AnimationClip {
        name: animation
            .name()
            .map_or_else(|| format!("animation{}", animation.index()), str::to_owned),
        duration,
        channels,
        morph_channels,
    }
}

fn convert_material(material: gltf::Material<'_>) -> MaterialData {
    let pbr = material.pbr_metallic_roughness();
    let reference = |texture: gltf::Texture<'_>, uv_set: u32| TextureRef {
        image: texture.source().index(),
        uv_set,
    };
    let info = |info: gltf::texture::Info<'_>| reference(info.texture(), info.tex_coord());
    let normal = material.normal_texture();
    let occlusion = material.occlusion_texture();
    MaterialData {
        name: material.name().map(str::to_owned),
        base_color_factor: pbr.base_color_factor(),
        base_color_texture: pbr.base_color_texture().map(info),
        metallic_factor: pbr.metallic_factor(),
        roughness_factor: pbr.roughness_factor(),
        metallic_roughness_texture: pbr.metallic_roughness_texture().map(info),
        normal_scale: normal.as_ref().map_or(1.0, |n| n.scale()),
        normal_texture: normal.map(|n| reference(n.texture(), n.tex_coord())),
        occlusion_strength: occlusion.as_ref().map_or(1.0, |o| o.strength()),
        occlusion_texture: occlusion.map(|o| reference(o.texture(), o.tex_coord())),
        emissive_factor: material.emissive_factor(),
        emissive_texture: material.emissive_texture().map(info),
        alpha_mode: match material.alpha_mode() {
            gltf::material::AlphaMode::Opaque => AlphaMode::Opaque,
            gltf::material::AlphaMode::Mask => AlphaMode::Mask,
            gltf::material::AlphaMode::Blend => AlphaMode::Blend,
        },
        alpha_cutoff: material.alpha_cutoff().unwrap_or(0.5),
        double_sided: material.double_sided(),
        extensions: convert_extensions(&material),
        clearcoat_texture: raw_texture(&material, "KHR_materials_clearcoat", "clearcoatTexture"),
        sheen_texture: raw_texture(&material, "KHR_materials_sheen", "sheenColorTexture"),
        layer_texture: material
            .transmission()
            .and_then(|t| t.transmission_texture())
            .map(info)
            .or_else(|| {
                material
                    .volume()
                    .and_then(|v| v.thickness_texture())
                    .map(info)
            }),
        texture_transform: pbr
            .base_color_texture()
            .and_then(|info| info.texture_transform())
            .map(|t| crate::extensions::TextureTransform {
                offset: t.offset(),
                rotation: t.rotation(),
                scale: t.scale(),
            })
            .unwrap_or_default(),
        unlit: material.unlit(),
    }
}

/// One number out of a raw extension object, or the default where the extension is absent.
fn raw_f32(material: &gltf::Material<'_>, extension: &str, field: &str, default: f32) -> f32 {
    material
        .extensions()
        .and_then(|map| map.get(extension))
        .and_then(|value| value.get(field))
        .and_then(gltf::json::Value::as_f64)
        .map_or(default, |v| v as f32)
}

/// Three numbers out of a raw extension object.
fn raw_rgb(
    material: &gltf::Material<'_>,
    extension: &str,
    field: &str,
    default: [f32; 3],
) -> [f32; 3] {
    let Some(array) = material
        .extensions()
        .and_then(|map| map.get(extension))
        .and_then(|value| value.get(field))
        .and_then(gltf::json::Value::as_array)
    else {
        return default;
    };
    let mut out = default;
    for (slot, value) in out.iter_mut().zip(array) {
        if let Some(number) = value.as_f64() {
            *slot = number as f32;
        }
    }
    out
}

/// A texture named inside a raw extension object.
fn raw_texture(material: &gltf::Material<'_>, extension: &str, field: &str) -> Option<TextureRef> {
    let object = material.extensions()?.get(extension)?.get(field)?;
    let index = object.get("index")?.as_u64()? as usize;
    let uv_set = object
        .get("texCoord")
        .and_then(gltf::json::Value::as_u64)
        .unwrap_or(0) as u32;
    // The extension names a *texture*; the image behind it is what Ackee stores.
    Some(TextureRef {
        image: index,
        uv_set,
    })
}

/// The material extensions, from the crate's typed accessors where it has them and from the
/// raw extension objects where it does not.
fn convert_extensions(material: &gltf::Material<'_>) -> crate::extensions::MaterialExtensions {
    use crate::extensions::MaterialExtensions;
    let defaults = MaterialExtensions::default();
    let specular = material.specular();
    let transmission = material.transmission();
    let volume = material.volume();
    MaterialExtensions {
        clearcoat: raw_f32(material, "KHR_materials_clearcoat", "clearcoatFactor", 0.0),
        clearcoat_roughness: raw_f32(
            material,
            "KHR_materials_clearcoat",
            "clearcoatRoughnessFactor",
            0.0,
        ),
        sheen_color: raw_rgb(
            material,
            "KHR_materials_sheen",
            "sheenColorFactor",
            [0.0; 3],
        ),
        sheen_roughness: raw_f32(material, "KHR_materials_sheen", "sheenRoughnessFactor", 0.0),
        specular: specular
            .as_ref()
            .map_or(defaults.specular, |s| s.specular_factor()),
        specular_color: specular
            .as_ref()
            .map_or(defaults.specular_color, |s| s.specular_color_factor()),
        ior: material.ior().unwrap_or(defaults.ior),
        emissive_strength: material
            .emissive_strength()
            .unwrap_or(defaults.emissive_strength),
        anisotropy: raw_f32(
            material,
            "KHR_materials_anisotropy",
            "anisotropyStrength",
            0.0,
        ),
        anisotropy_rotation: raw_f32(
            material,
            "KHR_materials_anisotropy",
            "anisotropyRotation",
            0.0,
        ),
        transmission: transmission
            .as_ref()
            .map_or(0.0, |t| t.transmission_factor()),
        thickness: volume.as_ref().map_or(0.0, |v| v.thickness_factor()),
        attenuation_distance: volume
            .as_ref()
            .map_or(defaults.attenuation_distance, |v| v.attenuation_distance()),
        attenuation_color: volume
            .as_ref()
            .map_or(defaults.attenuation_color, |v| v.attenuation_color()),
        iridescence: raw_f32(
            material,
            "KHR_materials_iridescence",
            "iridescenceFactor",
            0.0,
        ),
        iridescence_ior: raw_f32(
            material,
            "KHR_materials_iridescence",
            "iridescenceIor",
            defaults.iridescence_ior,
        ),
        iridescence_thickness_min: raw_f32(
            material,
            "KHR_materials_iridescence",
            "iridescenceThicknessMinimum",
            defaults.iridescence_thickness_min,
        ),
        iridescence_thickness_max: raw_f32(
            material,
            "KHR_materials_iridescence",
            "iridescenceThicknessMaximum",
            defaults.iridescence_thickness_max,
        ),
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

    /// `glb` with each of its images moved out to the file `uri` names, as a modeller's
    /// export with its textures beside it is: the image's bufferView is left unused.
    fn with_image_file(glb: &[u8], uri: &str) -> Vec<u8> {
        let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let mut json: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
        for image in json["images"].as_array_mut().unwrap() {
            *image = serde_json::json!({ "uri": uri });
        }
        let mut text = serde_json::to_vec(&json).unwrap();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        let bin = &glb[20 + json_len..];
        let mut out = Vec::new();
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&((12 + 8 + text.len() + bin.len()) as u32).to_le_bytes());
        out.extend_from_slice(&(text.len() as u32).to_le_bytes());
        out.extend_from_slice(b"JSON");
        out.extend_from_slice(&text);
        out.extend_from_slice(bin);
        out
    }

    /// A textured cube: one material whose base colour samples image 0.
    fn textured_cube(image: &ImageData) -> ModelData {
        ModelData {
            images: vec![image.clone().into()],
            materials: vec![MaterialData {
                base_color_texture: Some(TextureRef::new(0)),
                ..Default::default()
            }],
            primitives: vec![crate::mesh::Primitive::new(
                MeshData::cube(1.0),
                Some(0),
                IDENTITY,
            )],
            ..Default::default()
        }
    }

    #[test]
    fn a_deferred_import_names_image_files_and_reads_nothing_else_differently() {
        let dir = std::env::temp_dir().join(format!("ackee_deferred_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let image = ImageData {
            width: 4,
            height: 2,
            rgba8: (0..32).map(|i| i * 8).collect(),
        };
        image.save_png(dir.join("hull base.png")).unwrap();
        let glb = crate::export_glb(&textured_cube(&image));
        std::fs::write(dir.join("embedded.glb"), &glb).unwrap();
        std::fs::write(
            dir.join("apart.glb"),
            with_image_file(&glb, "hull%20base.png"),
        )
        .unwrap();

        // An image inside the file is decoded either way, and named by no file.
        let (inside, files) = load_gltf_deferred(dir.join("embedded.glb")).unwrap();
        assert_eq!(files, vec![None]);
        assert_eq!(inside, load_gltf(dir.join("embedded.glb")).unwrap());

        // One in a file of its own: decoded by `load_gltf`, named and left by the deferred
        // import, which is otherwise the same model.
        let whole = load_gltf(dir.join("apart.glb")).unwrap();
        assert_eq!(*whole.images[0].image(), image);
        let (deferred, files) = load_gltf_deferred(dir.join("apart.glb")).unwrap();
        assert_eq!(files, vec![Some(dir.join("hull base.png"))]);
        assert!(is_deferred_image(&deferred.images[0]));
        assert_eq!(deferred.image_bytes(), 0);
        assert_eq!(deferred.primitives, whole.primitives);
        assert_eq!(deferred.materials, whole.materials);
        assert!(whole.image_bytes() >= 32);

        // A missing file fails the whole import but only the image's read when deferred.
        std::fs::remove_file(dir.join("hull base.png")).unwrap();
        assert!(load_gltf(dir.join("apart.glb")).is_err());
        assert!(load_gltf_deferred(dir.join("apart.glb")).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn percent_escapes_are_decoded_and_broken_ones_kept() {
        assert_eq!(percent_decoded("a%20b%2Fc.png"), "a b/c.png");
        assert_eq!(percent_decoded("plain.png"), "plain.png");
        assert_eq!(percent_decoded("100%.png"), "100%.png");
        assert_eq!(percent_decoded("%zz.png"), "%zz.png");
    }
}
