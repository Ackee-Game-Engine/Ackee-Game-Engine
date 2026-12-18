//! CPU-side mesh, material and image data.

/// Triangle mesh with per-vertex position, normal, tangent and texture coordinates.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshData {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// Unit tangent (`xyz`) and bitangent sign (`w`), glTF convention: the bitangent is
    /// `cross(normal, tangent) * w`. Empty if unknown; the renderer then generates them.
    pub tangents: Vec<[f32; 4]>,
    pub uvs: Vec<[f32; 2]>,
    /// The second UV set. Empty if the mesh has none (maps assigned to it use `uvs`).
    pub uvs1: Vec<[f32; 2]>,
    /// Triangle list, counter-clockwise front faces.
    pub indices: Vec<u32>,
    /// Skinned meshes only: up to four joint indices per vertex (into the skeleton)...
    pub joints: Vec<[u16; 4]>,
    /// ...and their weights, summing to 1 (together with [`MeshData::weights1`]).
    pub weights: Vec<[f32; 4]>,
    /// Influences five to eight (glTF's `JOINTS_1` and `WEIGHTS_1`). Empty where no vertex of
    /// the mesh has more than four, which is every mesh before Phase 20 and most after it.
    pub joints1: Vec<[u16; 4]>,
    pub weights1: Vec<[f32; 4]>,
    /// Influences nine to twelve (glTF's `JOINTS_2` and `WEIGHTS_2`), which the Full tier skins
    /// with and the Downlevel tier folds into the eight strongest ([`MeshData::folded_influences`]).
    /// Empty where no vertex has more than eight, which is every mesh before Phase 25.
    pub joints2: Vec<[u16; 4]>,
    pub weights2: Vec<[f32; 4]>,
    /// Linear RGBA vertex colours (`COLOR_0`), multiplied into the base colour. Empty if the
    /// mesh has none.
    pub colors: Vec<[f32; 4]>,
    /// Cloth paint (glTF's custom `_CLOTH` attribute, which the Blender add-on writes from a
    /// vertex group): 0 pins a vertex to the skinned mesh, 1 lets the cloth simulation have
    /// it. Empty where the mesh has none. It is a vertex attribute and not a side-car list
    /// because a glTF's vertex order is not the authoring tool's.
    pub cloth: Vec<f32>,
    /// Morph targets (blendshapes), in the file's order. Every primitive of one glTF mesh
    /// has the same list; the weights live on the model ([`ModelData::morph_names`]).
    pub morph_targets: Vec<MorphTarget>,
    /// The mesh cut into clusters for the GPU-driven path, where it has been. Built at import
    /// and carried by cooked models; [`MeshData::build_meshlets`] fills it in for a mesh made
    /// some other way. Skinned meshes never have any: they stay on the vertex path.
    pub meshlets: Option<crate::meshlets::MeshletData>,
    /// Skinned meshes whose triangles name more joints than a Downlevel palette holds: the
    /// runs of triangles the Downlevel tier draws one at a time (see [`crate::skin_sections`]).
    /// Empty for every other mesh, including every skinned mesh whose joints all fit, which is
    /// drawn in one piece as it always was. Built at import like the meshlets, carried by
    /// cooked models, and ignored by the Full tier.
    pub skin_sections: Vec<crate::skin_sections::SkinSection>,
}

impl MeshData {
    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    /// About how many bytes the mesh holds on the heap: its attributes, indices, morph targets,
    /// meshlets and skin sections, as their lengths (not their capacities) give them. What a
    /// cache of meshes reports itself holding (ADR 0161).
    pub fn heap_bytes(&self) -> u64 {
        fn of<T>(items: &[T]) -> u64 {
            std::mem::size_of_val(items) as u64
        }
        let attributes = of(&self.positions)
            + of(&self.normals)
            + of(&self.tangents)
            + of(&self.uvs)
            + of(&self.uvs1)
            + of(&self.indices)
            + of(&self.joints)
            + of(&self.weights)
            + of(&self.joints1)
            + of(&self.weights1)
            + of(&self.joints2)
            + of(&self.weights2)
            + of(&self.colors)
            + of(&self.cloth);
        let morphs: u64 = self
            .morph_targets
            .iter()
            .map(|t| {
                t.name.len() as u64
                    + of(&t.indices)
                    + of(&t.positions)
                    + of(&t.normals)
                    + of(&t.tangents)
            })
            .sum();
        let meshlets = self
            .meshlets
            .as_ref()
            .map_or(0, |m| of(&m.meshlets) + of(&m.vertices) + of(&m.triangles));
        let sections: u64 = self
            .skin_sections
            .iter()
            .map(|s| {
                std::mem::size_of::<crate::skin_sections::SkinSection>() as u64 + of(&s.joints)
            })
            .sum();
        attributes + morphs + meshlets + sections
    }

