//! Compressed and quantized glTF: meshopt, Draco, mesh quantization and Basis Universal
//! textures, each made here from a cube with the codec's own encoder (or by hand where there
//! is none), imported through the pipeline and compared with the plain cube.
#![expect(unsafe_code, reason = "meshoptimizer's encoders are C functions")]

use std::path::{Path, PathBuf};

use ackee_asset::{MaterialData, MeshData, ModelData, Primitive};
use ackee_import::{ImportRequest, Imported};
use glam::{Mat3, Mat4, Vec2, Vec3};
use serde_json::{Value, json};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ackee-import-compressed-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cube() -> MeshData {
    MeshData::cube(1.0)
}

/// The plain cube as the engine imports it: the reference every codec is held to.
fn plain_model() -> ModelData {
    let mut model = ModelData::default();
    model.materials.push(MaterialData::default());
    model.primitives.push(Primitive::new(
        cube(),
        Some(0),
        Mat4::IDENTITY.to_cols_array_2d(),
    ));
    ackee_asset::load_gltf_slice("plain.glb", &ackee_asset::export_glb(&model)).unwrap()
}

/// A `.glb` from a JSON document and its binary chunk.
fn glb(document: &Value, bin: &[u8]) -> Vec<u8> {
    let mut text = serde_json::to_vec(document).unwrap();
    text.resize(text.len().next_multiple_of(4), b' ');
    let mut bin = bin.to_vec();
    bin.resize(bin.len().next_multiple_of(4), 0);
    let mut out = Vec::new();
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&((12 + 8 + text.len() + 8 + bin.len()) as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&text);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    out
}

/// Appends `bytes` to `bin` on a four-byte boundary and returns where they start.
fn append(bin: &mut Vec<u8>, bytes: &[u8]) -> usize {
    bin.resize(bin.len().next_multiple_of(4), 0);
    let offset = bin.len();
    bin.extend_from_slice(bytes);
    offset
}

fn bounds(positions: &[[f32; 3]]) -> (Vec<f32>, Vec<f32>) {
    let mut min = vec![f32::MAX; 3];
    let mut max = vec![f32::MIN; 3];
    for p in positions {
        for k in 0..3 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }
    (min, max)
}

/// Imports `source` twice into two folders, checks the two `.glb`s are byte-identical, and
/// returns the first import with the model loaded back from what it wrote.
fn import_twice(dir: &Path, source: &Path) -> (Imported, ModelData) {
    let first = ackee_import::import(&ImportRequest::new(source, dir.join("a"))).unwrap();
    let second = ackee_import::import(&ImportRequest::new(source, dir.join("b"))).unwrap();
    assert!(!first.copied, "a decoded file is rewritten, never copied");
    let bytes = std::fs::read(&first.model_path).unwrap();
    assert_eq!(bytes, std::fs::read(&second.model_path).unwrap());
    let model = ackee_asset::load_gltf(&first.model_path).unwrap();
    (first, model)
}

/// One corner of a triangle in world space.
#[derive(Debug, Clone, Copy)]
struct Corner {
    position: Vec3,
    normal: Vec3,
    uv: Vec2,
}

fn triangles(model: &ModelData) -> Vec<[Corner; 3]> {
    let mut out = Vec::new();
    for primitive in &model.primitives {
        let transform = Mat4::from_cols_array_2d(&primitive.transform);
        let normal_matrix = Mat3::from_mat4(transform).inverse().transpose();
        let mesh = &primitive.mesh;
        let corner = |i: u32| {
            let i = i as usize;
            Corner {
                position: transform.transform_point3(Vec3::from(mesh.positions[i])),
                normal: (normal_matrix * Vec3::from(mesh.normals[i])).normalize(),
                uv: Vec2::from(mesh.uvs[i]),
            }
        };
        for t in mesh.indices.chunks(3) {
            out.push([corner(t[0]), corner(t[1]), corner(t[2])]);
        }
    }
    out
}

