//! Building a scene's partition (Phase 77b, 77c): its cells, their counts and their HLOD, as
//! the files the game streams. The cook packs them ([`crate::cook`]) and the world editor and
//! `ackee world build` write them beside the scene ([`write_partition`]).
//!
//! For each cell of the grid it writes the cell's scene (`<scene>.cells/<layer>/<x>_<z>.ron`),
//! counts the triangles its meshes draw at their finest and the vertex and index bytes they
//! hold, and lists all of it in the index (`<scene>.cells/index.ron`). For each cell of the
//! HLOD layer it also builds the HLOD:
//!
//! - **the proxy**: every mesh of the cell that is not a prop with an impostor, placed by its
//!   entity's transform, merged into one mesh per material and simplified (quadric collapse,
//!   `ackee_geometry::simplify`) to the cell's share of the triangle budget, then joined into
//!   one primitive whose UVs point into a baked texture: one swatch a material, the material's
//!   base colour times the mean of its base colour texture. Far away a cell is a few hundred
//!   pixels, and a swatch is what each of its surfaces averages to there;
//! - **the impostor layer**: each prop with an `impostor` section stays itself -- its model and
//!   its impostor's settings -- with the impostor drawn from the first metre, so the HLOD draws
//!   it as the octahedral impostor it would be drawn as at that distance anyway (77a).
//!
//! Every output is a pure function of the scene and the models it names: cells and HLOD are
//! written in key order, RON with fixed formatting and `.glb` through the exporter that writes
//! the same model to the same bytes, so a partition built twice, or cooked twice, is the same
//! to the byte.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_asset::{MaterialData, MeshData, ModelData, Primitive, TextureData, TextureRef};
use ackee_core::math::{Mat4, Vec3};
use ackee_scene::Transform;
use ackee_scene::far_field::{
    CellCoord, CellIndex, CellKey, HlodDesc, INDEX_FILE, WorldPartitionDesc, cells_dir,
    hlod_model_path, hlod_scene_path, partition, partition_settings,
};
use ackee_scene::format::{EntityDesc, MaterialDesc, MeshDesc, SceneFile, TransformDesc};

/// A built partition: its index and every file, by path relative to the asset directory, in
/// path order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BuiltPartition {
    pub index: CellIndex,
    pub files: BTreeMap<String, Vec<u8>>,
    /// Entities that named a grid layer the scene does not declare.
    pub unknown_layers: Vec<String>,
}

/// Bytes a vertex of the geometry arena takes, for the memory counts.
pub const VERTEX_BYTES: u64 = 56;

/// Builds the partition of the scene at `scene` (relative to `root`). `Ok(None)` for a scene
/// without a `world_partition` section.
pub fn build_partition(root: &Path, scene: &str) -> Result<Option<BuiltPartition>, String> {
    let file = SceneFile::load(&root.join(scene)).map_err(|e| e.to_string())?;
    let resolved = file.resolve_prefabs(root).map_err(|e| e.to_string())?;
    let Some(settings) = partition_settings(&resolved).cloned() else {
        return Ok(None);
    };
    let dir = cells_dir(scene);
    let cut = partition(&resolved, &settings);
    let mut index = cut.index(&settings, &dir);
    let mut files = BTreeMap::new();
    let mut models = Models::new(root);
    for entry in &mut index.cells {
        let key = CellKey {
            layer: entry.layer.clone(),
            cell: entry.cell,
        };
        let scene = &cut.cells[&key];
        let (triangles, memory) = count(scene, &mut models);
        entry.triangles = triangles;
        entry.memory = memory;
        files.insert(entry.scene.clone(), scene.to_ron().into_bytes());
        if let Some(hlod) = settings.hlod.as_ref().filter(|h| h.layer == entry.layer) {
            let built = build_hlod(scene, &settings, hlod, entry.cell, &dir, &mut models);
            if let Some(built) = built {
                entry.hlod = Some(hlod_scene_path(&dir, entry.cell));
                entry.hlod_triangles = built.triangles;
                entry.hlod_impostors = built.impostors;
                files.insert(hlod_scene_path(&dir, entry.cell), built.scene);
                if let Some(glb) = built.glb {
                    files.insert(hlod_model_path(&dir, entry.cell), glb);
                }
            }
        }
    }
    files.insert(format!("{dir}/{INDEX_FILE}"), index.to_ron().into_bytes());
    Ok(Some(BuiltPartition {
        index,
        files,
        unknown_layers: cut.unknown_layers,
    }))
}