    pub fn is_skinned(&self) -> bool {
        !self.joints.is_empty() && self.joints.len() == self.positions.len()
    }

    /// Whether the mesh carries influences five to eight.
    pub fn has_eight_influences(&self) -> bool {
        self.is_skinned() && self.joints1.len() == self.positions.len()
    }

    /// Whether the mesh carries influences nine to twelve.
    pub fn has_twelve_influences(&self) -> bool {
        self.has_eight_influences() && self.joints2.len() == self.positions.len()
    }

    /// The most joints any one vertex is bound to with a weight above zero (0 to 12).
    pub fn max_influences(&self) -> usize {
        (0..self.weights.len())
            .map(|vertex| {
                let count = |w: &[f32; 4]| w.iter().filter(|&&w| w > 0.0).count();
                count(&self.weights[vertex])
                    + self.weights1.get(vertex).map_or(0, count)
                    + self.weights2.get(vertex).map_or(0, count)
            })
            .max()
            .unwrap_or(0)
    }

    /// The highest joint index a weighted influence names, if the mesh is skinned.
    pub fn max_joint(&self) -> Option<u16> {
        let pairs = self
            .joints
            .iter()
            .zip(&self.weights)
            .chain(self.joints1.iter().zip(&self.weights1))
            .chain(self.joints2.iter().zip(&self.weights2));
        pairs
            .flat_map(|(j, w)| j.iter().zip(w).filter(|(_, w)| **w > 0.0).map(|(j, _)| *j))
            .max()
    }

    /// A vertex's influences, all three sets in slot order: `(joint, weight)` twelve at a time,
    /// zeros where a set is absent.
    pub fn influences(&self, vertex: usize) -> [(u16, f32); 12] {
        let set = |joints: &[[u16; 4]], weights: &[[f32; 4]]| {
            let joints = joints.get(vertex).copied().unwrap_or_default();
            let weights = weights.get(vertex).copied().unwrap_or_default();
            std::array::from_fn::<_, 4, _>(|slot| (joints[slot], weights[slot]))
        };
        let [a, b, c] = [
            set(&self.joints, &self.weights),
            set(&self.joints1, &self.weights1),
            set(&self.joints2, &self.weights2),
        ];
        std::array::from_fn(|slot| [a, b, c][slot / 4][slot % 4])
    }

    /// The eight influences a vertex keeps on the Downlevel tier, as two sets of four.
    ///
    /// WebGL2 promises sixteen vertex attributes and a skinned vertex already uses most of
    /// them, so a vertex bound to more than eight joints keeps its eight strongest there, in
    /// order of weight (ties in slot order), renormalised to sum to one. A vertex bound to
    /// eight or fewer comes back exactly as it is stored, which is what keeps every mesh
    /// before Phase 25 drawing as it did.
    pub fn folded_influences(&self, vertex: usize) -> ([[u16; 4]; 2], [[f32; 4]; 2]) {
        let all = self.influences(vertex);
        let stored = |slot: usize| (all[slot].0, all[slot].1);
        if all[8..].iter().all(|&(_, w)| w <= 0.0) {
            let joints = [0, 4].map(|at| std::array::from_fn(|i| stored(at + i).0));
            let weights = [0, 4].map(|at| std::array::from_fn(|i| stored(at + i).1));
            return (joints, weights);
        }
        let mut order: Vec<usize> = (0..12).collect();
        order.sort_by(|&a, &b| all[b].1.total_cmp(&all[a].1).then(a.cmp(&b)));
        let kept = &order[..8];
        let sum: f32 = kept.iter().map(|&slot| all[slot].1.max(0.0)).sum();
        let mut joints = [[0u16; 4]; 2];
        let mut weights = [[0.0f32; 4]; 2];
        for (i, &slot) in kept.iter().enumerate() {
            let (joint, weight) = all[slot];
            if weight > 0.0 {
                joints[i / 4][i % 4] = joint;
                weights[i / 4][i % 4] = if sum > 0.0 { weight / sum } else { 0.0 };
            }
        }
        (joints, weights)
    }