/// Whether two triangle lists are the same triangles, in any order and starting from any
/// corner (but with the same winding), within the tolerances a codec's quantization leaves.
fn assert_same_geometry(
    actual: &ModelData,
    expected: &ModelData,
    position: f32,
    normal: f32,
    uv: f32,
) {
    let actual = triangles(actual);
    let mut expected = triangles(expected);
    assert_eq!(actual.len(), expected.len(), "triangle count");
    let close = |a: &Corner, b: &Corner| {
        a.position.distance(b.position) <= position
            && a.normal.distance(b.normal) <= normal
            && a.uv.distance(b.uv) <= uv
    };
    for triangle in &actual {
        let found = expected.iter().position(|candidate| {
            (0..3).any(|r| (0..3).all(|k| close(&triangle[k], &candidate[(k + r) % 3])))
        });
        let index = found.unwrap_or_else(|| panic!("no plain triangle matches {triangle:?}"));
        expected.swap_remove(index);
    }
}

// ---------------------------------------------------------------------------------------------
// KHR_mesh_quantization

/// The cube with positions as 16-bit integers in millimetres (undone by the node's scale),
/// normals as normalized bytes and texture coordinates as normalized signed shorts: three
/// forms the core specification does not allow.
fn quantized_cube() -> Vec<u8> {
    let mesh = cube();
    let mut bin = Vec::new();
    let mut positions = Vec::new();
    for p in &mesh.positions {
        for &c in p {
            positions.extend_from_slice(&((c * 1000.0).round() as i16).to_le_bytes());
        }
        positions.extend_from_slice(&[0, 0]);
    }
    let mut normals = Vec::new();
    for n in &mesh.normals {
        for &c in n {
            normals.push((c * 127.0).round() as i8 as u8);
        }
        normals.push(0);
    }
    let mut uvs = Vec::new();
    for uv in &mesh.uvs {
        for &c in uv {
            uvs.extend_from_slice(&((c * 32767.0).round() as i16).to_le_bytes());
        }
    }
    let indices: Vec<u8> = mesh
        .indices
        .iter()
        .flat_map(|&i| (i as u16).to_le_bytes())
        .collect();
    let views = [
        (append(&mut bin, &positions), positions.len(), Some(8)),
        (append(&mut bin, &normals), normals.len(), Some(4)),
        (append(&mut bin, &uvs), uvs.len(), None),
        (append(&mut bin, &indices), indices.len(), None),
    ];
    let count = mesh.positions.len();
    let document = json!({
        "asset": { "version": "2.0" },
        "extensionsUsed": ["KHR_mesh_quantization"],
        "extensionsRequired": ["KHR_mesh_quantization"],
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0, "scale": [0.001, 0.001, 0.001] }],
        "meshes": [{ "primitives": [{
            "attributes": { "POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2 },
            "indices": 3,
            "material": 0,
        }]}],
        "materials": [{ "pbrMetallicRoughness": {} }],
        "accessors": [
            { "bufferView": 0, "componentType": 5122, "count": count, "type": "VEC3",
              "min": [-500, -500, -500], "max": [500, 500, 500] },
            { "bufferView": 1, "componentType": 5120, "normalized": true, "count": count,
              "type": "VEC3" },
            { "bufferView": 2, "componentType": 5122, "normalized": true, "count": count,
              "type": "VEC2" },
            { "bufferView": 3, "componentType": 5123, "count": mesh.indices.len(),
              "type": "SCALAR" },
        ],
        "bufferViews": views.iter().map(|&(offset, length, stride)| {
            let mut view = json!({ "buffer": 0, "byteOffset": offset, "byteLength": length });
            if let Some(stride) = stride {
                view["byteStride"] = json!(stride);
            }
            view
        }).collect::<Vec<_>>(),
        "buffers": [{ "byteLength": bin.len().next_multiple_of(4) }],
    });
    glb(&document, &bin)
}

#[test]
fn a_quantized_cube_imports_as_the_plain_one() {
    let dir = scratch("quantized");
    let source = dir.join("cube.glb");
    std::fs::write(&source, quantized_cube()).unwrap();
    let (_, model) = import_twice(&dir, &source);
    // Millimetres, and 1/127 for a unit normal; texture coordinates of 0 and 1 are exact.
    assert_same_geometry(&model, &plain_model(), 1e-6, 1e-6, 1e-4);
}

// ---------------------------------------------------------------------------------------------
// EXT_meshopt_compression

