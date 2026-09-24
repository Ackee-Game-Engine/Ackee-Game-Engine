//! glTF 2.0 export (`.glb`): a model written back out as a file any tool can open.
//!
//! The character creator bakes through here, and so do the tests' generated humans, which is
//! how the importer gets exercised on files no artist has made yet: eight influences, 150
//! joints, fifty-two sparse morph targets. The output is a pure function of the model --
//! no timestamps, maps written in key order, one binary chunk filled in a fixed order -- so
//! exporting the same model twice gives the same bytes, which "Bake character" promises.
//!
//! What is written is what [`load_gltf`](crate::load_gltf) reads: one glTF mesh per
//! primitive, one skin holding every joint of the skeleton in order (aliases and sockets
//! included, as ordinary nodes), images as embedded PNGs with one texture each, the material
//! extensions that differ from their defaults, material variants, morph targets as sparse
//! accessors where they move less than half of the mesh, and clips with all three
//! interpolations. Morph weight channels are resampled on the union of their key times,
//! since glTF animates a mesh's weights together.

use glam::Mat4;
use serde_json::{Map, Value, json};

use crate::animation::{AnimationClip, Keyframes};
use crate::extensions::{MaterialExtensions, TextureTransform};
use crate::mesh::{AlphaMode, MaterialData, ModelData, MorphTarget, Primitive, TextureRef};

const FLOAT: u32 = 5126;
const UNSIGNED_SHORT: u32 = 5123;
const UNSIGNED_INT: u32 = 5125;
const ARRAY_BUFFER: u32 = 34962;
const ELEMENT_ARRAY_BUFFER: u32 = 34963;

/// The binary chunk and the views and accessors into it.
#[derive(Default)]
struct Bin {
    data: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Bin {
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        while !self.data.len().is_multiple_of(4) {
            self.data.push(0);
        }
        let mut view = json!({
            "buffer": 0,
            "byteOffset": self.data.len(),
            "byteLength": bytes.len(),
        });
        if let Some(target) = target {
            view["target"] = json!(target);
        }
        self.data.extend_from_slice(bytes);
        self.views.push(view);
        self.views.len() - 1
    }

    fn push(&mut self, accessor: Value) -> usize {
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }

    /// Float vectors (`SCALAR` for N = 1 up to `VEC4`, or `MAT4` for N = 16).
    fn floats<const N: usize>(
        &mut self,
        values: &[[f32; N]],
        target: Option<u32>,
        bounds: bool,
    ) -> usize {
        let bytes: Vec<u8> = values
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let view = self.view(&bytes, target);
        let mut accessor = json!({
            "bufferView": view,
            "componentType": FLOAT,
            "count": values.len(),
            "type": kind::<N>(),
        });
        if bounds {
            let (min, max) = bounds_of(values.iter());
            accessor["min"] = json!(min);
            accessor["max"] = json!(max);
        }
        self.push(accessor)
    }

    fn scalars(&mut self, values: &[f32], bounds: bool) -> usize {
        let wrapped: Vec<[f32; 1]> = values.iter().map(|&v| [v]).collect();
        self.floats(&wrapped, None, bounds)
    }

    fn indices(&mut self, indices: &[u32]) -> usize {
        let bytes: Vec<u8> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let view = self.view(&bytes, Some(ELEMENT_ARRAY_BUFFER));
        self.push(json!({
            "bufferView": view,
            "componentType": UNSIGNED_INT,
            "count": indices.len(),
            "type": "SCALAR",
        }))
    }

    fn joints(&mut self, joints: &[[u16; 4]]) -> usize {
        let bytes: Vec<u8> = joints
            .iter()
            .flatten()
            .flat_map(|j| j.to_le_bytes())
            .collect();
        let view = self.view(&bytes, Some(ARRAY_BUFFER));
        self.push(json!({
            "bufferView": view,
            "componentType": UNSIGNED_SHORT,
            "count": joints.len(),
            "type": "VEC4",
        }))
    }