/// Builds the partition and writes it beside the scene, the index last (a game reading the
/// directory meanwhile finds the old index or the whole new one). `Ok(None)` for a scene with
/// no partition.
pub fn write_partition(root: &Path, scene: &str) -> Result<Option<CellIndex>, String> {
    let Some(built) = build_partition(root, scene)? else {
        return Ok(None);
    };
    let index_path = format!("{}/{INDEX_FILE}", cells_dir(scene));
    for (path, bytes) in built.files.iter().filter(|(p, _)| **p != index_path) {
        write(root, path, bytes)?;
    }
    write(root, &index_path, &built.files[&index_path])?;
    Ok(Some(built.index))
}

fn write(root: &Path, path: &str, bytes: &[u8]) -> Result<(), String> {
    let file = root.join(path);
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("`{}`: {e}", parent.display()))?;
    }
    // An unchanged file is left alone, so its time says when it last changed.
    if std::fs::read(&file).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    std::fs::write(&file, bytes).map_err(|e| format!("`{}`: {e}", file.display()))
}

/// The models a partition reads, each once, and the colours their materials bake to.
struct Models<'a> {
    root: &'a Path,
    loaded: BTreeMap<String, Option<ModelData>>,
    colors: BTreeMap<(String, Option<usize>), [f32; 4]>,
}

impl<'a> Models<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            loaded: BTreeMap::new(),
            colors: BTreeMap::new(),
        }
    }

    fn get(&mut self, path: &str) -> Option<&ModelData> {
        let root = self.root;
        self.loaded
            .entry(path.to_owned())
            .or_insert_with(|| ackee_asset::load_gltf(root.join(path)).ok())
            .as_ref()
    }

    /// The colour a model's material bakes to (white for none).
    fn color(&mut self, path: &str, material: Option<usize>) -> [f32; 4] {
        let key = (path.to_owned(), material);
        if let Some(color) = self.colors.get(&key) {
            return *color;
        }
        let color = self
            .get(path)
            .map(|model| {
                material_color(
                    None,
                    material.and_then(|m| model.materials.get(m)),
                    &model.images,
                    Path::new(""),
                )
            })
            .unwrap_or([1.0; 4]);
        self.colors.insert(key, color);
        color
    }
}

/// The primitives a mesh section draws, in the entity's space, with the colour each bakes to
/// where the entity's own material does not say: a shape's one, or a model's every primitive.
fn primitives(mesh: &MeshDesc, models: &mut Models) -> Vec<(MeshData, Mat4, [f32; 4])> {
    let shape = |data: MeshData| vec![(data, Mat4::IDENTITY, [1.0; 4])];
    match mesh {
        MeshDesc::Cube => shape(MeshData::cube(1.0)),
        MeshDesc::Sphere => shape(MeshData::sphere(0.5, 32, 16)),
        MeshDesc::Plane { uv_repeat } => shape(MeshData::plane(1.0, *uv_repeat)),
        MeshDesc::Capsule {
            radius,
            half_height,
        } => shape(MeshData::capsule(*radius, *half_height, 16, 8)),
        MeshDesc::Gltf(path) | MeshDesc::Virtual(path) => {
            let Some(model) = models.get(path) else {
                return Vec::new();
            };
            let parts: Vec<(MeshData, Mat4, Option<usize>)> = model
                .primitives
                .iter()
                .map(|p| {
                    (
                        p.mesh.clone(),
                        Mat4::from_cols_array_2d(&p.transform),
                        p.material,
                    )
                })
                .collect();
            parts
                .into_iter()
                .map(|(data, local, material)| {
                    let color = models.color(path, material);
                    (data, local, color)
                })
                .collect()
        }
    }
}

/// Triangles and vertex and index bytes a cell's meshes hold at their finest.
fn count(scene: &SceneFile, models: &mut Models) -> (u64, u64) {
    let mut triangles = 0u64;
    let mut memory = 0u64;
    for root in &scene.entities {
        root.visit(&mut |desc| {
            let Some(mesh) = &desc.mesh else {
                return;
            };
            // Counted by shape, not by copy: a cheap read of the model's sizes.
            for (data, ..) in primitives(mesh, models) {
                triangles += (data.indices.len() / 3) as u64;
                memory +=
                    data.positions.len() as u64 * VERTEX_BYTES + data.indices.len() as u64 * 4;
            }
        });
    }
    (triangles, memory)
}

struct BuiltHlod {
    scene: Vec<u8>,
    glb: Option<Vec<u8>>,
    triangles: u32,
    impostors: u32,
}