fn meshopt_vertices(data: &[u8], count: usize, stride: usize) -> Vec<u8> {
    // SAFETY: the buffer is sized by meshoptimizer's own bound and `data` holds
    // `count * stride` bytes.
    unsafe {
        let bound = meshopt::ffi::meshopt_encodeVertexBufferBound(count, stride);
        let mut out = vec![0u8; bound];
        // Version 0: what EXT_meshopt_compression allows.
        let size = meshopt::ffi::meshopt_encodeVertexBufferLevel(
            out.as_mut_ptr(),
            out.len(),
            data.as_ptr().cast(),
            count,
            stride,
            2,
            0,
        );
        assert!(size > 0);
        out.truncate(size);
        out
    }
}

/// The cube with float positions, octahedral-filtered byte normals (so it needs quantization
/// too), exponential-filtered texture coordinates and a triangle-coded index buffer, all in
/// meshopt streams, with a fallback buffer that has no data.
fn meshopt_cube() -> Vec<u8> {
    let mesh = cube();
    let count = mesh.positions.len();
    let positions: Vec<u8> = mesh
        .positions
        .iter()
        .flatten()
        .flat_map(|c| c.to_le_bytes())
        .collect();
    let mut normals = vec![0u8; count * 4];
    let normal_input: Vec<f32> = mesh
        .normals
        .iter()
        .flat_map(|n| [n[0], n[1], n[2], 0.0])
        .collect();
    let uv_input: Vec<f32> = mesh.uvs.iter().flatten().copied().collect();
    let mut uvs = vec![0u8; count * 8];
    // SAFETY: each destination holds `count * stride` bytes, and each input `count` vectors
    // of the four (or two) floats the filter reads.
    unsafe {
        meshopt::ffi::meshopt_encodeFilterOct(
            normals.as_mut_ptr().cast(),
            count,
            4,
            8,
            normal_input.as_ptr(),
        );
        meshopt::ffi::meshopt_encodeFilterExp(
            uvs.as_mut_ptr().cast(),
            count,
            8,
            15,
            uv_input.as_ptr(),
            meshopt::ffi::meshopt_EncodeExpMode_meshopt_EncodeExpSeparate,
        );
    }
    let indices = meshopt::encode_index_buffer(&mesh.indices, count).unwrap();

    let streams = [
        (
            meshopt_vertices(&positions, count, 12),
            12,
            count,
            "ATTRIBUTES",
            "NONE",
        ),
        (
            meshopt_vertices(&normals, count, 4),
            4,
            count,
            "ATTRIBUTES",
            "OCTAHEDRAL",
        ),
        (
            meshopt_vertices(&uvs, count, 8),
            8,
            count,
            "ATTRIBUTES",
            "EXPONENTIAL",
        ),
        (indices, 2, mesh.indices.len(), "TRIANGLES", "NONE"),
    ];
    let mut bin = Vec::new();
    let mut fallback = 0;
    let mut views = Vec::new();
    for (data, stride, count, mode, filter) in &streams {
        let offset = append(&mut bin, data);
        let length = count * stride;
        let mut view = json!({
            "buffer": 1,
            "byteOffset": fallback,
            "byteLength": length,
            "extensions": { "EXT_meshopt_compression": {
                "buffer": 0, "byteOffset": offset, "byteLength": data.len(),
                "byteStride": stride, "count": count, "mode": mode, "filter": filter,
            }},
        });
        if *mode == "ATTRIBUTES" {
            view["byteStride"] = json!(stride);
        }
        views.push(view);
        fallback = (fallback + length).next_multiple_of(4);
    }
    let (min, max) = bounds(&mesh.positions);
    let document = json!({
        "asset": { "version": "2.0" },
        "extensionsUsed": ["EXT_meshopt_compression", "KHR_mesh_quantization"],
        "extensionsRequired": ["EXT_meshopt_compression", "KHR_mesh_quantization"],
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0 }],
        "meshes": [{ "primitives": [{
            "attributes": { "POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2 },
            "indices": 3,
        }]}],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": count, "type": "VEC3",
              "min": min, "max": max },
            { "bufferView": 1, "componentType": 5120, "normalized": true, "count": count,
              "type": "VEC3" },
            { "bufferView": 2, "componentType": 5126, "count": count, "type": "VEC2" },
            { "bufferView": 3, "componentType": 5123, "count": mesh.indices.len(),
              "type": "SCALAR" },
        ],
        "bufferViews": views,
        "buffers": [
            { "byteLength": bin.len().next_multiple_of(4) },
            { "byteLength": fallback,
              "extensions": { "EXT_meshopt_compression": { "fallback": true } } },
        ],
    });
    glb(&document, &bin)
}