    /// A morph target's deltas over `count` vertices: sparse where the target moves less
    /// than half of them, which for a face is nearly always.
    fn deltas(
        &mut self,
        count: usize,
        indices: &[u32],
        values: &[[f32; 3]],
        bounds: bool,
    ) -> usize {
        let everywhere = indices.len() == count;
        let (mut min, mut max) = bounds_of(values.iter());
        if !everywhere || values.is_empty() {
            // The vertices a sparse accessor leaves alone are zero.
            for k in 0..3 {
                min[k] = min[k].min(0.0);
                max[k] = max[k].max(0.0);
            }
        }
        if indices.len() * 2 >= count || indices.is_empty() {
            let mut dense = vec![[0.0f32; 3]; count];
            for (&vertex, delta) in indices.iter().zip(values) {
                dense[vertex as usize] = *delta;
            }
            let accessor = self.floats(&dense, Some(ARRAY_BUFFER), false);
            if bounds {
                self.accessors[accessor]["min"] = json!(min);
                self.accessors[accessor]["max"] = json!(max);
            }
            return accessor;
        }
        let index_bytes: Vec<u8> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let index_view = self.view(&index_bytes, None);
        let value_bytes: Vec<u8> = values
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let value_view = self.view(&value_bytes, None);
        let mut accessor = json!({
            "componentType": FLOAT,
            "count": count,
            "type": "VEC3",
            "sparse": {
                "count": indices.len(),
                "indices": { "bufferView": index_view, "componentType": UNSIGNED_INT },
                "values": { "bufferView": value_view },
            },
        });
        if bounds {
            accessor["min"] = json!(min);
            accessor["max"] = json!(max);
        }
        self.push(accessor)
    }
}

fn kind<const N: usize>() -> &'static str {
    match N {
        1 => "SCALAR",
        2 => "VEC2",
        3 => "VEC3",
        4 => "VEC4",
        _ => "MAT4",
    }
}

fn bounds_of<'a, const N: usize>(
    values: impl Iterator<Item = &'a [f32; N]>,
) -> (Vec<f32>, Vec<f32>) {
    let mut min = vec![f32::MAX; N];
    let mut max = vec![f32::MIN; N];
    let mut any = false;
    for value in values {
        any = true;
        for k in 0..N {
            min[k] = min[k].min(value[k]);
            max[k] = max[k].max(value[k]);
        }
    }
    if any {
        (min, max)
    } else {
        (vec![0.0; N], vec![0.0; N])
    }
}