    /// Splits the mesh into skin sections if it needs them and has none yet, and returns them
    /// (see [`crate::skin_sections::split`]). Importing and cooking do this, so a skinned mesh
    /// that came from a file arrives with its sections; the renderer calls it for one made some
    /// other way.
    pub fn build_skin_sections(&mut self) -> &[crate::skin_sections::SkinSection] {
        if self.skin_sections.is_empty() {
            self.skin_sections =
                crate::skin_sections::split(self, crate::animation::MAX_JOINTS_DOWNLEVEL);
        }
        &self.skin_sections
    }

    /// Cuts the mesh into meshlets if it has none yet, and returns them.
    ///
    /// Importing and cooking do this, so a mesh that came from a file arrives with them.
    /// Procedural meshes ([`MeshData::cube`] and the rest, or anything a game builds itself)
    /// go through here instead, on the way to the GPU.
    pub fn build_meshlets(&mut self) -> Option<&crate::meshlets::MeshletData> {
        if self.meshlets.is_none() {
            self.meshlets = crate::meshlets::build(self);
        }
        self.meshlets.as_ref()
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
        mesh.generate_tangents();
        mesh
    }

    /// A square in the XZ plane facing +Y, centered at the origin. UVs repeat `uv_repeat` times.
    pub fn plane(size: f32, uv_repeat: f32) -> Self {
        let h = size / 2.0;
        let r = uv_repeat;
        let mut mesh = MeshData {
            positions: vec![[-h, 0.0, -h], [-h, 0.0, h], [h, 0.0, h], [h, 0.0, -h]],
            normals: vec![[0.0, 1.0, 0.0]; 4],
            uvs: vec![[0.0, 0.0], [0.0, r], [r, r], [r, 0.0]],
            indices: vec![0, 1, 2, 0, 2, 3],
            ..Default::default()
        };
        mesh.generate_tangents();
        mesh
    }

    /// A UV sphere centered at the origin.
    pub fn sphere(radius: f32, segments: u32, rings: u32) -> Self {
        Self::capsule(radius, 0.0, segments, (rings / 2).max(2))
    }

    /// A capsule along Y: a cylinder of `2 * half_height` capped by hemispheres of `radius`.
    /// `rings` is the number of latitude bands per hemisphere.
    pub fn capsule(radius: f32, half_height: f32, segments: u32, rings: u32) -> Self {
        use std::f32::consts::{FRAC_PI_2, TAU};
        let segments = segments.max(3);
        let rings = rings.max(1);
        let total_height = 2.0 * (half_height + radius);

        // Latitude rows from the north pole to the south pole; the equator is duplicated so the
        // top hemisphere sits `half_height` above and the bottom one below.
        let mut rows = Vec::new();
        for i in 0..=rings {
            rows.push((i as f32 / rings as f32 * FRAC_PI_2, half_height));
        }
        for i in 0..=rings {
            rows.push((
                FRAC_PI_2 + i as f32 / rings as f32 * FRAC_PI_2,
                -half_height,
            ));
        }

        let mut mesh = MeshData::default();
        for &(phi, offset) in &rows {
            for j in 0..=segments {
                let theta = j as f32 / segments as f32 * TAU;
                let n = [phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin()];
                let p = [n[0] * radius, n[1] * radius + offset, n[2] * radius];
                mesh.positions.push(p);
                mesh.normals.push(n);
                let v = if total_height > 0.0 {
                    0.5 - p[1] / total_height
                } else {
                    0.0
                };
                mesh.uvs.push([j as f32 / segments as f32, v]);
            }
        }
        let columns = segments + 1;
        for r in 0..rows.len() as u32 - 1 {
            for j in 0..segments {
                let a = r * columns + j;
                let b = a + columns;
                let (c, d) = (a + 1, b + 1);
                mesh.indices.extend_from_slice(&[a, c, b, c, d, b]);
            }
        }
        mesh.generate_tangents();
        mesh
    }
}

