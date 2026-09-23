//! The triangles of what entities draw, for the tools that need more than a bounding box:
//! snapping to a surface (with its normal), snapping to a vertex, measuring, and drawing the
//! scene as a wireframe. Loaded once per mesh (a primitive's size, or a glTF file's every
//! primitive in the model's space) and kept, like picking's bounds.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use ackee_engine::asset::MeshData;
use ackee_engine::core::math::{Mat4, Vec2, Vec3};
use ackee_engine::ecs::Entity;
use ackee_engine::scene::format::MeshDesc;

use crate::camera::EditorCamera;
use crate::editor::Editor;
use crate::picking::Ray;

/// Meshes with more triangles than this are tested and drawn by their bounds only.
pub const MAX_TRIANGLES: usize = 400_000;

/// A mesh's triangles in its own space, and its edges (each once).
#[derive(Debug, Default)]
pub struct MeshGeometry {
    pub positions: Vec<Vec3>,
    /// Triangle list.
    pub indices: Vec<u32>,
    pub edges: Vec<[u32; 2]>,
}

impl MeshGeometry {
    fn from_meshes(meshes: impl IntoIterator<Item = (MeshData, Mat4)>) -> Self {
        let mut geometry = Self::default();
        for (mesh, transform) in meshes {
            let base = geometry.positions.len() as u32;
            geometry.positions.extend(
                mesh.positions
                    .iter()
                    .map(|&p| transform.transform_point3(Vec3::from_array(p))),
            );
            geometry
                .indices
                .extend(mesh.indices.iter().map(|&i| base + i));
        }
        // Positions that are the same point (split for normals or UVs) count once, so a
        // cube's wireframe is twelve edges rather than its seams.
        let mut welded: HashMap<[u32; 3], u32> = HashMap::new();
        let canonical: Vec<u32> = geometry
            .positions
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let key = p.to_array().map(|c| (c * 1e4).round().to_bits());
                *welded.entry(key).or_insert(i as u32)
            })
            .collect();
        let mut seen = HashSet::new();
        for triangle in geometry.indices.as_chunks::<3>().0 {
            let [a, b, c] = [0, 1, 2].map(|k| canonical[triangle[k] as usize]);
            let normal = (geometry.positions[b as usize] - geometry.positions[a as usize])
                .cross(geometry.positions[c as usize] - geometry.positions[a as usize]);
            if normal.length_squared() < 1e-12 {
                continue;
            }
            for (p, q) in [(a, b), (b, c), (c, a)] {
                let edge = [p.min(q), p.max(q)];
                if seen.insert(edge) {
                    geometry.edges.push(edge);
                }
            }
        }
        geometry
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// The nearest triangle a ray (in the mesh's space, direction not necessarily unit) hits
    /// in front of its origin: the ray parameter and the triangle's normal.
    fn raycast(&self, origin: Vec3, direction: Vec3) -> Option<(f32, Vec3)> {
        let mut best: Option<(f32, Vec3)> = None;
        for triangle in self.indices.as_chunks::<3>().0 {
            let [a, b, c] = [0, 1, 2].map(|k| self.positions[triangle[k] as usize]);
            let (e1, e2) = (b - a, c - a);
            let p = direction.cross(e2);
            let det = e1.dot(p);
            if det.abs() < 1e-12 {
                continue;
            }
            let inverse = 1.0 / det;
            let s = origin - a;
            let u = s.dot(p) * inverse;
            if !(0.0..=1.0).contains(&u) {
                continue;
            }
            let q = s.cross(e1);
            let v = direction.dot(q) * inverse;
            if v < 0.0 || u + v > 1.0 {
                continue;
            }
            let t = e2.dot(q) * inverse;
            if t > 1e-5 && best.is_none_or(|(nearest, _)| t < nearest) {
                best = Some((t, e1.cross(e2)));
            }
        }
        best
    }
}

/// Mesh geometry by mesh, loaded on first use.
#[derive(Debug, Default)]
pub struct GeometryCache {
    meshes: HashMap<String, Option<Arc<MeshGeometry>>>,
}

impl GeometryCache {
    pub fn get(&mut self, mesh: &MeshDesc, asset_root: &Path) -> Option<Arc<MeshGeometry>> {
        let key = format!("{mesh:?}");
        self.meshes
            .entry(key)
            .or_insert_with(|| load(mesh, asset_root).map(Arc::new))
            .clone()
    }

    /// Forgets loaded meshes (after files change).
    pub fn clear(&mut self) {
        self.meshes.clear();
    }
}

