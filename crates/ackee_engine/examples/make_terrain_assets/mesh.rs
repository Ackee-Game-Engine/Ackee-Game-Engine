//! Small static glTF 2.0 meshes for the island's foliage.
//!
//! Each mesh is one primitive — foliage draws a glTF's first primitive and its material — so a
//! palm's trunk and fronds get their colours from a palette texture a few pixels wide, the way
//! the demo robot does. Buffers and the palette are embedded as data URIs, so a mesh is one
//! self-contained file.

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
    fn uv(&self, color: usize) -> [f32; 2] {
        [(color as f32 + 0.5) / self.palette.len() as f32, 0.5]
    }

    /// A triangle, wound counter-clockwise seen from the side its normal points to.
    pub fn triangle(&mut self, corners: [[f32; 3]; 3], color: usize) {
        let normal = normalize(cross(
            sub(corners[1], corners[0]),
            sub(corners[2], corners[0]),
        ));
        let uv = self.uv(color);
        let base = self.positions.len() as u32;
        for corner in corners {
            self.positions.push(corner);
            self.normals.push(normal);
            self.uvs.push(uv);
        }
        self.indices.extend([base, base + 1, base + 2]);
    }

    /// A quad as two triangles.
    pub fn quad(&mut self, corners: [[f32; 3]; 4], color: usize) {
        self.triangle([corners[0], corners[1], corners[2]], color);
        self.triangle([corners[0], corners[2], corners[3]], color);
    }

    /// A tapered upright shape: a `sides`-gon of `bottom_radius` at `bottom` narrowing to
    /// `top_radius` at `top`, closed at the top when it comes to a point.
    pub fn taper(
        &mut self,
        bottom: f32,
        top: f32,
        bottom_radius: f32,
        top_radius: f32,
        sides: usize,
        color: usize,
    ) {
        let angle = |i: usize| std::f32::consts::TAU * i as f32 / sides as f32;
        for i in 0..sides {
            let (a, b) = (angle(i), angle(i + 1));
            let low = |a: f32| [bottom_radius * a.cos(), bottom, bottom_radius * a.sin()];
            let high = |a: f32| [top_radius * a.cos(), top, top_radius * a.sin()];
            if top_radius <= f32::EPSILON {
                self.triangle([low(a), low(b), high(a)], color);
            } else {
                self.quad([low(a), low(b), high(b), high(a)], color);
            }
        }
    }

    /// An upright blade: a tapered quad leaning `lean` meters along `direction`.
    pub fn blade(&mut self, direction: [f32; 2], width: f32, height: f32, lean: f32, color: usize) {
        let across = [-direction[1] * width * 0.5, 0.0, direction[0] * width * 0.5];
        let tip = [direction[0] * lean, height, direction[1] * lean];
        self.quad(
            [
                [-across[0], 0.0, -across[2]],
                [across[0], 0.0, across[2]],
                [tip[0] + across[0] * 0.15, tip[1], tip[2] + across[2] * 0.15],
                [tip[0] - across[0] * 0.15, tip[1], tip[2] - across[2] * 0.15],
            ],
            color,
        );
    }

    /// The glTF document. Foliage meshes are drawn from both sides, since blades and fronds
    /// are single surfaces.
    pub fn gltf(&self, name: &str, double_sided: bool) -> String {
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
  "asset": {{ "version": "2.0", "generator": "Ackee make_terrain_assets" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0] }}],
  "nodes": [{{ "name": "{name}", "mesh": 0 }}],
  "meshes": [{{ "name": "{name}", "primitives": [{{ "attributes": {{ "POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2 }}, "indices": 3, "material": 0 }}] }}],
  "materials": [{{ "name": "{name}", "doubleSided": {double_sided}, "pbrMetallicRoughness": {{ "baseColorTexture": {{ "index": 0 }}, "metallicFactor": 0.0, "roughnessFactor": 0.85 }} }}],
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
    if length < 1e-6 {
        [0.0, 1.0, 0.0]
    } else {
        [v[0] / length, v[1] / length, v[2] / length]
    }
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}