/// One morph target of a mesh: what to add to the vertices it moves, at weight 1.
///
/// Stored sparse. A face has fifty-two of these and most move a few hundred vertices around
/// the mouth or one eye, so a dense target would be mostly zeros: `indices` names the
/// vertices that move and the delta lists run parallel to it. `normals` and `tangents` are
/// empty where the file has none (the shading then keeps the base normal).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MorphTarget {
    /// From the mesh's `extras.targetNames`, or `target<N>`.
    pub name: String,
    /// Increasing vertex indices.
    pub indices: Vec<u32>,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub tangents: Vec<[f32; 3]>,
}

impl MorphTarget {
    /// A target from dense deltas (one per vertex), keeping the vertices that move at all.
    pub fn from_dense(
        name: impl Into<String>,
        positions: &[[f32; 3]],
        normals: Option<&[[f32; 3]]>,
        tangents: Option<&[[f32; 3]]>,
    ) -> Self {
        let zero = [0.0; 3];
        let moves = |i: usize| {
            positions[i] != zero
                || normals.is_some_and(|n| n.get(i).is_some_and(|n| *n != zero))
                || tangents.is_some_and(|t| t.get(i).is_some_and(|t| *t != zero))
        };
        let indices: Vec<u32> = (0..positions.len())
            .filter(|&i| moves(i))
            .map(|i| i as u32)
            .collect();
        let pick = |deltas: &[[f32; 3]]| -> Vec<[f32; 3]> {
            indices
                .iter()
                .map(|&i| deltas.get(i as usize).copied().unwrap_or(zero))
                .collect()
        };
        Self {
            name: name.into(),
            positions: pick(positions),
            normals: normals.map(pick).unwrap_or_default(),
            tangents: tangents.map(pick).unwrap_or_default(),
            indices,
        }
    }

    /// Adds the target at `weight` to `positions` (the CPU path and the tests' reference).
    pub fn apply(&self, weight: f32, positions: &mut [[f32; 3]]) {
        for (&vertex, delta) in self.indices.iter().zip(&self.positions) {
            if let Some(p) = positions.get_mut(vertex as usize) {
                (0..3).for_each(|k| p[k] += delta[k] * weight);
            }
        }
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

    /// The image as the bytes of a PNG file, the same bytes every time.
    pub fn encode_png(&self) -> image::ImageResult<Vec<u8>> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::write_buffer_with_format(
            &mut out,
            &self.rgba8,
            self.width,
            self.height,
            image::ExtendedColorType::Rgba8,
            image::ImageFormat::Png,
        )?;
        Ok(out.into_inner())
    }
}

/// A texture a material samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextureRef {
    /// Index into [`ModelData::images`].
    pub image: usize,
    /// The UV set it is sampled with: 0 for [`MeshData::uvs`], 1 for [`MeshData::uvs1`].
    pub uv_set: u32,
}

impl TextureRef {
    /// A texture sampled with the first UV set.
    pub fn new(image: usize) -> Self {
        Self { image, uv_set: 0 }
    }
}

/// How a glTF material blends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AlphaMode {
    #[default]
    Opaque,
    /// Texels with alpha below [`MaterialData::alpha_cutoff`] are cut out.
    Mask,
    Blend,
}

