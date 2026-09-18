//! Smooth, indexed glTF 2.0 meshes for the gallery's statues and pedestals.
//!
//! The warehouse's builder makes flat-shaded props: a vertex per corner of every triangle, which
//! is what gives a crate its hard edges. A statue wants the opposite — a surface of hundreds of
//! thousands of triangles, shared vertices, and normals that follow the shape — so this one
//! shares vertices and averages the face normals into them. It is what makes the model *worth*
//! streaming: a quarter of a million triangles that look like one continuous thing.
//!
//! Buffers are embedded as data URIs, so a statue is one self-contained file.

use std::fmt::Write as _;

/// A mesh under construction: positions, normals, texture coordinates and triangles.
#[derive(Default)]
pub struct Mesh {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
    palette: Vec<[u8; 3]>,
}

impl Mesh {
    pub fn new(palette: &[[u8; 3]]) -> Self {
        Self {
            palette: palette.to_vec(),
            ..Self::default()
        }
    }

    /// The center of palette column `color`, so every vertex of a face samples one texel.
    pub fn uv(&self, color: usize) -> [f32; 2] {
        [(color as f32 + 0.5) / self.palette.len() as f32, 0.5]
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    /// A vertex with no normal yet; [`Mesh::smooth`] fills them in from the faces.
    pub fn vertex(&mut self, position: [f32; 3], uv: [f32; 2]) -> u32 {
        self.positions.push(position);
        self.normals.push([0.0; 3]);
        self.uvs.push(uv);
        self.positions.len() as u32 - 1
    }

    pub fn face(&mut self, a: u32, b: u32, c: u32) {
        if a == b || b == c || a == c {
            return;
        }
        self.indices.extend_from_slice(&[a, b, c]);
    }

    /// Averages each face's normal into its corners, weighted by the face's area — which is
    /// what the cross product already is, so nothing normalizes until the end. Deterministic:
    /// the faces are walked in index order.
    pub fn smooth(&mut self) {
        self.normals.fill([0.0; 3]);
        for triangle in self.indices.chunks(3) {
            let [a, b, c] =
                [triangle[0], triangle[1], triangle[2]].map(|i| self.positions[i as usize]);
            let face = cross(sub(b, a), sub(c, a));
            for &corner in triangle {
                let normal = &mut self.normals[corner as usize];
                for axis in 0..3 {
                    normal[axis] += face[axis];
                }
            }
        }
        for normal in &mut self.normals {
            *normal = normalize(*normal);
        }
    }

    /// A box, flat shaded: four vertices a face, so the edges stay hard.
    pub fn box_between(&mut self, low: [f32; 3], high: [f32; 3], color: usize) {
        let uv = self.uv(color);
        let corner = |x: usize, y: usize, z: usize| {
            [
                if x == 0 { low[0] } else { high[0] },
                if y == 0 { low[1] } else { high[1] },
                if z == 0 { low[2] } else { high[2] },
            ]
        };
        let faces = [
            [(0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)],
            [(1, 0, 0), (0, 0, 0), (0, 1, 0), (1, 1, 0)],
            [(1, 0, 1), (1, 0, 0), (1, 1, 0), (1, 1, 1)],
            [(0, 0, 0), (0, 0, 1), (0, 1, 1), (0, 1, 0)],
            [(0, 1, 1), (1, 1, 1), (1, 1, 0), (0, 1, 0)],
            [(0, 0, 0), (1, 0, 0), (1, 0, 1), (0, 0, 1)],
        ];
        for face in faces {
            let base = self.positions.len() as u32;
            for (x, y, z) in face {
                self.vertex(corner(x, y, z), uv);
            }
            self.face(base, base + 1, base + 2);
            self.face(base, base + 2, base + 3);
        }
    }

    /// The glTF document.
    pub fn gltf(&self, name: &str) -> String {
        let mut buffer: Vec<u8> = Vec::new();
        let mut views: Vec<(usize, usize, Option<u32>)> = Vec::new();
        let mut push = |buffer: &mut Vec<u8>, bytes: &[u8], target: Option<u32>| {
            while !buffer.len().is_multiple_of(4) {
                buffer.push(0);
            }
            let offset = buffer.len();
            buffer.extend_from_slice(bytes);
            views.push((offset, bytes.len(), target));
            views.len() - 1
        };
        let floats =
            |values: &[f32]| -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() };

        let positions: Vec<f32> = self.positions.iter().flatten().copied().collect();
        let normals: Vec<f32> = self.normals.iter().flatten().copied().collect();
        let uvs: Vec<f32> = self.uvs.iter().flatten().copied().collect();
        let indices: Vec<u8> = self.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let position_view = push(&mut buffer, &floats(&positions), Some(34962));
        let normal_view = push(&mut buffer, &floats(&normals), Some(34962));
        let uv_view = push(&mut buffer, &floats(&uvs), Some(34962));
        let index_view = push(&mut buffer, &indices, Some(34963));

        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for position in &self.positions {
            for axis in 0..3 {
                min[axis] = min[axis].min(position[axis]);
                max[axis] = max[axis].max(position[axis]);
            }
        }
        let count = self.positions.len();
        let mut accessors = String::new();
        let _ = write!(
            accessors,
            "{{\"bufferView\":{position_view},\"componentType\":5126,\"count\":{count},\"type\":\"VEC3\",\
             \"min\":[{},{},{}],\"max\":[{},{},{}]}},",
            number(min[0]),
            number(min[1]),
            number(min[2]),
            number(max[0]),
            number(max[1]),
            number(max[2])
        );
        let _ = write!(
            accessors,
            "{{\"bufferView\":{normal_view},\"componentType\":5126,\"count\":{count},\"type\":\"VEC3\"}},\
             {{\"bufferView\":{uv_view},\"componentType\":5126,\"count\":{count},\"type\":\"VEC2\"}},\
             {{\"bufferView\":{index_view},\"componentType\":5125,\"count\":{},\"type\":\"SCALAR\"}}",
            self.indices.len()
        );

        let mut png = Vec::new();
        let palette = image::RgbaImage::from_fn(self.palette.len() as u32, 1, |x, _| {
            let [r, g, b] = self.palette[x as usize];
            image::Rgba([r, g, b, 255])
        });
        image::DynamicImage::ImageRgba8(palette)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("encode the palette");

        let buffer_views: Vec<String> = views
            .iter()
            .map(|(offset, length, target)| {
                let target = target.map_or_else(String::new, |t| format!(",\"target\":{t}"));
                format!("{{\"buffer\":0,\"byteOffset\":{offset},\"byteLength\":{length}{target}}}")
            })
            .collect();
        format!(
            r#"{{
  "asset": {{ "version": "2.0", "generator": "Ackee make_gallery_assets" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0] }}],
  "nodes": [{{ "name": "{name}", "mesh": 0 }}],
  "meshes": [{{ "name": "{name}", "primitives": [{{ "attributes": {{ "POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2 }}, "indices": 3, "material": 0 }}] }}],
  "materials": [{{ "name": "{name}", "doubleSided": false, "pbrMetallicRoughness": {{ "baseColorTexture": {{ "index": 0 }}, "metallicFactor": 0.0, "roughnessFactor": 0.6 }} }}],
  "textures": [{{ "source": 0, "sampler": 0 }}],
  "samplers": [{{ "magFilter": 9728, "minFilter": 9728 }}],
  "images": [{{ "uri": "data:image/png;base64,{png}" }}],
  "accessors": [{accessors}],
  "bufferViews": [{views}],
  "buffers": [{{ "byteLength": {length}, "uri": "data:application/octet-stream;base64,{data}" }}]
}}
"#,
            views = buffer_views.join(","),
            length = buffer.len(),
            png = base64(&png),
            data = base64(&buffer),
        )
    }
}

fn number(value: f32) -> String {
    let text = format!("{value:.4}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if length <= 1e-20 {
        return [0.0, 1.0, 0.0];
    }
    [v[0] / length, v[1] / length, v[2] / length]
}

/// Base64, so a buffer can be a data URI.
fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let bits = (u32::from(chunk[0]) << 16)
            | (chunk.get(1).map_or(0, |&b| u32::from(b)) << 8)
            | chunk.get(2).map_or(0, |&b| u32::from(b));
        for at in 0..4 {
            if at <= chunk.len() {
                out.push(ALPHABET[((bits >> (18 - at * 6)) & 0x3f) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}