/// One material's share of the proxy: its colour and the triangles that wear it.
struct Group {
    color: [f32; 4],
    mesh: ackee_geometry::Mesh,
}

fn walk(desc: &EntityDesc, parent: Mat4, out: &mut Vec<(EntityDesc, Mat4)>) {
    let world = parent * desc.transform.to_transform().matrix();
    out.push((desc.without_children(), world));
    for child in &desc.children {
        walk(child, world, out);
    }
}

fn build_hlod(
    scene: &SceneFile,
    settings: &WorldPartitionDesc,
    hlod: &HlodDesc,
    cell: CellCoord,
    dir: &str,
    models: &mut Models,
) -> Option<BuiltHlod> {
    let mut placed = Vec::new();
    for root in &scene.entities {
        walk(root, Mat4::IDENTITY, &mut placed);
    }
    let (min, _) = settings.cell_square(cell);
    let corner = Vec3::new(min[0], 0.0, min[1]);
    let to_cell = Mat4::from_translation(-corner);
    let mut out = SceneFile::default();
    let mut impostors = 0u32;
    // Groups by material colour, in the order the colours are first met.
    let mut groups: Vec<Group> = Vec::new();
    for (desc, world) in &placed {
        let Some(mesh) = &desc.mesh else {
            continue;
        };
        if hlod.impostors
            && let Some(impostor) = desc.impostor
            && mesh.model().is_some()
        {
            let (scale, rotation, translation) = world.to_scale_rotation_translation();
            out.entities.push(EntityDesc {
                name: Some("HLOD impostor".to_owned()),
                transform: TransformDesc::from_transform(&Transform {
                    translation,
                    rotation,
                    scale,
                }),
                mesh: Some(mesh.clone()),
                material: desc.material.clone(),
                impostor: Some(ackee_scene::render_extras::ImpostorDesc {
                    distance: 0.0,
                    fade: 1.0,
                    ..impostor
                }),
                ..Default::default()
            });
            impostors += 1;
            continue;
        }
        let own = desc
            .material
            .as_ref()
            .map(|m| material_color(Some(m), None, &[], models.root));
        for (data, local, model_color) in primitives(mesh, models) {
            let color = own.unwrap_or(model_color);
            let index = match groups.iter().position(|g| g.color == color) {
                Some(index) => index,
                None => {
                    groups.push(Group {
                        color,
                        mesh: ackee_geometry::Mesh::default(),
                    });
                    groups.len() - 1
                }
            };
            append(&mut groups[index].mesh, &data, to_cell * *world * local);
        }
    }
    let total: usize = groups.iter().map(|g| g.mesh.triangle_count()).sum();
    if total == 0 && impostors == 0 {
        return None;
    }
    let mut triangles = 0u32;
    let glb = (total > 0).then(|| {
        let budget = hlod.triangles.max(12) as usize;
        let swatch = hlod.swatch.clamp(4, 64);
        let columns = (groups.len() as f32).sqrt().ceil().max(1.0) as u32;
        let rows = (groups.len() as u32).div_ceil(columns);
        let (width, height) = (columns * swatch, rows * swatch);
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        let mut merged = MeshData::default();
        for (i, group) in groups.iter().enumerate() {
            let (cx, cy) = (i as u32 % columns, i as u32 / columns);
            for y in 0..swatch {
                for x in 0..swatch {
                    let at = (((cy * swatch + y) * width + cx * swatch + x) * 4) as usize;
                    pixels[at..at + 4].copy_from_slice(&srgb_bytes(group.color));
                }
            }
            let uv = [
                (cx as f32 + 0.5) * swatch as f32 / width as f32,
                (cy as f32 + 0.5) * swatch as f32 / height as f32,
            ];
            let share = group.mesh.triangle_count();
            let target = (budget * share).div_ceil(total.max(1)).max(1);
            let simple = if share > target {
                ackee_geometry::simplify::simplify(&group.mesh, &[], target).mesh
            } else {
                group.mesh.clone()
            };
            let base = merged.positions.len() as u32;
            for v in &simple.vertices {
                merged.positions.push(v.position);
                merged.normals.push(v.normal);
                merged.uvs.push(uv);
            }
            merged
                .indices
                .extend(simple.indices.iter().map(|i| base + i));
        }
        triangles = (merged.indices.len() / 3) as u32;
        let model = ModelData {
            primitives: vec![Primitive::new(
                merged,
                Some(0),
                Mat4::IDENTITY.to_cols_array_2d(),
            )],
            materials: vec![MaterialData {
                name: Some("HLOD".to_owned()),
                base_color_texture: Some(TextureRef::new(0)),
                metallic_factor: 0.0,
                roughness_factor: 0.9,
                ..Default::default()
            }],
            images: vec![TextureData::Image(ackee_asset::ImageData {
                width,
                height,
                rgba8: pixels,
            })],
            ..Default::default()
        };
        ackee_asset::export_glb(&model)
    });
    if glb.is_some() {
        out.entities.insert(
            0,
            EntityDesc {
                name: Some("HLOD proxy".to_owned()),
                transform: TransformDesc {
                    translation: corner.to_array(),
                    ..Default::default()
                },
                mesh: Some(MeshDesc::Gltf(hlod_model_path(dir, cell))),
                ..Default::default()
            },
        );
    }
    Some(BuiltHlod {
        scene: out.to_ron().into_bytes(),
        glb,
        triangles,
        impostors,
    })
}