#[test]
fn a_meshopt_cube_imports_as_the_plain_one() {
    let dir = scratch("meshopt");
    let source = dir.join("cube.glb");
    std::fs::write(&source, meshopt_cube()).unwrap();
    let (_, model) = import_twice(&dir, &source);
    // Positions and indices are lossless; the octahedral normals have eight bits and the
    // exponential coordinates fifteen.
    assert_same_geometry(&model, &plain_model(), 1e-6, 0.02, 1e-4);
}

// ---------------------------------------------------------------------------------------------
// KHR_draco_mesh_compression

fn draco_cube() -> Vec<u8> {
    use draco_core::encoder_buffer::EncoderBuffer;
    use draco_core::encoder_options::EncoderOptions;
    use draco_core::mesh_encoder::MeshEncoder;
    use draco_core::{DataType, GeometryAttributeType, Mesh, PointAttribute, PointIndex};

    let source = cube();
    let count = source.positions.len();
    let mut mesh = Mesh::new();
    let mut add = |kind, components: u8, values: Vec<f32>| {
        let mut attribute = PointAttribute::new();
        attribute.init(kind, components, DataType::Float32, false, count);
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        attribute.buffer_mut().write(0, &bytes);
        mesh.add_attribute(attribute)
    };
    let position = add(
        GeometryAttributeType::Position,
        3,
        source.positions.iter().flatten().copied().collect(),
    );
    let normal = add(
        GeometryAttributeType::Normal,
        3,
        source.normals.iter().flatten().copied().collect(),
    );
    let uv = add(
        GeometryAttributeType::TexCoord,
        2,
        source.uvs.iter().flatten().copied().collect(),
    );
    for t in source.indices.chunks(3) {
        mesh.add_face([PointIndex(t[0]), PointIndex(t[1]), PointIndex(t[2])]);
    }
    let mut options = EncoderOptions::new();
    options.set_attribute_int(position, "quantization_bits", 14);
    options.set_attribute_int(normal, "quantization_bits", 10);
    options.set_attribute_int(uv, "quantization_bits", 12);
    let mut encoder = MeshEncoder::new();
    encoder.set_mesh(mesh);
    let mut buffer = EncoderBuffer::new();
    let info = encoder.encode_with_info(&options, &mut buffer).unwrap();
    let id = |kind| {
        info.attributes
            .iter()
            .find(|a| a.attribute_type == kind)
            .unwrap()
            .unique_id
    };

    let mut bin = Vec::new();
    let offset = append(&mut bin, buffer.data());
    let points = info.num_encoded_points;
    let (min, max) = bounds(&source.positions);
    let document = json!({
        "asset": { "version": "2.0" },
        "extensionsUsed": ["KHR_draco_mesh_compression"],
        "extensionsRequired": ["KHR_draco_mesh_compression"],
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0 }],
        "meshes": [{ "primitives": [{
            "attributes": { "POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2 },
            "indices": 3,
            "extensions": { "KHR_draco_mesh_compression": {
                "bufferView": 0,
                "attributes": {
                    "POSITION": id(GeometryAttributeType::Position),
                    "NORMAL": id(GeometryAttributeType::Normal),
                    "TEXCOORD_0": id(GeometryAttributeType::TexCoord),
                },
            }},
        }]}],
        "accessors": [
            { "componentType": 5126, "count": points, "type": "VEC3", "min": min, "max": max },
            { "componentType": 5126, "count": points, "type": "VEC3" },
            { "componentType": 5126, "count": points, "type": "VEC2" },
            { "componentType": 5123, "count": source.indices.len(), "type": "SCALAR" },
        ],
        "bufferViews": [{ "buffer": 0, "byteOffset": offset, "byteLength": buffer.data().len() }],
        "buffers": [{ "byteLength": bin.len().next_multiple_of(4) }],
    });
    glb(&document, &bin)
}

#[test]
fn a_draco_cube_imports_as_the_plain_one() {
    let dir = scratch("draco");
    let source = dir.join("cube.glb");
    std::fs::write(&source, draco_cube()).unwrap();
    let (_, model) = import_twice(&dir, &source);
    // Fourteen bits over a unit cube, ten for normals, twelve for texture coordinates.
    assert_same_geometry(&model, &plain_model(), 1e-3, 0.01, 1e-3);
}

