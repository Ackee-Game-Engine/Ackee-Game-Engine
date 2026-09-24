//! Selecting entities by clicking in the scene view.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ackee_engine::core::math::{Mat4, Quat, Vec3};
use ackee_engine::scene::Transform;
use ackee_engine::scene::format::{EntityDesc, MeshDesc, ShapeDesc};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    /// Unit length.
    pub direction: Vec3,
}

/// An axis-aligned box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn centered(half_extents: Vec3) -> Self {
        Self {
            min: -half_extents,
            max: half_extents,
        }
    }

    pub fn from_points(points: impl IntoIterator<Item = Vec3>) -> Option<Self> {
        let mut points = points.into_iter();
        let first = points.next()?;
        Some(points.fold(
            Self {
                min: first,
                max: first,
            },
            |b, p| Self {
                min: b.min.min(p),
                max: b.max.max(p),
            },
        ))
    }

    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    pub fn corners(&self) -> [Vec3; 8] {
        let (a, b) = (self.min, self.max);
        [
            Vec3::new(a.x, a.y, a.z),
            Vec3::new(b.x, a.y, a.z),
            Vec3::new(b.x, b.y, a.z),
            Vec3::new(a.x, b.y, a.z),
            Vec3::new(a.x, a.y, b.z),
            Vec3::new(b.x, a.y, b.z),
            Vec3::new(b.x, b.y, b.z),
            Vec3::new(a.x, b.y, b.z),
        ]
    }
}

impl Ray {
    /// Distance along the ray to a box placed in the world by `matrix`, if it is hit in front
    /// of the origin (a ray starting inside the box hits at distance 0).
    pub fn intersect_box(&self, bounds: &Aabb, matrix: &Mat4) -> Option<f32> {
        if matrix.determinant().abs() < 1e-12 {
            return None;
        }
        let inverse = matrix.inverse();
        // Not normalized, so the hit parameter is also the world-space distance.
        let origin = inverse.transform_point3(self.origin);
        let direction = inverse.transform_vector3(self.direction);
        let (mut near, mut far) = (f32::NEG_INFINITY, f32::INFINITY);
        for axis in 0..3 {
            let (o, d) = (origin[axis], direction[axis]);
            let (lo, hi) = (bounds.min[axis], bounds.max[axis]);
            if d.abs() < 1e-9 {
                if o < lo || o > hi {
                    return None;
                }
                continue;
            }
            let (t1, t2) = ((lo - o) / d, (hi - o) / d);
            near = near.max(t1.min(t2));
            far = far.min(t1.max(t2));
            if near > far {
                return None;
            }
        }
        (far >= 0.0).then_some(near.max(0.0))
    }

    /// The point `distance` along the ray.
    pub fn at(&self, distance: f32) -> Vec3 {
        self.origin + self.direction * distance
    }

    /// Where the ray crosses the horizontal plane at `height`, if it does in front of the origin.
    pub fn intersect_plane_y(&self, height: f32) -> Option<Vec3> {
        if self.direction.y.abs() < 1e-6 {
            return None;
        }
        let t = (height - self.origin.y) / self.direction.y;
        (t >= 0.0).then(|| self.origin + self.direction * t)
    }
}

/// Size of the clickable box around entities without a mesh or collider (lights, cameras).
const MARKER_HALF_SIZE: f32 = 0.35;

/// Local bounds of glTF meshes, loaded on first use.
#[derive(Debug, Default)]
pub struct MeshBounds {
    models: HashMap<PathBuf, Option<Aabb>>,
}