/// Writes `model` as a binary glTF.
pub fn export_glb(model: &ModelData) -> Vec<u8> {
    let mut bin = Bin::default();
    let mut used: Vec<&'static str> = Vec::new();

    // Images and textures, index for index, so a texture reference is an image reference.
    let images: Vec<Value> = model
        .images
        .iter()
        .map(|image| {
            let view = bin.view(&png(&image.image()), None);
            json!({ "bufferView": view, "mimeType": "image/png" })
        })
        .collect();
    let textures: Vec<Value> = (0..images.len())
        .map(|image| json!({ "source": image, "sampler": 0 }))
        .collect();
    let materials: Vec<Value> = model
        .materials
        .iter()
        .map(|material| material_json(material, &mut used))
        .collect();

    // Nodes: the joints first, so a joint's node index is its joint index.
    let joint_count = model.skeleton.as_ref().map_or(0, |s| s.joints.len());
    let mut nodes: Vec<Value> = Vec::new();
    let mut scene_nodes: Vec<usize> = Vec::new();
    let mut skins: Vec<Value> = Vec::new();
    if let Some(skeleton) = &model.skeleton {
        for (index, joint) in skeleton.joints.iter().enumerate() {
            let children: Vec<usize> = (0..joint_count)
                .filter(|&child| skeleton.joints[child].parent == Some(index))
                .collect();
            let mut node = json!({
                "name": joint.name,
                "translation": joint.rest.translation.to_array(),
                "rotation": joint.rest.rotation.to_array(),
                "scale": joint.rest.scale.to_array(),
            });
            if !children.is_empty() {
                node["children"] = json!(children);
            }
            nodes.push(node);
        }
        let roots: Vec<usize> = (0..joint_count)
            .filter(|&joint| skeleton.joints[joint].parent.is_none())
            .collect();
        if skeleton.root == Mat4::IDENTITY {
            scene_nodes.extend(roots);
        } else {
            nodes.push(json!({
                "name": "Armature",
                "matrix": skeleton.root.to_cols_array(),
                "children": roots,
            }));
            scene_nodes.push(nodes.len() - 1);
        }
        let inverse_bind: Vec<[f32; 16]> = (0..joint_count)
            .map(|joint| {
                skeleton
                    .inverse_bind
                    .get(joint)
                    .copied()
                    .unwrap_or(Mat4::IDENTITY)
                    .to_cols_array()
            })
            .collect();
        let accessor = bin.floats(&inverse_bind, None, false);
        skins.push(json!({
            "joints": (0..joint_count).collect::<Vec<_>>(),
            "inverseBindMatrices": accessor,
        }));
    }

    let mut meshes: Vec<Value> = Vec::new();
    // Per mesh: its node and the model-level index of each of its targets.
    let mut morph_nodes: Vec<(usize, Vec<Option<usize>>)> = Vec::new();
    for primitive in &model.primitives {
        let targets: Vec<Option<usize>> = primitive
            .mesh
            .morph_targets
            .iter()
            .map(|target| model.morph_index(&target.name))
            .collect();
        meshes.push(mesh_json(primitive, model, &targets, &mut bin, &mut used));
        let mut node = json!({ "mesh": meshes.len() - 1 });
        if let Some(name) = &primitive.name {
            node["name"] = json!(name);
        }
        if primitive.mesh.is_skinned() && !skins.is_empty() {
            node["skin"] = json!(0);
        } else if primitive.transform != Mat4::IDENTITY.to_cols_array_2d() {
            node["matrix"] = json!(primitive.transform.as_flattened());
        }
        nodes.push(node);
        scene_nodes.push(nodes.len() - 1);
        if !targets.is_empty() {
            morph_nodes.push((nodes.len() - 1, targets));
        }
    }

    let animations: Vec<Value> = model
        .animations
        .iter()
        .map(|clip| animation_json(clip, model, &morph_nodes, &mut bin))
        .collect();

    let mut asset = json!({ "version": "2.0", "generator": "Ackee Engine" });
    if let Some(copyright) = &model.copyright {
        asset["copyright"] = json!(copyright);
    }
    let mut root = Map::new();
    root.insert("asset".into(), asset);
    root.insert("scene".into(), json!(0));
    root.insert("scenes".into(), json!([{ "nodes": scene_nodes }]));
    root.insert("nodes".into(), json!(nodes));
    let mut list = |name: &str, values: Vec<Value>| {
        if !values.is_empty() {
            root.insert(name.into(), Value::Array(values));
        }
    };
    list("meshes", meshes);
    list("skins", skins);
    list("animations", animations);
    list("materials", materials);
    list("textures", textures);
    list("images", images);
    if !model.images.is_empty() {
        root.insert("samplers".into(), json!([{}]));
    }
    if !model.variants.is_empty() {
        used.push("KHR_materials_variants");
        let variants: Vec<Value> = model
            .variants
            .iter()
            .map(|name| json!({ "name": name }))
            .collect();
        root.insert(
            "extensions".into(),
            json!({ "KHR_materials_variants": { "variants": variants } }),
        );
    }
    used.sort_unstable();
    used.dedup();
    if !used.is_empty() {
        root.insert("extensionsUsed".into(), json!(used));
    }
    root.insert("accessors".into(), Value::Array(bin.accessors));
    root.insert("bufferViews".into(), Value::Array(bin.views));
    while !bin.data.len().is_multiple_of(4) {
        bin.data.push(0);
    }
    root.insert("buffers".into(), json!([{ "byteLength": bin.data.len() }]));

    let mut text = serde_json::to_vec(&Value::Object(root)).expect("a JSON value serializes");
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let total = 12 + 8 + text.len() + 8 + bin.data.len();
    let mut glb = Vec::with_capacity(total);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&(text.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&text);
    glb.extend_from_slice(&(bin.data.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&bin.data);
    glb
}

fn png(image: &crate::ImageData) -> Vec<u8> {
    use image::ImageEncoder;
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(
            &image.rgba8,
            image.width,
            image.height,
            image::ExtendedColorType::Rgba8,
        )
        .expect("writing a PNG into memory cannot fail");
    bytes
}

fn texture_json(texture: TextureRef) -> Value {
    json!({ "index": texture.image, "texCoord": texture.uv_set })
}

fn material_json(material: &MaterialData, used: &mut Vec<&'static str>) -> Value {
    let mut pbr = json!({
        "baseColorFactor": material.base_color_factor,
        "metallicFactor": material.metallic_factor,
        "roughnessFactor": material.roughness_factor,
    });
    if let Some(texture) = material.base_color_texture {
        let mut info = texture_json(texture);
        if material.texture_transform != TextureTransform::default() {
            used.push("KHR_texture_transform");
            let t = &material.texture_transform;
            info["extensions"] = json!({ "KHR_texture_transform": {
                "offset": t.offset, "rotation": t.rotation, "scale": t.scale,
            }});
        }
        pbr["baseColorTexture"] = info;
    }
    if let Some(texture) = material.metallic_roughness_texture {
        pbr["metallicRoughnessTexture"] = texture_json(texture);
    }
    let mut out = json!({
        "pbrMetallicRoughness": pbr,
        "emissiveFactor": material.emissive_factor,
        "alphaMode": match material.alpha_mode {
            AlphaMode::Opaque => "OPAQUE",
            AlphaMode::Mask => "MASK",
            AlphaMode::Blend => "BLEND",
        },
        "doubleSided": material.double_sided,
    });
    if material.alpha_mode == AlphaMode::Mask {
        out["alphaCutoff"] = json!(material.alpha_cutoff);
    }
    if let Some(name) = &material.name {
        out["name"] = json!(name);
    }
    if let Some(texture) = material.normal_texture {
        let mut info = texture_json(texture);
        info["scale"] = json!(material.normal_scale);
        out["normalTexture"] = info;
    }
    if let Some(texture) = material.occlusion_texture {
        let mut info = texture_json(texture);
        info["strength"] = json!(material.occlusion_strength);
        out["occlusionTexture"] = info;
    }
    if let Some(texture) = material.emissive_texture {
        out["emissiveTexture"] = texture_json(texture);
    }

    let (e, d) = (&material.extensions, MaterialExtensions::default());
    let mut extensions = Map::new();
    let mut add = |name: &'static str, value: Value| {
        used.push(name);
        extensions.insert(name.into(), value);
    };
    if e.clearcoat != 0.0 || e.clearcoat_roughness != 0.0 || material.clearcoat_texture.is_some() {
        let mut value = json!({
            "clearcoatFactor": e.clearcoat,
            "clearcoatRoughnessFactor": e.clearcoat_roughness,
        });
        if let Some(texture) = material.clearcoat_texture {
            value["clearcoatTexture"] = texture_json(texture);
        }
        add("KHR_materials_clearcoat", value);
    }
    if e.sheen_color != [0.0; 3] || e.sheen_roughness != 0.0 || material.sheen_texture.is_some() {
        let mut value = json!({
            "sheenColorFactor": e.sheen_color,
            "sheenRoughnessFactor": e.sheen_roughness,
        });
        if let Some(texture) = material.sheen_texture {
            value["sheenColorTexture"] = texture_json(texture);
        }
        add("KHR_materials_sheen", value);
    }
    if e.specular != d.specular || e.specular_color != d.specular_color {
        add(
            "KHR_materials_specular",
            json!({ "specularFactor": e.specular, "specularColorFactor": e.specular_color }),
        );
    }
    if e.ior != d.ior {
        add("KHR_materials_ior", json!({ "ior": e.ior }));
    }
    if e.emissive_strength != d.emissive_strength {
        add(
            "KHR_materials_emissive_strength",
            json!({ "emissiveStrength": e.emissive_strength }),
        );
    }
    if e.anisotropy != 0.0 || e.anisotropy_rotation != 0.0 {
        add(
            "KHR_materials_anisotropy",
            json!({
                "anisotropyStrength": e.anisotropy,
                "anisotropyRotation": e.anisotropy_rotation,
            }),
        );
    }
    // The layer map rides on transmission where there is any, and on the volume otherwise.
    let layer_on_transmission = e.transmission != 0.0;
    if layer_on_transmission {
        let mut value = json!({ "transmissionFactor": e.transmission });
        if let Some(texture) = material.layer_texture {
            value["transmissionTexture"] = texture_json(texture);
        }
        add("KHR_materials_transmission", value);
    }
    let volume_differs = e.thickness != 0.0
        || e.attenuation_distance != d.attenuation_distance
        || e.attenuation_color != d.attenuation_color;
    if volume_differs || (!layer_on_transmission && material.layer_texture.is_some()) {
        let mut value = json!({
            "thicknessFactor": e.thickness,
            "attenuationColor": e.attenuation_color,
        });
        if e.attenuation_distance.is_finite() {
            value["attenuationDistance"] = json!(e.attenuation_distance);
        }
        if let (false, Some(texture)) = (layer_on_transmission, material.layer_texture) {
            value["thicknessTexture"] = texture_json(texture);
        }
        add("KHR_materials_volume", value);
    }
    if e.iridescence != 0.0 {
        add(
            "KHR_materials_iridescence",
            json!({
                "iridescenceFactor": e.iridescence,
                "iridescenceIor": e.iridescence_ior,
                "iridescenceThicknessMinimum": e.iridescence_thickness_min,
                "iridescenceThicknessMaximum": e.iridescence_thickness_max,
            }),
        );
    }
    if material.unlit {
        add("KHR_materials_unlit", json!({}));
    }
    if !extensions.is_empty() {
        out["extensions"] = Value::Object(extensions);
    }
    out
}