// ---------------------------------------------------------------------------------------------
// KHR_texture_basisu

/// A UASTC block of one colour: mode 8, whose code is five bits, then R, G, B and A.
fn uastc_solid(rgba: [u8; 4]) -> [u8; 16] {
    let [r, g, b, a] = rgba.map(u128::from);
    (0x17 | r << 5 | g << 13 | b << 21 | a << 29).to_le_bytes()
}

/// The smallest KTX2 a Basis Universal transcoder reads: one level of UASTC blocks, a basic
/// data format descriptor and nothing else, optionally zstd-supercompressed.
fn ktx2_uastc(width: u32, height: u32, blocks: &[[u8; 16]], zstd: bool) -> Vec<u8> {
    let level: Vec<u8> = blocks.concat();
    let (scheme, payload) = if zstd {
        (2u32, zstd::encode_all(&level[..], 3).unwrap())
    } else {
        (0, level.clone())
    };
    let dfd_offset = 80 + 24;
    let dfd_length = 44u32;
    let data_offset = (dfd_offset + dfd_length as usize).next_multiple_of(16);
    let mut out = Vec::new();
    out.extend_from_slice(b"\xABKTX 20\xBB\r\n\x1A\n");
    for word in [0, 1, width, height, 0, 0, 1, 1, scheme] {
        out.extend_from_slice(&u32::to_le_bytes(word));
    }
    for word in [dfd_offset as u32, dfd_length, 0, 0] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.extend_from_slice(&[0; 16]); // no supercompression global data
    for word in [data_offset as u64, payload.len() as u64, level.len() as u64] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    // The descriptor: its size; a basic block (vendor 0, type 0, version 2, 40 bytes); the
    // UASTC colour model, BT.709 primaries, sRGB transfer; 4x4 texel blocks of 16 bytes;
    // and one sample, all 128 bits of the RGB channel.
    for word in [
        dfd_length,
        0,
        2 | 40 << 16,
        166 | 1 << 8 | 2 << 16,
        3 | 3 << 8,
        16,
        0,
        127 << 16,
        0,
        0,
        u32::MAX,
    ] {
        out.extend_from_slice(&u32::to_le_bytes(word));
    }
    out.resize(data_offset, 0);
    out.extend_from_slice(&payload);
    out
}

const COLOURS: [[u8; 4]; 4] = [
    [255, 0, 0, 255],
    [0, 255, 0, 255],
    [0, 0, 255, 255],
    [255, 255, 255, 255],
];

/// The plain cube with a base colour texture that exists only as KTX2: 8x8 texels, one
/// colour per 4x4 block.
fn basisu_cube(zstd: bool) -> Vec<u8> {
    let mut model = ModelData::default();
    model.materials.push(MaterialData::default());
    model.primitives.push(Primitive::new(
        cube(),
        Some(0),
        Mat4::IDENTITY.to_cols_array_2d(),
    ));
    let plain = ackee_asset::export_glb(&model);
    let json_length = u32::from_le_bytes(plain[12..16].try_into().unwrap()) as usize;
    let mut document: Value = serde_json::from_slice(&plain[20..20 + json_length]).unwrap();
    let bin_start = 20 + json_length;
    let bin_length = u32::from_le_bytes(plain[bin_start..bin_start + 4].try_into().unwrap());
    let mut bin = plain[bin_start + 8..bin_start + 8 + bin_length as usize].to_vec();

    let blocks = COLOURS.map(uastc_solid);
    let ktx2 = ktx2_uastc(8, 8, &blocks, zstd);
    let offset = append(&mut bin, &ktx2);
    let views = document["bufferViews"].as_array_mut().unwrap();
    views.push(json!({ "buffer": 0, "byteOffset": offset, "byteLength": ktx2.len() }));
    let view = views.len() - 1;
    document["images"] = json!([{ "bufferView": view, "mimeType": "image/ktx2" }]);
    document["textures"] = json!([{ "extensions": { "KHR_texture_basisu": { "source": 0 } } }]);
    document["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"] = json!({ "index": 0 });
    document["buffers"][0]["byteLength"] = json!(bin.len().next_multiple_of(4));
    document["extensionsUsed"] = json!(["KHR_texture_basisu"]);
    document["extensionsRequired"] = json!(["KHR_texture_basisu"]);
    glb(&document, &bin)
}