fn load(mesh: &MeshDesc, asset_root: &Path) -> Option<MeshGeometry> {
    let one = |data: MeshData| Some(MeshGeometry::from_meshes([(data, Mat4::IDENTITY)]));
    let geometry = match mesh {
        MeshDesc::Cube => one(MeshData::cube(1.0))?,
        MeshDesc::Sphere => one(MeshData::sphere(0.5, 32, 16))?,
        MeshDesc::Plane { uv_repeat } => one(MeshData::plane(1.0, *uv_repeat))?,
        MeshDesc::Capsule {
            radius,
            half_height,
        } => one(MeshData::capsule(*radius, *half_height, 24, 8))?,
        MeshDesc::Gltf(file) | MeshDesc::Virtual(file) => {
            let model = ackee_engine::asset::load_gltf(asset_root.join(file)).ok()?;
            let triangles: usize = model
                .primitives
                .iter()
                .map(|p| p.mesh.indices.len() / 3)
                .sum();
            if triangles > MAX_TRIANGLES {
                return None;
            }
            MeshGeometry::from_meshes(model.primitives.into_iter().map(|primitive| {
                (
                    primitive.mesh,
                    Mat4::from_cols_array_2d(&primitive.transform),
                )
            }))
        }
    };
    Some(geometry)
}

/// Where a ray met a surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceHit {
    /// The entity, or `None` for a terrain's ground.
    pub entity: Option<Entity>,
    pub point: Vec3,
    /// Unit length, facing the ray.
    pub normal: Vec3,
    pub distance: f32,
}

impl Editor {
    /// The triangles an entity draws, and the matrix that puts them in the world.
    pub fn mesh_geometry(&mut self, entity: Entity) -> Option<(Arc<MeshGeometry>, Mat4)> {
        let mesh = self.description(entity)?.mesh?;
        let matrix = self.world_transform(entity)?.matrix();
        let root = self.asset_root().to_path_buf();
        let geometry = self.geometry.get(&mesh, &root)?;
        Some((geometry, matrix))
    }

    /// The first surface a ray meets: an entity's triangles (its bounds' faces when it draws
    /// no mesh), or a terrain's ground. Hidden entities, `exclude` and their children are
    /// looked through.
    pub fn raycast_surface(&mut self, ray: &Ray, exclude: &[Entity]) -> Option<SurfaceHit> {
        let skip: HashSet<Entity> = self.with_descendants(exclude);
        let rows: Vec<Entity> = self
            .hierarchy()
            .into_iter()
            .map(|row| row.entity)
            .filter(|e| !skip.contains(e) && !self.is_hidden(*e))
            .collect();
        let mut best: Option<SurfaceHit> = None;
        for entity in rows {
            if self
                .description(entity)
                .is_some_and(|d| d.terrain.is_some())
            {
                continue;
            }
            let shapes = self.shapes(entity);
            let Some(box_distance) = shapes
                .iter()
                .filter_map(|(b, m)| ray.intersect_box(b, m))
                .min_by(f32::total_cmp)
            else {
                continue;
            };
            if best.is_some_and(|b| box_distance > b.distance) {
                continue;
            }
            let hit = match self.mesh_geometry(entity) {
                Some((geometry, matrix)) => {
                    let inverse = matrix.inverse();
                    let origin = inverse.transform_point3(ray.origin);
                    let direction = inverse.transform_vector3(ray.direction);
                    geometry.raycast(origin, direction).map(|(t, normal)| {
                        let normal = inverse.transpose().transform_vector3(normal);
                        (t, normal)
                    })
                }
                // No mesh: the face of its box the ray went in through.
                None => shapes
                    .iter()
                    .filter_map(|(b, m)| {
                        let t = ray.intersect_box(b, m)?;
                        let local = m.inverse().transform_point3(ray.at(t));
                        let size = (b.max - b.min).max(Vec3::splat(1e-6));
                        let relative = (local - b.center()) / (size * 0.5);
                        let axis = relative.abs().max_position();
                        let mut normal = Vec3::ZERO;
                        normal[axis] = relative[axis].signum();
                        Some((t, m.inverse().transpose().transform_vector3(normal)))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0)),
            };
            if let Some((distance, normal)) = hit
                && best.is_none_or(|b| distance < b.distance)
            {
                let mut normal = normal.normalize_or(Vec3::Y);
                if normal.dot(ray.direction) > 0.0 {
                    normal = -normal;
                }
                best = Some(SurfaceHit {
                    entity: Some(entity),
                    point: ray.at(distance),
                    normal,
                    distance,
                });
            }
        }
        if let Some((terrain, point)) = self.terrain_hit(ray) {
            let distance = point.distance(ray.origin);
            if best.is_none_or(|b| distance < b.distance) {
                // The ground's slope, from its height a little way either side.
                let step = 0.25;
                let height = |editor: &mut Self, x: f32, z: f32| {
                    editor.terrain_height(terrain, x, z).unwrap_or(point.y)
                };
                let dx =
                    height(self, point.x + step, point.z) - height(self, point.x - step, point.z);
                let dz =
                    height(self, point.x, point.z + step) - height(self, point.x, point.z - step);
                let normal = Vec3::new(-dx, 2.0 * step, -dz).normalize_or(Vec3::Y);
                best = Some(SurfaceHit {
                    entity: None,
                    point,
                    normal,
                    distance,
                });
            }
        }
        best
    }

