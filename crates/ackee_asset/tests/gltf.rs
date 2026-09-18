use std::path::PathBuf;

use ackee_asset::{MeshData, TextureRef, load_gltf};

fn sample(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/assets")
        .join(name)
}

#[test]
fn loads_sample_cube_with_texture() {
    let model = load_gltf(sample("cube.gltf")).expect("sample cube loads");
    assert_eq!(model.primitives.len(), 1);
    let primitive = &model.primitives[0];
    // Importing builds meshlets, so the mesh to compare with has to have them too.
    let mut expected = MeshData::cube(1.0);
    expected.build_meshlets();
    assert_eq!(primitive.mesh, expected, "round-trips the generated mesh");
    assert!(
        primitive.mesh.meshlets.is_some(),
        "a loose glTF file builds its meshlets at import"
    );

    let material = &model.materials[primitive.material.expect("has a material")];
    assert_eq!(material.name.as_deref(), Some("Checker"));
    let texture = material
        .base_color_texture
        .expect("has a base color texture");
    assert_eq!(texture.uv_set, 0);
    let image = model.images[texture.image].image();
    assert_eq!((image.width, image.height), (256, 256));
    assert_eq!(image.rgba8.len(), 256 * 256 * 4);
    assert_ne!(
        image.pixel(40, 40),
        image.pixel(72, 40),
        "neighbouring tiles differ"
    );
}

#[test]
fn missing_file_is_an_error() {
    let err = load_gltf(sample("does_not_exist.gltf")).unwrap_err();
    assert!(err.to_string().contains("does_not_exist.gltf"), "{err}");
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [0, 1, 2].map(|i| u32::from(chunk.get(i).copied().unwrap_or(0)));
        let n = (b[0] << 16) | (b[1] << 8) | b[2];
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A quad with two UV sets and every glTF material map, without tangents.
fn mapped_quad_gltf() -> String {
    let positions: [[f32; 3]; 4] = [
        [-1.0, 0.0, -1.0],
        [-1.0, 0.0, 1.0],
        [1.0, 0.0, 1.0],
        [1.0, 0.0, -1.0],
    ];
    let normals = [[0.0f32, 1.0, 0.0]; 4];
    let uvs: [[f32; 2]; 4] = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
    let uvs1: [[f32; 2]; 4] = [[0.5, 0.5], [0.5, 1.0], [1.0, 1.0], [1.0, 0.5]];
    let indices: [u16; 6] = [0, 1, 2, 0, 2, 3];
    let mut buffer = Vec::new();
    for v in positions.iter().flatten().chain(normals.iter().flatten()) {
        buffer.extend_from_slice(&v.to_le_bytes());
    }
    for v in uvs.iter().flatten().chain(uvs1.iter().flatten()) {
        buffer.extend_from_slice(&v.to_le_bytes());
    }
    for i in indices {
        buffer.extend_from_slice(&i.to_le_bytes());
    }
    buffer.extend_from_slice(&[0, 0]);
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(2, 2, image::Rgba([128, 128, 255, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    format!(
        r#"{{
  "asset": {{ "version": "2.0" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0] }}],
  "nodes": [{{ "mesh": 0 }}],
  "meshes": [{{ "primitives": [{{
    "attributes": {{ "POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2, "TEXCOORD_1": 3 }},
    "indices": 4, "material": 0 }}] }}],
  "materials": [{{
    "pbrMetallicRoughness": {{
      "baseColorTexture": {{ "index": 0 }},
      "metallicFactor": 0.5, "roughnessFactor": 0.25,
      "metallicRoughnessTexture": {{ "index": 1 }}
    }},
    "normalTexture": {{ "index": 1, "scale": 0.75 }},
    "occlusionTexture": {{ "index": 1, "texCoord": 1, "strength": 0.5 }},
    "emissiveTexture": {{ "index": 0 }},
    "emissiveFactor": [1.0, 0.5, 0.25],
    "alphaMode": "MASK", "alphaCutoff": 0.3, "doubleSided": true
  }}],
  "textures": [{{ "source": 0 }}, {{ "source": 1 }}],
  "images": [{{ "uri": "data:image/png;base64,{png}" }}, {{ "uri": "data:image/png;base64,{png}" }}],
  "buffers": [{{ "byteLength": {len}, "uri": "data:application/octet-stream;base64,{data}" }}],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": 0, "byteLength": 48 }},
    {{ "buffer": 0, "byteOffset": 48, "byteLength": 48 }},
    {{ "buffer": 0, "byteOffset": 96, "byteLength": 32 }},
    {{ "buffer": 0, "byteOffset": 128, "byteLength": 32 }},
    {{ "buffer": 0, "byteOffset": 160, "byteLength": 12 }}
  ],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [-1, 0, -1], "max": [1, 0, 1] }},
    {{ "bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC3" }},
    {{ "bufferView": 2, "componentType": 5126, "count": 4, "type": "VEC2" }},
    {{ "bufferView": 3, "componentType": 5126, "count": 4, "type": "VEC2" }},
    {{ "bufferView": 4, "componentType": 5123, "count": 6, "type": "SCALAR" }}
  ]
}}"#,
        png = base64(&png),
        len = buffer.len(),
        data = base64(&buffer),
    )
}

#[test]
fn imports_material_maps_uv_sets_and_generated_tangents() {
    let dir = std::env::temp_dir().join(format!("ackee_gltf_maps_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("quad.gltf");
    std::fs::write(&path, mapped_quad_gltf()).unwrap();
    let model = load_gltf(&path).expect("the mapped quad loads");
    std::fs::remove_dir_all(&dir).unwrap();

    let mesh = &model.primitives[0].mesh;
    assert_eq!(mesh.uvs1[3], [1.0, 0.5]);
    assert!(mesh.has_tangents(), "tangents are generated");
    for tangent in &mesh.tangents {
        // U runs along +X; V along +Z, so the bitangent sign is negative.
        assert_eq!(*tangent, [1.0, 0.0, 0.0, -1.0]);
    }

    let material = &model.materials[0];
    assert_eq!(material.base_color_texture, Some(TextureRef::new(0)));
    assert_eq!(
        material.metallic_roughness_texture,
        Some(TextureRef::new(1))
    );
    assert_eq!(
        (material.metallic_factor, material.roughness_factor),
        (0.5, 0.25)
    );
    assert_eq!(material.normal_texture, Some(TextureRef::new(1)));
    assert_eq!(material.normal_scale, 0.75);
    assert_eq!(
        material.occlusion_texture,
        Some(TextureRef {
            image: 1,
            uv_set: 1
        })
    );
    assert_eq!(material.occlusion_strength, 0.5);
    assert_eq!(material.emissive_texture, Some(TextureRef::new(0)));
    assert_eq!(material.emissive_factor, [1.0, 0.5, 0.25]);
    assert_eq!(material.alpha_mode, ackee_asset::AlphaMode::Mask);
    assert_eq!((material.alpha_cutoff, material.double_sided), (0.3, true));
    assert_eq!(model.images[1].image().pixel(1, 1), [128, 128, 255, 255]);

    let cooked = ackee_asset::cooked::encode_model(&model);
    assert_eq!(ackee_asset::cooked::decode_model(&cooked).unwrap(), model);
}