fn mesh_json(
    primitive: &Primitive,
    model: &ModelData,
    targets: &[Option<usize>],
    bin: &mut Bin,
    used: &mut Vec<&'static str>,
) -> Value {
    let mesh = &primitive.mesh;
    let count = mesh.positions.len();
    let mut attributes = Map::new();
    let mut attribute = |name: &str, accessor: usize| {
        attributes.insert(name.into(), json!(accessor));
    };
    attribute(
        "POSITION",
        bin.floats(&mesh.positions, Some(ARRAY_BUFFER), true),
    );
    if mesh.normals.len() == count {
        attribute(
            "NORMAL",
            bin.floats(&mesh.normals, Some(ARRAY_BUFFER), false),
        );
    }
    if mesh.tangents.len() == count {
        attribute(
            "TANGENT",
            bin.floats(&mesh.tangents, Some(ARRAY_BUFFER), false),
        );
    }
    if mesh.uvs.len() == count {
        attribute(
            "TEXCOORD_0",
            bin.floats(&mesh.uvs, Some(ARRAY_BUFFER), false),
        );
    }
    if mesh.uvs1.len() == count {
        attribute(
            "TEXCOORD_1",
            bin.floats(&mesh.uvs1, Some(ARRAY_BUFFER), false),
        );
    }
    if mesh.colors.len() == count {
        attribute(
            "COLOR_0",
            bin.floats(&mesh.colors, Some(ARRAY_BUFFER), false),
        );
    }
    if mesh.cloth.len() == count {
        let accessor = bin.scalars(&mesh.cloth, false);
        bin.views[bin.accessors[accessor]["bufferView"].as_u64().unwrap_or(0) as usize]["target"] =
            json!(ARRAY_BUFFER);
        attribute("_CLOTH", accessor);
    }
    if mesh.is_skinned() {
        attribute("JOINTS_0", bin.joints(&mesh.joints));
        attribute(
            "WEIGHTS_0",
            bin.floats(&mesh.weights, Some(ARRAY_BUFFER), false),
        );
        if mesh.has_eight_influences() {
            attribute("JOINTS_1", bin.joints(&mesh.joints1));
            attribute(
                "WEIGHTS_1",
                bin.floats(&mesh.weights1, Some(ARRAY_BUFFER), false),
            );
        }
        if mesh.has_twelve_influences() {
            attribute("JOINTS_2", bin.joints(&mesh.joints2));
            attribute(
                "WEIGHTS_2",
                bin.floats(&mesh.weights2, Some(ARRAY_BUFFER), false),
            );
        }
    }
    let mut out = json!({
        "attributes": attributes,
        "indices": bin.indices(&mesh.indices),
        "mode": 4,
    });
    if let Some(material) = primitive.material {
        out["material"] = json!(material);
    }
    if !mesh.morph_targets.is_empty() {
        let list: Vec<Value> = mesh
            .morph_targets
            .iter()
            .map(|target| target_json(target, count, bin))
            .collect();
        out["targets"] = json!(list);
    }
    if !primitive.variant_materials.is_empty() {
        used.push("KHR_materials_variants");
        // One mapping per material, naming the variants that wear it.
        let mut materials: Vec<usize> = primitive
            .variant_materials
            .iter()
            .map(|&(_, material)| material)
            .collect();
        materials.sort_unstable();
        materials.dedup();
        let mappings: Vec<Value> = materials
            .into_iter()
            .map(|material| {
                let variants: Vec<usize> = primitive
                    .variant_materials
                    .iter()
                    .filter(|(_, m)| *m == material)
                    .map(|(variant, _)| *variant)
                    .collect();
                json!({ "material": material, "variants": variants })
            })
            .collect();
        out["extensions"] = json!({ "KHR_materials_variants": { "mappings": mappings } });
    }

    let mut value = json!({ "primitives": [out] });
    if let Some(name) = &primitive.name {
        value["name"] = json!(name);
    }
    if !mesh.morph_targets.is_empty() {
        let names: Vec<&str> = mesh.morph_targets.iter().map(|t| t.name.as_str()).collect();
        value["extras"] = json!({ "targetNames": names });
        let weights: Vec<f32> = targets
            .iter()
            .map(|target| {
                target
                    .and_then(|t| model.morph_defaults.get(t))
                    .copied()
                    .unwrap_or(0.0)
            })
            .collect();
        value["weights"] = json!(weights);
    }
    value
}