/// Appends a primitive's triangles, placed by `matrix`, to a group's mesh.
fn append(mesh: &mut ackee_geometry::Mesh, data: &MeshData, matrix: Mat4) {
    let normal = Mat4::from_mat3(
        ackee_core::math::Mat3::from_mat4(matrix)
            .inverse()
            .transpose(),
    );
    let base = mesh.vertices.len() as u32;
    for (i, p) in data.positions.iter().enumerate() {
        let position = matrix.transform_point3(Vec3::from(*p));
        let n = data
            .normals
            .get(i)
            .map(|n| {
                normal
                    .transform_vector3(Vec3::from(*n))
                    .normalize_or(Vec3::Y)
            })
            .unwrap_or(Vec3::Y);
        mesh.vertices.push(ackee_geometry::Vertex {
            position: position.to_array(),
            normal: n.to_array(),
            uv: [0.0, 0.0],
            tangent: [1.0, 0.0, 0.0, 1.0],
            uv1: [0.0, 0.0],
        });
    }
    // A mirrored placement turns its triangles inside out; turn them back.
    let flip = matrix.determinant() < 0.0;
    for t in data.indices.as_chunks::<3>().0 {
        let [a, b, c] = [t[0] + base, t[1] + base, t[2] + base];
        match flip {
            true => mesh.indices.extend([a, c, b]),
            false => mesh.indices.extend([a, b, c]),
        }
    }
}

/// A material's colour far away (linear): its base colour times the mean of its base colour
/// texture. An entity's own material wins over its model's.
fn material_color(
    inline: Option<&MaterialDesc>,
    model: Option<&MaterialData>,
    images: &[TextureData],
    root: &Path,
) -> [f32; 4] {
    if let Some(inline) = inline {
        let mean = inline
            .texture
            .as_deref()
            .and_then(|t| ackee_asset::load_image(root.join(t)).ok())
            .map(|image| mean_linear(&image))
            .unwrap_or([1.0; 4]);
        return quantize(mul(inline.base_color, mean));
    }
    let Some(model) = model else {
        return [1.0; 4];
    };
    let mean = model
        .base_color_texture
        .and_then(|t| images.get(t.image))
        .and_then(|t| match t {
            TextureData::Image(image) => Some(mean_linear(image)),
            _ => None,
        })
        .unwrap_or([1.0; 4]);
    quantize(mul(model.base_color_factor, mean))
}

fn mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2], a[3] * b[3]]
}

/// Rounded to what the swatch stores, so two materials that bake to the same bytes share one.
fn quantize(c: [f32; 4]) -> [f32; 4] {
    let bytes = srgb_bytes(c);
    [
        linear(bytes[0]),
        linear(bytes[1]),
        linear(bytes[2]),
        f32::from(bytes[3]) / 255.0,
    ]
}

fn mean_linear(image: &ackee_asset::ImageData) -> [f32; 4] {
    let mut sum = [0f64; 4];
    let count = (image.rgba8.len() / 4).max(1) as f64;
    for px in image.rgba8.as_chunks::<4>().0 {
        for c in 0..3 {
            sum[c] += f64::from(linear(px[c]));
        }
        sum[3] += f64::from(px[3]) / 255.0;
    }
    sum.map(|s| (s / count) as f32)
}

fn linear(byte: u8) -> f32 {
    let c = f32::from(byte) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb_bytes(c: [f32; 4]) -> [u8; 4] {
    let encode = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        let s = if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0).round() as u8
    };
    [
        encode(c[0]),
        encode(c[1]),
        encode(c[2]),
        (c[3].clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}