/// Metallic-roughness material with the glTF texture maps. Factors multiply their maps.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialData {
    pub name: Option<String>,
    /// Linear RGBA multiplier.
    pub base_color_factor: [f32; 4],
    /// sRGB.
    pub base_color_texture: Option<TextureRef>,
    pub metallic_factor: f32,
    pub roughness_factor: f32,
    /// Linear: roughness in G, metallic in B.
    pub metallic_roughness_texture: Option<TextureRef>,
    /// Linear tangent-space normals.
    pub normal_texture: Option<TextureRef>,
    /// Scales the normal map's X and Y.
    pub normal_scale: f32,
    /// Linear: ambient occlusion in R.
    pub occlusion_texture: Option<TextureRef>,
    /// 0 ignores the occlusion map, 1 applies it fully.
    pub occlusion_strength: f32,
    /// Linear RGB.
    pub emissive_factor: [f32; 3],
    /// sRGB.
    pub emissive_texture: Option<TextureRef>,
    pub alpha_mode: AlphaMode,
    pub alpha_cutoff: f32,
    pub double_sided: bool,
    /// The glTF material extensions: clearcoat, sheen, specular, ior, anisotropy,
    /// transmission and its volume, iridescence. Defaults mean "not present", so a plain
    /// metallic-roughness material is the material it always was.
    pub extensions: crate::extensions::MaterialExtensions,
    /// Linear: clearcoat in R, its roughness in G.
    pub clearcoat_texture: Option<TextureRef>,
    /// sRGB colour, linear roughness in A.
    pub sheen_texture: Option<TextureRef>,
    /// Linear: transmission in R, volume thickness in G, iridescence thickness in B,
    /// anisotropy strength in A. One map for four extensions, the way the ORM map is one map
    /// for three channels.
    pub layer_texture: Option<TextureRef>,
    /// `KHR_texture_transform` on the base colour map, which every other map follows. glTF
    /// allows a transform per map; a model that uses different ones per map is rare enough
    /// that Ackee takes the base colour's and warns.
    pub texture_transform: crate::extensions::TextureTransform,
    /// `KHR_materials_unlit`: the surface shows its base colour and is lit by nothing, the
    /// way scanned and baked-lighting assets are authored. The other factors stay as the
    /// file gave them, for a loader that ignores the extension.
    pub unlit: bool,
}

impl Default for MaterialData {
    /// The glTF defaults.
    fn default() -> Self {
        Self {
            name: None,
            base_color_factor: [1.0; 4],
            base_color_texture: None,
            metallic_factor: 1.0,
            roughness_factor: 1.0,
            metallic_roughness_texture: None,
            normal_texture: None,
            normal_scale: 1.0,
            occlusion_texture: None,
            occlusion_strength: 1.0,
            emissive_factor: [0.0; 3],
            emissive_texture: None,
            alpha_mode: AlphaMode::Opaque,
            alpha_cutoff: 0.5,
            double_sided: false,
            extensions: Default::default(),
            clearcoat_texture: None,
            sheen_texture: None,
            layer_texture: None,
            texture_transform: Default::default(),
            unlit: false,
        }
    }
}

/// A mesh drawn with one material.
#[derive(Debug, Clone, PartialEq)]
pub struct Primitive {
    pub mesh: MeshData,
    /// Index into [`ModelData::materials`], or `None` for the default material.
    pub material: Option<usize>,
    /// Node transform (column-major 4x4) accumulated from the scene graph. Identity for
    /// skinned primitives, whose vertices are placed by the skeleton.
    pub transform: [[f32; 4]; 4],
    /// The glTF mesh's name: what an outfit, a LOD group or a cloth side-car calls it.
    pub name: Option<String>,
    /// `KHR_materials_variants`: the material this primitive wears under each variant that
    /// names one, as (index into [`ModelData::variants`], index into the materials).
    pub variant_materials: Vec<(usize, usize)>,
}

impl Primitive {
    /// A primitive with no name and no variants.
    pub fn new(mesh: MeshData, material: Option<usize>, transform: [[f32; 4]; 4]) -> Self {
        Self {
            mesh,
            material,
            transform,
            name: None,
            variant_materials: Vec::new(),
        }
    }

    /// The material under `variant` (an index into [`ModelData::variants`]), which is the
    /// default material wherever the variant does not name another.
    pub fn material_for(&self, variant: Option<usize>) -> Option<usize> {
        variant
            .and_then(|v| self.variant_materials.iter().find(|(i, _)| *i == v))
            .map_or(self.material, |(_, material)| Some(*material))
    }
}

