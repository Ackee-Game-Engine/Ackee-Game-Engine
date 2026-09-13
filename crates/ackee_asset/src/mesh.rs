//! CPU-side mesh, material and image data.

/// Triangle mesh with per-vertex position, normal and texture coordinates.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshData {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// Triangle list, counter-clockwise front faces.
    pub indices: Vec<u32>,
}

impl MeshData {
    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    /// An axis-aligned cube centered at the origin with side length `size`.
    /// Each face has its own vertices so normals and UVs are per-face.
    pub fn cube(size: f32) -> Self {
        let h = size / 2.0;
        // (normal, right, up) per face; vertices are built counter-clockwise.
        let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
            ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            ([0.0, 0.0, -1.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
            ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
            ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
            ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ];
        let mut mesh = MeshData::default();
        for (n, r, u) in faces {
            let base = mesh.positions.len() as u32;
            for (sx, sy, uv) in [
                (-1.0, -1.0, [0.0, 1.0]),
                (1.0, -1.0, [1.0, 1.0]),
                (1.0, 1.0, [1.0, 0.0]),
                (-1.0, 1.0, [0.0, 0.0]),
            ] {
                let p = std::array::from_fn(|i| (n[i] + r[i] * sx + u[i] * sy) * h);
                mesh.positions.push(p);
                mesh.normals.push(n);
                mesh.uvs.push(uv);
            }
            mesh.indices
                .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        mesh
    }
}

/// 8-bit RGBA image. Color images are sRGB-encoded.
#[derive(Clone, Default, PartialEq)]
pub struct ImageData {
    pub width: u32,
    pub height: u32,
    pub rgba8: Vec<u8>,
}

impl std::fmt::Debug for ImageData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageData")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl ImageData {
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        self.rgba8[i..i + 4].try_into().expect("4 bytes per pixel")
    }

    /// Saves the image as a PNG file.
    pub fn save_png(&self, path: impl AsRef<std::path::Path>) -> image::ImageResult<()> {
        image::save_buffer(
            path,
            &self.rgba8,
            self.width,
            self.height,
            image::ExtendedColorType::Rgba8,
        )
    }
}

/// Metallic-roughness material (Phase 1 uses base color only).
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialData {
    pub name: Option<String>,
    /// Linear RGBA multiplier.
    pub base_color_factor: [f32; 4],
    /// Index into [`ModelData::images`].
    pub base_color_texture: Option<usize>,
}

impl Default for MaterialData {
    fn default() -> Self {
        Self {
            name: None,
            base_color_factor: [1.0; 4],
            base_color_texture: None,
        }
    }
}

/// A mesh drawn with one material.
#[derive(Debug, Clone, PartialEq)]
pub struct Primitive {
    pub mesh: MeshData,
    /// Index into [`ModelData::materials`], or `None` for the default material.
    pub material: Option<usize>,
    /// Node transform (column-major 4x4) accumulated from the scene graph.
    pub transform: [[f32; 4]; 4],
}

/// Everything imported from one model file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelData {
    pub primitives: Vec<Primitive>,
    pub materials: Vec<MaterialData>,
    pub images: Vec<ImageData>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_has_outward_ccw_faces() {
        let cube = MeshData::cube(2.0);
        assert_eq!(cube.vertex_count(), 24);
        assert_eq!(cube.indices.len(), 36);
        for tri in cube.indices.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|i| cube.positions[tri[i] as usize]);
            let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let cross = [
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            ];
            let n = cube.normals[tri[0] as usize];
            let dot: f32 = (0..3).map(|i| cross[i] * n[i]).sum();
            assert!(
                dot > 0.0,
                "triangle {tri:?} winds clockwise relative to its normal"
            );
            assert!(a.iter().all(|v| v.abs() == 1.0));
        }
    }
}