impl MeshBounds {
    /// Pickable boxes of a (prefab-resolved) entity: its mesh (scaled with the entity), its
    /// collider (colliders use absolute sizes), or a small marker.
    pub fn shapes(
        &mut self,
        desc: &EntityDesc,
        transform: &Transform,
        asset_root: &Path,
    ) -> Vec<(Aabb, Mat4)> {
        let unscaled = Mat4::from_rotation_translation(transform.rotation, transform.translation);
        let mut shapes = Vec::new();
        if let Some(mesh) = &desc.mesh
            && let Some(bounds) = self.mesh(mesh, asset_root)
        {
            shapes.push((bounds, transform.matrix()));
        }
        if let Some(sprite) = &desc.sprite {
            let [w, h] = sprite.size;
            let [ax, ay] = sprite.anchor;
            let bounds = Aabb {
                min: Vec3::new(-ax * w, -ay * h, -0.01),
                max: Vec3::new((1.0 - ax) * w, (1.0 - ay) * h, 0.01),
            };
            shapes.push((bounds, transform.matrix()));
        }
        if let Some(collider) = &desc.collider {
            let centered = |half| Some((Aabb::centered(half), unscaled));
            let shape = match &collider.shape {
                ShapeDesc::Cuboid { half_extents } => centered(Vec3::from(*half_extents)),
                ShapeDesc::Ball { radius } => centered(Vec3::splat(*radius)),
                ShapeDesc::Capsule {
                    half_height,
                    radius,
                } => centered(Vec3::new(*radius, half_height + radius, *radius)),
                ShapeDesc::Cylinder {
                    half_height,
                    radius,
                }
                | ShapeDesc::Cone {
                    half_height,
                    radius,
                } => centered(Vec3::new(*radius, *half_height, *radius)),
                ShapeDesc::RoundCuboid {
                    half_extents,
                    border_radius,
                } => centered(Vec3::from(*half_extents) + *border_radius),
                // Mesh shapes follow the mesh, scaled with the entity.
                ShapeDesc::ConvexHull { mesh } | ShapeDesc::TriMesh { mesh } => self
                    .mesh(&MeshDesc::Gltf(mesh.clone()), asset_root)
                    .map(|bounds| (bounds, transform.matrix())),
                ShapeDesc::HeightField { size, heights, .. } => {
                    let low = heights.iter().copied().fold(0.0f32, f32::min);
                    let high = heights.iter().copied().fold(0.0f32, f32::max);
                    let bounds = Aabb {
                        min: Vec3::new(-size[0] / 2.0, low * size[1], -size[2] / 2.0),
                        max: Vec3::new(size[0] / 2.0, high * size[1], size[2] / 2.0),
                    };
                    Some((bounds, unscaled))
                }
            };
            shapes.extend(shape);
        }
        if shapes.is_empty() {
            shapes.push((Aabb::centered(Vec3::splat(MARKER_HALF_SIZE)), unscaled));
        }
        shapes
    }

    pub fn mesh(&mut self, mesh: &MeshDesc, asset_root: &Path) -> Option<Aabb> {
        match mesh {
            MeshDesc::Cube | MeshDesc::Sphere => Some(Aabb::centered(Vec3::splat(0.5))),
            MeshDesc::Plane { .. } => Some(Aabb::centered(Vec3::new(0.5, 0.01, 0.5))),
            MeshDesc::Capsule {
                radius,
                half_height,
            } => Some(Aabb::centered(Vec3::new(
                *radius,
                half_height + radius,
                *radius,
            ))),
            MeshDesc::Gltf(file) | MeshDesc::Virtual(file) => {
                let path = asset_root.join(file);
                *self.models.entry(path.clone()).or_insert_with(|| {
                    let model = ackee_engine::asset::load_gltf(&path).ok()?;
                    Aabb::from_points(
                        model
                            .primitives
                            .iter()
                            .flat_map(|p| p.mesh.positions.iter().map(|&v| Vec3::from(v))),
                    )
                })
            }
        }
    }

    /// Forgets cached glTF bounds (after files change).
    pub fn clear(&mut self) {
        self.models.clear();
    }
}