    /// The vertex (or, for an entity without a mesh, the corner of its bounds) that appears
    /// nearest to a point of the scene view (normalized coordinates), within `radius` of it
    /// (in the same units along the view's height). Hidden entities, `exclude` and their
    /// children are left out, and so are meshes too big to search.
    pub fn nearest_vertex(
        &mut self,
        camera: &EditorCamera,
        aspect: f32,
        at: Vec2,
        radius: f32,
        exclude: &[Entity],
    ) -> Option<Vec3> {
        let skip: HashSet<Entity> = self.with_descendants(exclude);
        let rows: Vec<Entity> = self
            .hierarchy()
            .into_iter()
            .map(|row| row.entity)
            .filter(|e| !skip.contains(e) && !self.is_hidden(*e))
            .collect();
        let view_projection = camera.view_projection(aspect);
        let mut best: Option<(f32, Vec3)> = None;
        let mut consider = |point: Vec3| {
            let clip = view_projection * point.extend(1.0);
            if clip.w <= 1e-5 && !camera.orthographic {
                return;
            }
            let ndc = clip.truncate() / clip.w;
            if !(0.0..=1.0).contains(&ndc.z) {
                return;
            }
            let uv = Vec2::new((ndc.x + 1.0) * 0.5, (1.0 - ndc.y) * 0.5);
            let offset = (uv - at) * Vec2::new(aspect, 1.0);
            let distance = offset.length();
            if distance <= radius && best.is_none_or(|(nearest, _)| distance < nearest) {
                best = Some((distance, point));
            }
        };
        for entity in rows {
            if self
                .description(entity)
                .is_some_and(|d| d.terrain.is_some())
            {
                continue;
            }
            match self.mesh_geometry(entity) {
                Some((geometry, matrix)) => {
                    for &p in &geometry.positions {
                        consider(matrix.transform_point3(p));
                    }
                }
                None => {
                    for (bounds, matrix) in self.shapes(entity) {
                        for corner in bounds.corners() {
                            consider(matrix.transform_point3(corner));
                        }
                    }
                }
            }
        }
        best.map(|(_, point)| point)
    }

    /// An entity's edges in world space, for drawing it as a wireframe: its mesh's, or its
    /// bounds' when it has no mesh (or one too big to load).
    pub fn wire_edges(&mut self, entity: Entity) -> Vec<(Vec3, Vec3)> {
        match self.mesh_geometry(entity) {
            Some((geometry, matrix)) => geometry
                .edges
                .iter()
                .map(|&[a, b]| {
                    (
                        matrix.transform_point3(geometry.positions[a as usize]),
                        matrix.transform_point3(geometry.positions[b as usize]),
                    )
                })
                .collect(),
            None => {
                const EDGES: [(usize, usize); 12] = [
                    (0, 1),
                    (1, 2),
                    (2, 3),
                    (3, 0),
                    (4, 5),
                    (5, 6),
                    (6, 7),
                    (7, 4),
                    (0, 4),
                    (1, 5),
                    (2, 6),
                    (3, 7),
                ];
                let mut edges = Vec::new();
                for (bounds, matrix) in self.shapes(entity) {
                    let corners = bounds.corners().map(|c| matrix.transform_point3(c));
                    edges.extend(EDGES.iter().map(|&(a, b)| (corners[a], corners[b])));
                }
                edges
            }
        }
    }

    /// `entities` and everything under them.
    pub(crate) fn with_descendants(&self, entities: &[Entity]) -> HashSet<Entity> {
        let mut all = HashSet::new();
        let mut stack = entities.to_vec();
        while let Some(entity) = stack.pop() {
            if all.insert(entity) {
                stack.extend(self.children_of(entity));
            }
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cube_has_twelve_edges_and_is_hit_on_its_face() {
        let cube = MeshGeometry::from_meshes([(MeshData::cube(1.0), Mat4::IDENTITY)]);
        // Six faces of two triangles: 12 outline edges and 6 diagonals.
        assert_eq!(cube.edges.len(), 18);
        let (t, normal) = cube
            .raycast(Vec3::new(0.1, 5.0, 0.2), Vec3::NEG_Y)
            .expect("hits the top");
        assert!((t - 4.5).abs() < 1e-5);
        assert!(normal.normalize().abs_diff_eq(Vec3::Y, 1e-5));
    }
}