/// Everything imported from one model file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelData {
    pub primitives: Vec<Primitive>,
    pub materials: Vec<MaterialData>,
    /// Decoded images from the file, or cooked textures in a cooked model.
    pub images: Vec<crate::TextureData>,
    /// Every skin in the file merged into one skeleton (skinned primitives refer to its
    /// joints), plus the nodes below joints that carry no weights: sockets. A model with
    /// animated nodes and no skin gets a skeleton of those nodes, each primitive bound
    /// rigidly to its own.
    pub skeleton: Option<crate::animation::Skeleton>,
    pub animations: Vec<crate::animation::AnimationClip>,
    /// The names of the model's morph targets: the union over its meshes, in first-seen
    /// order. A morph weight is an index into this list, so one weight drives the same
    /// shape on the face, the lashes and the beard.
    pub morph_names: Vec<String>,
    /// The weights the file starts with (glTF's mesh and node `weights`), one per name.
    pub morph_defaults: Vec<f32>,
    /// `KHR_materials_variants` names: outfits.
    pub variants: Vec<String>,
    /// From the file's `asset.copyright`, which is where a CC-BY author is credited.
    pub copyright: Option<String>,
}

impl ModelData {
    /// About how many bytes the model's meshes hold on the heap ([`MeshData::heap_bytes`]).
    pub fn mesh_bytes(&self) -> u64 {
        self.primitives.iter().map(|p| p.mesh.heap_bytes()).sum()
    }

    /// How many bytes the model's images hold on the heap ([`crate::TextureData::heap_bytes`]).
    pub fn image_bytes(&self) -> u64 {
        self.images.iter().map(crate::TextureData::heap_bytes).sum()
    }

    /// The index of a morph target by name.
    pub fn morph_index(&self, name: &str) -> Option<usize> {
        self.morph_names.iter().position(|n| n == name)
    }

    /// The index of a material variant by name.
    pub fn variant_index(&self, name: &str) -> Option<usize> {
        self.variants.iter().position(|n| n == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every non-degenerate triangle winds counter-clockwise around its outward normal.
    fn assert_outward(mesh: &MeshData) {
        assert_eq!(mesh.positions.len(), mesh.normals.len());
        assert_eq!(mesh.positions.len(), mesh.uvs.len());
        for tri in mesh.indices.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|i| mesh.positions[tri[i] as usize]);
            let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let cross = [
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            ];
            let len = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
            if len < 1e-6 {
                continue; // degenerate (poles, zero-height bands)
            }
            let n: [f32; 3] = std::array::from_fn(|k| {
                tri.iter()
                    .map(|&i| mesh.normals[i as usize][k])
                    .sum::<f32>()
            });
            let dot: f32 = (0..3).map(|i| cross[i] * n[i]).sum();
            assert!(
                dot > 0.0,
                "triangle {tri:?} winds clockwise relative to its normal"
            );
        }
    }

    #[test]
    fn procedural_shapes_are_outward_and_sized() {
        let plane = MeshData::plane(4.0, 2.0);
        assert_outward(&plane);
        assert!(
            plane
                .positions
                .iter()
                .all(|p| p[1] == 0.0 && p[0].abs() == 2.0)
        );

        let sphere = MeshData::sphere(0.5, 16, 12);
        assert_outward(&sphere);
        for p in &sphere.positions {
            let r = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
            assert!((r - 0.5).abs() < 1e-4, "vertex off the sphere: {p:?}");
        }

        let capsule = MeshData::capsule(0.4, 0.5, 16, 6);
        assert_outward(&capsule);
        let (min_y, max_y) = capsule
            .positions
            .iter()
            .fold((f32::MAX, f32::MIN), |(lo, hi), p| {
                (lo.min(p[1]), hi.max(p[1]))
            });
        assert!(
            (max_y - 0.9).abs() < 1e-4 && (min_y + 0.9).abs() < 1e-4,
            "{min_y}..{max_y}"
        );
    }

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
