//! Generates `samples/assets/cube.gltf`: a unit cube with a checkerboard texture,
//! with the vertex buffer and PNG embedded as base64 data URIs.
//!
//! cargo run -p ackee_asset --example make_cube_gltf

use std::io::Cursor;
use std::path::PathBuf;

use ackee_asset::MeshData;

fn main() {
    let mesh = MeshData::cube(1.0);

    let mut buffer = Vec::new();
    let push_f32 = |buffer: &mut Vec<u8>, values: &[f32]| {
        values.iter().for_each(|v| buffer.extend(v.to_le_bytes()))
    };
    for p in &mesh.positions {
        push_f32(&mut buffer, p);
    }
    let normals_offset = buffer.len();
    for n in &mesh.normals {
        push_f32(&mut buffer, n);
    }
    let uvs_offset = buffer.len();
    for uv in &mesh.uvs {
        push_f32(&mut buffer, uv);
    }
    let indices_offset = buffer.len();
    for &i in &mesh.indices {
        buffer.extend(u16::try_from(i).unwrap().to_le_bytes());
    }
    let indices_len = buffer.len() - indices_offset;
    while buffer.len() % 4 != 0 {
        buffer.push(0);
    }

    let png = checkerboard_png(256, 8);
    let vertex_count = mesh.vertex_count();
    let gltf = format!(
        r#"{{
  "asset": {{ "version": "2.0", "generator": "ackee_asset make_cube_gltf" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0] }}],
  "nodes": [{{ "name": "Cube", "mesh": 0 }}],
  "meshes": [{{
    "name": "Cube",
    "primitives": [{{
      "attributes": {{ "POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2 }},
      "indices": 3,
      "material": 0
    }}]
  }}],
  "materials": [{{
    "name": "Checker",
    "pbrMetallicRoughness": {{
      "baseColorFactor": [1.0, 1.0, 1.0, 1.0],
      "baseColorTexture": {{ "index": 0 }},
      "metallicFactor": 0.0,
      "roughnessFactor": 0.8
    }}
  }}],
  "textures": [{{ "sampler": 0, "source": 0 }}],
  "samplers": [{{ "magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497 }}],
  "images": [{{ "name": "checker", "uri": "data:image/png;base64,{png}" }}],
  "buffers": [{{ "byteLength": {buffer_len}, "uri": "data:application/octet-stream;base64,{buffer_b64}" }}],
  "bufferViews": [
    {{ "buffer": 0, "byteOffset": 0, "byteLength": {normals_offset}, "target": 34962 }},
    {{ "buffer": 0, "byteOffset": {normals_offset}, "byteLength": {normals_len}, "target": 34962 }},
    {{ "buffer": 0, "byteOffset": {uvs_offset}, "byteLength": {uvs_len}, "target": 34962 }},
    {{ "buffer": 0, "byteOffset": {indices_offset}, "byteLength": {indices_len}, "target": 34963 }}
  ],
  "accessors": [
    {{ "bufferView": 0, "componentType": 5126, "count": {vertex_count}, "type": "VEC3", "min": [-0.5, -0.5, -0.5], "max": [0.5, 0.5, 0.5] }},
    {{ "bufferView": 1, "componentType": 5126, "count": {vertex_count}, "type": "VEC3" }},
    {{ "bufferView": 2, "componentType": 5126, "count": {vertex_count}, "type": "VEC2" }},
    {{ "bufferView": 3, "componentType": 5123, "count": {index_count}, "type": "SCALAR" }}
  ]
}}
"#,
        png = base64(&png),
        buffer_len = buffer.len(),
        buffer_b64 = base64(&buffer),
        normals_len = uvs_offset - normals_offset,
        uvs_len = indices_offset - uvs_offset,
        index_count = mesh.indices.len(),
    );

    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/assets/cube.gltf");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(&out, gltf).unwrap();
    println!("wrote {}", out.display());
}

/// Warm checkerboard with a darker outline on each tile, sRGB-encoded.
fn checkerboard_png(size: u32, tiles: u32) -> Vec<u8> {
    let tile = size / tiles;
    let image = image::RgbaImage::from_fn(size, size, |x, y| {
        let (tx, ty) = (x / tile, y / tile);
        let edge = x % tile == 0 || y % tile == 0;
        let color = match ((tx + ty) % 2, edge) {
            (_, true) => [60, 42, 30],
            (0, _) => [235, 150, 60],
            _ => [250, 236, 210],
        };
        image::Rgba([color[0], color[1], color[2], 255])
    });
    let mut png = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    png
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}