/// The closest hit among `candidates` (anything with shapes), as its key and distance.
pub fn pick<K: Copy>(
    ray: &Ray,
    candidates: impl IntoIterator<Item = (K, Vec<(Aabb, Mat4)>)>,
) -> Option<(K, f32)> {
    candidates
        .into_iter()
        .filter_map(|(key, shapes)| {
            shapes
                .iter()
                .filter_map(|(bounds, matrix)| ray.intersect_box(bounds, matrix))
                .min_by(f32::total_cmp)
                .map(|distance| (key, distance))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// A world-space bounding sphere for framing a selection in the view.
pub fn bounding_sphere(shapes: &[(Aabb, Mat4)]) -> Option<(Vec3, f32)> {
    let points: Vec<Vec3> = shapes
        .iter()
        .flat_map(|(bounds, matrix)| bounds.corners().map(|c| matrix.transform_point3(c)))
        .collect();
    let bounds = Aabb::from_points(points.iter().copied())?;
    let center = bounds.center();
    let radius = points
        .iter()
        .map(|p| p.distance(center))
        .fold(0.0, f32::max);
    Some((center, radius))
}

/// A rotation that is safe to feed back into scenes (normalized, no NaNs).
pub fn sanitize_rotation(rotation: Quat) -> Quat {
    if rotation.is_finite() && rotation.length_squared() > 1e-8 {
        rotation.normalize()
    } else {
        Quat::IDENTITY
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_engine::scene::format::ColliderDesc;

    fn ray(origin: [f32; 3], direction: [f32; 3]) -> Ray {
        Ray {
            origin: Vec3::from(origin),
            direction: Vec3::from(direction).normalize(),
        }
    }

    #[test]
    fn ray_box_intersection_respects_the_transform() {
        let unit = Aabb::centered(Vec3::splat(0.5));
        let down = ray([0.0, 10.0, 0.0], [0.0, -1.0, 0.0]);
        assert_eq!(down.intersect_box(&unit, &Mat4::IDENTITY), Some(9.5));

        let scaled_moved = Transform::from_xyz(1.0, 0.0, 0.0).with_scale(Vec3::new(4.0, 2.0, 1.0));
        assert_eq!(
            down.intersect_box(&unit, &scaled_moved.matrix()),
            Some(9.0),
            "x in [-1, 3], y in [-1, 1]"
        );
        let miss = ray([0.0, 10.0, 0.7], [0.0, -1.0, 0.0]);
        assert_eq!(miss.intersect_box(&unit, &scaled_moved.matrix()), None);

        let mut rotated = Transform::default().with_scale(Vec3::new(4.0, 1.0, 1.0));
        rotated.rotate_y(std::f32::consts::FRAC_PI_2);
        let along_z = ray([0.0, 0.0, -10.0], [0.0, 0.0, 1.0]);
        let hit = along_z.intersect_box(&unit, &rotated.matrix()).unwrap();
        assert!((hit - 8.0).abs() < 1e-4, "long axis now along z: {hit}");

        let behind = ray([0.0, 10.0, 0.0], [0.0, 1.0, 0.0]);
        assert_eq!(behind.intersect_box(&unit, &Mat4::IDENTITY), None);
        let inside = ray([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
        assert_eq!(inside.intersect_box(&unit, &Mat4::IDENTITY), Some(0.0));
        assert_eq!(down.intersect_box(&unit, &Mat4::ZERO), None);
    }

    #[test]
    fn picks_the_closest_entity() {
        let mut bounds = MeshBounds::default();
        let root = Path::new(".");
        let cube = EntityDesc {
            mesh: Some(MeshDesc::Cube),
            ..Default::default()
        };
        let sensor = EntityDesc {
            collider: Some(ColliderDesc {
                shape: ShapeDesc::Ball { radius: 1.0 },
                ..Default::default()
            }),
            ..Default::default()
        };
        let light = EntityDesc::default();
        let candidates = [
            (
                "far cube",
                bounds.shapes(&cube, &Transform::from_xyz(0.0, 0.0, -10.0), root),
            ),
            (
                "sensor",
                bounds.shapes(&sensor, &Transform::from_xyz(0.0, 0.0, -5.0), root),
            ),
            (
                "light",
                bounds.shapes(&light, &Transform::from_xyz(2.0, 0.0, -1.0), root),
            ),
        ];
        let forward = ray([0.0, 0.0, 0.0], [0.0, 0.0, -1.0]);
        let (hit, distance) = pick(&forward, candidates.clone()).unwrap();
        assert_eq!((hit, distance), ("sensor", 4.0));
        let right = ray([2.0, 0.0, 0.0], [0.0, 0.0, -1.0]);
        assert_eq!(pick(&right, candidates.clone()).unwrap().0, "light");
        let nothing = ray([0.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        assert!(pick(&nothing, candidates).is_none());
    }

    #[test]
    fn gltf_bounds_and_framing() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/assets");
        let mut bounds = MeshBounds::default();
        let model = bounds
            .mesh(&MeshDesc::Gltf("cube.gltf".into()), &root)
            .unwrap();
        assert!((model.max - model.min).min_element() > 0.1, "{model:?}");
        assert_eq!(
            bounds.mesh(&MeshDesc::Gltf("missing.gltf".into()), &root),
            None
        );

        let shapes = [(
            Aabb::centered(Vec3::splat(1.0)),
            Mat4::from_translation(Vec3::X * 5.0),
        )];
        let (center, radius) = bounding_sphere(&shapes).unwrap();
        assert_eq!(center, Vec3::X * 5.0);
        assert!((radius - 3f32.sqrt()).abs() < 1e-5);

        let ground = ray([0.0, 5.0, 0.0], [1.0, -1.0, 0.0])
            .intersect_plane_y(0.0)
            .unwrap();
        assert!(ground.abs_diff_eq(Vec3::new(5.0, 0.0, 0.0), 1e-4));
        assert_eq!(
            sanitize_rotation(Quat::from_xyzw(f32::NAN, 0.0, 0.0, 1.0)),
            Quat::IDENTITY
        );
    }
}