fn target_json(target: &MorphTarget, count: usize, bin: &mut Bin) -> Value {
    let mut out = Map::new();
    out.insert(
        "POSITION".into(),
        json!(bin.deltas(count, &target.indices, &target.positions, true)),
    );
    if target.normals.len() == target.indices.len() && !target.normals.is_empty() {
        out.insert(
            "NORMAL".into(),
            json!(bin.deltas(count, &target.indices, &target.normals, false)),
        );
    }
    if target.tangents.len() == target.indices.len() && !target.tangents.is_empty() {
        out.insert(
            "TANGENT".into(),
            json!(bin.deltas(count, &target.indices, &target.tangents, false)),
        );
    }
    Value::Object(out)
}

fn animation_json(
    clip: &AnimationClip,
    model: &ModelData,
    morph_nodes: &[(usize, Vec<Option<usize>>)],
    bin: &mut Bin,
) -> Value {
    let mut samplers: Vec<Value> = Vec::new();
    let mut channels: Vec<Value> = Vec::new();
    for channel in &clip.channels {
        let input = bin.scalars(&channel.times, true);
        let flat3 = |keys: &[[glam::Vec3; 3]]| -> Vec<[f32; 3]> {
            keys.iter().flatten().map(|v| v.to_array()).collect()
        };
        let (path, output, cubic) = match &channel.values {
            Keyframes::Translation(v) => {
                let v: Vec<[f32; 3]> = v.iter().map(|v| v.to_array()).collect();
                ("translation", bin.floats(&v, None, false), false)
            }
            Keyframes::Rotation(v) => {
                let v: Vec<[f32; 4]> = v.iter().map(|q| q.to_array()).collect();
                ("rotation", bin.floats(&v, None, false), false)
            }
            Keyframes::Scale(v) => {
                let v: Vec<[f32; 3]> = v.iter().map(|v| v.to_array()).collect();
                ("scale", bin.floats(&v, None, false), false)
            }
            Keyframes::CubicTranslation(keys) => {
                ("translation", bin.floats(&flat3(keys), None, false), true)
            }
            Keyframes::CubicRotation(keys) => {
                let v: Vec<[f32; 4]> = keys.iter().flatten().map(|q| q.to_array()).collect();
                ("rotation", bin.floats(&v, None, false), true)
            }
            Keyframes::CubicScale(keys) => ("scale", bin.floats(&flat3(keys), None, false), true),
        };
        let interpolation = if cubic {
            "CUBICSPLINE"
        } else if channel.step {
            "STEP"
        } else {
            "LINEAR"
        };
        samplers.push(json!({ "input": input, "output": output, "interpolation": interpolation }));
        channels.push(json!({
            "sampler": samplers.len() - 1,
            "target": { "node": channel.joint, "path": path },
        }));
    }

    // glTF keys all of a mesh's weights together: sample each mesh's targets on the union of
    // the times its channels key.
    for (node, targets) in morph_nodes {
        let driving: Vec<&crate::animation::MorphChannel> = clip
            .morph_channels
            .iter()
            .filter(|channel| targets.contains(&Some(channel.target)))
            .collect();
        if driving.is_empty() {
            continue;
        }
        let mut times: Vec<f32> = driving
            .iter()
            .flat_map(|c| c.times.iter().copied())
            .collect();
        times.sort_by(f32::total_cmp);
        times.dedup();
        let values: Vec<f32> = times
            .iter()
            .flat_map(|&time| targets.iter().map(move |target| (time, *target)))
            .map(|(time, target)| {
                let default = target
                    .and_then(|t| model.morph_defaults.get(t))
                    .copied()
                    .unwrap_or(0.0);
                driving
                    .iter()
                    .find(|c| Some(c.target) == target)
                    .and_then(|c| c.sample(time))
                    .unwrap_or(default)
            })
            .collect();
        let input = bin.scalars(&times, true);
        let output = bin.scalars(&values, false);
        let step = driving.iter().all(|c| c.step);
        samplers.push(json!({
            "input": input,
            "output": output,
            "interpolation": if step { "STEP" } else { "LINEAR" },
        }));
        channels.push(json!({
            "sampler": samplers.len() - 1,
            "target": { "node": node, "path": "weights" },
        }));
    }
    json!({ "name": clip.name, "samplers": samplers, "channels": channels })
}