#[test]
fn a_uastc_texture_imports_as_its_pixels() {
    for zstd in [false, true] {
        let dir = scratch(if zstd { "uastc-zstd" } else { "uastc" });
        let source = dir.join("cube.glb");
        std::fs::write(&source, basisu_cube(zstd)).unwrap();
        let (_, model) = import_twice(&dir, &source);
        assert_same_geometry(&model, &plain_model(), 1e-6, 1e-6, 1e-6);

        let texture = model.materials[0]
            .base_color_texture
            .expect("a base colour map");
        let image = model.images[texture.image].image();
        assert_eq!((image.width, image.height), (8, 8));
        for y in 0..8 {
            for x in 0..8 {
                let block = (y / 4) * 2 + x / 4;
                let at = (y * 8 + x) * 4;
                assert_eq!(
                    image.rgba8[at..at + 4],
                    COLOURS[block],
                    "texel ({x}, {y}), zstd {zstd}"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// What is not decoded, and the extensions accepted as they are

#[test]
fn an_extension_nothing_decodes_is_named() {
    let dir = scratch("unknown-extension");
    let mut document: Value = json!({
        "asset": { "version": "2.0" },
        "extensionsUsed": ["EXT_meshopt_compression", "EXT_mesh_gpu_instancing"],
        "extensionsRequired": ["EXT_meshopt_compression", "EXT_mesh_gpu_instancing"],
    });
    let source = dir.join("scene.gltf");
    std::fs::write(&source, serde_json::to_vec(&document).unwrap()).unwrap();
    let error = ackee_import::import(&ImportRequest::new(&source, dir.join("out"))).unwrap_err();
    let message = error.to_string();
    assert!(message.contains("EXT_mesh_gpu_instancing"), "{message}");
    assert!(!message.contains("EXT_meshopt_compression"), "{message}");

    // The engine's own loader, given the compressed file loose, names the fix.
    document["extensionsUsed"] = json!(["EXT_meshopt_compression"]);
    document["extensionsRequired"] = json!(["EXT_meshopt_compression"]);
    std::fs::write(&source, serde_json::to_vec(&document).unwrap()).unwrap();
    let error = ackee_asset::load_gltf(&source).unwrap_err().to_string();
    assert!(error.contains("EXT_meshopt_compression"), "{error}");
    assert!(error.contains("ackee import"), "{error}");
}

#[test]
fn unlit_materials_and_punctual_lights_are_accepted() {
    let dir = scratch("unlit-lights");
    let mut model = ModelData::default();
    model.materials.push(MaterialData {
        unlit: true,
        ..Default::default()
    });
    model.primitives.push(Primitive::new(
        cube(),
        Some(0),
        Mat4::IDENTITY.to_cols_array_2d(),
    ));
    let plain = ackee_asset::export_glb(&model);
    let json_length = u32::from_le_bytes(plain[12..16].try_into().unwrap()) as usize;
    let mut document: Value = serde_json::from_slice(&plain[20..20 + json_length]).unwrap();
    assert!(
        document["materials"][0]["extensions"]["KHR_materials_unlit"].is_object(),
        "the exporter writes the unlit flag"
    );
    let bin_start = 20 + json_length;
    let bin_length = u32::from_le_bytes(plain[bin_start..bin_start + 4].try_into().unwrap());
    let bin = plain[bin_start + 8..bin_start + 8 + bin_length as usize].to_vec();
    document["extensions"] = json!({ "KHR_lights_punctual": { "lights": [
        { "type": "point", "color": [1.0, 0.9, 0.8], "intensity": 10.0 },
        { "type": "spot", "spot": {} },
    ]}});
    document["extensionsUsed"] = json!(["KHR_lights_punctual", "KHR_materials_unlit"]);
    document["extensionsRequired"] = json!(["KHR_lights_punctual", "KHR_materials_unlit"]);
    let source = dir.join("lamp.glb");
    std::fs::write(&source, glb(&document, &bin)).unwrap();

    let imported = ackee_import::import(&ImportRequest::new(&source, dir.join("out"))).unwrap();
    assert!(
        imported
            .warnings
            .iter()
            .any(|w| w.contains("2 punctual lights")),
        "{:?}",
        imported.warnings
    );
    let loaded = ackee_asset::load_gltf(&imported.model_path).unwrap();
    assert!(loaded.materials[0].unlit);
}
