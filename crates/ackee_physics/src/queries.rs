//! Shape casts, point projection, contact manifolds and contact force events.

use rapier3d::parry::query::{ShapeCastOptions, ShapeCastStatus};

use super::*;

/// The first collider a cast shape touches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShapeHit {
    pub entity: Entity,
    /// How far the shape travelled along the (normalized) direction before touching.
    pub distance: f32,
    /// Where they touch, on the hit collider, in world space.
    pub point: Vec3,
    /// The hit collider's outward surface normal there.
    pub normal: Vec3,
    /// The shape already overlapped the collider where it started (`point` and `normal` are
    /// then approximate).
    pub started_inside: bool,
    /// The ragdoll bone that was hit, when the collider is a bone body's.
    pub bone: Option<u16>,
}

/// The closest point on a collider to a query point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointHit {
    pub entity: Entity,
    /// On the collider's surface (or the query point itself, inside a solid query).
    pub point: Vec3,
    /// The query point is inside the collider.
    pub inside: bool,
    pub distance: f32,
}

/// One touching point between two colliders.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContactPoint {
    /// On this entity's collider, in world space.
    pub point: Vec3,
    /// Negative while the colliders overlap (by that much), positive for a predicted contact
    /// still apart.
    pub separation: f32,
    /// The impulse the solver applied at this point in the last step (N·s).
    pub impulse: f32,
}

/// How an entity's collider touches another collider.
#[derive(Debug, Clone, PartialEq)]
pub struct Contact {
    pub other: Entity,
    /// World-space normal pointing from this entity's collider toward the other.
    pub normal: Vec3,
    pub points: Vec<ContactPoint>,
    /// The total impulse pushing this entity's collider away from the other in the last step.
    pub impulse: Vec3,
}

/// Two colliders pushed on each other harder than one of them's `force_event_threshold`
/// during a step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContactForceEvent {
    pub a: Entity,
    pub b: Entity,
    /// The sum of the contact forces on `a`'s collider (N).
    pub total_force: Vec3,
    /// The sum of the magnitudes of the individual contact forces (N).
    pub total_force_magnitude: f32,
    /// The strongest single contact force (N) and its direction.
    pub max_force_magnitude: f32,
    pub max_force_direction: Vec3,
    /// This step is the first one above the threshold since the pair last dropped below it.
    pub started: bool,
    /// Whether the force is over a threshold one of the pair asked for itself
    /// (`force_event_threshold`): what gameplay hears. An event only an impact threshold made
    /// (Phase 40f) is not.
    pub asked: bool,
    /// This step is the first one above the lower of the pair's thresholds, impact threshold
    /// included: what an impact sound starts on.
    pub impact_started: bool,
}

/// A rapier shape for a primitive shape description (mesh shapes and height fields can't be
/// cast or used in queries).
pub(crate) fn query_shape(shape: &ShapeDesc) -> Option<SharedShape> {
    Some(match shape {
        ShapeDesc::Cuboid {
            half_extents: [x, y, z],
        } => SharedShape::cuboid(*x, *y, *z),
        ShapeDesc::Ball { radius } => SharedShape::ball(*radius),
        ShapeDesc::Capsule {
            half_height,
            radius,
        } => SharedShape::capsule_y(*half_height, *radius),
        ShapeDesc::Cylinder {
            half_height,
            radius,
        } => SharedShape::cylinder(*half_height, *radius),
        ShapeDesc::Cone {
            half_height,
            radius,
        } => SharedShape::cone(*half_height, *radius),
        ShapeDesc::RoundCuboid {
            half_extents: [x, y, z],
            border_radius,
        } => SharedShape::round_cuboid(*x, *y, *z, *border_radius),
        ShapeDesc::ConvexHull { .. }
        | ShapeDesc::TriMesh { .. }
        | ShapeDesc::HeightField { .. } => {
            return None;
        }
    })
}

/// Entities in a stable order (by index), each once: how overlap queries answer.
pub(crate) fn entity_order(mut entities: Vec<Entity>) -> Vec<Entity> {
    entities.sort_by_key(|e| (e.index(), e.generation()));
    entities.dedup();
    entities
}

impl Physics {
    /// The entities whose solid colliders on the layers in `mask` overlap a primitive `shape`
    /// at `position`, turned by `rotation`, now (Phase 39c): no sensor and no step needed. They
    /// are answered from rapier's query pipeline, as raycasts are, so colliders moved since
    /// the last step are where that step left them. Sensors are left out, an entity with
    /// several colliders is listed once, and the order is the entities' (as
    /// [`Physics::overlapping_layers`] answers). Empty for mesh shapes and height fields.
    pub fn overlap_shape(
        &self,
        shape: &ShapeDesc,
        position: Vec3,
        rotation: Quat,
        mask: LayerMask,
        exclude: Option<Entity>,
    ) -> Vec<Entity> {
        let Some(shape) = query_shape(shape) else {
            return Vec::new();
        };
        let on_layers = on_layers(mask);
        let excluded = self.excluded_bodies(exclude);
        let wanted = |handle: ColliderHandle, collider: &rapier3d::geometry::Collider| {
            on_layers(handle, collider)
                && collider
                    .parent()
                    .is_none_or(|body| !excluded.contains(&body))
        };
        let filter = QueryFilter::default().exclude_sensors().predicate(&wanted);
        let found: Vec<Entity> = self
            .world
            .intersect_shape(Pose::from_parts(position, rotation), &*shape, filter)
            .filter_map(|(handle, _)| self.entity_by_collider.get(&handle).copied())
            .collect();
        entity_order(found)
    }

    /// [`Physics::overlap_shape`] for a sphere.
    pub fn overlap_sphere(&self, center: Vec3, radius: f32, mask: LayerMask) -> Vec<Entity> {
        self.overlap_shape(
            &ShapeDesc::Ball { radius },
            center,
            Quat::IDENTITY,
            mask,
            None,
        )
    }

    /// [`Physics::overlap_shape`] for a box of `half_extents`, turned by `rotation`.
    pub fn overlap_box(
        &self,
        center: Vec3,
        half_extents: Vec3,
        rotation: Quat,
        mask: LayerMask,
    ) -> Vec<Entity> {
        self.overlap_shape(
            &ShapeDesc::Cuboid {
                half_extents: half_extents.to_array(),
            },
            center,
            rotation,
            mask,
            None,
        )
    }

    /// [`Physics::overlap_shape`] for a capsule standing along its local Y, `half_height`
    /// from its centre to each hemisphere's centre.
    pub fn overlap_capsule(
        &self,
        center: Vec3,
        half_height: f32,
        radius: f32,
        rotation: Quat,
        mask: LayerMask,
    ) -> Vec<Entity> {
        self.overlap_shape(
            &ShapeDesc::Capsule {
                half_height,
                radius,
            },
            center,
            rotation,
            mask,
            None,
        )
    }

    /// Sweeps a primitive `shape` from `position` (turned by `rotation`) along `direction` for up
    /// to `max_distance` meters and returns the first solid collider on the layers in `mask` it
    /// touches. `None` also for mesh shapes and height fields, which can't be cast.
    #[allow(clippy::too_many_arguments)]
    pub fn shape_cast(
        &self,
        shape: &ShapeDesc,
        position: Vec3,
        rotation: Quat,
        direction: Vec3,
        max_distance: f32,
        exclude: Option<Entity>,
        mask: LayerMask,
    ) -> Option<ShapeHit> {
        let shape = query_shape(shape)?;
        let direction = direction.try_normalize()?;
        let on_layers = on_layers(mask);
        // `exclude` means the whole entity, ragdoll bones and all (see `Physics::bodies_of`).
        let excluded = self.excluded_bodies(exclude);
        let wanted = |handle: ColliderHandle, collider: &rapier3d::geometry::Collider| {
            on_layers(handle, collider)
                && collider
                    .parent()
                    .is_none_or(|body| !excluded.contains(&body))
        };
        let filter = QueryFilter::default().exclude_sensors().predicate(&wanted);
        let options = ShapeCastOptions {
            max_time_of_impact: max_distance,
            target_distance: 0.0,
            stop_at_penetration: true,
            compute_impact_geometry_on_penetration: true,
        };
        let (handle, hit) = self.world.cast_shape(
            &Pose::from_parts(position, rotation),
            direction,
            &*shape,
            options,
            filter,
        )?;
        Some(ShapeHit {
            entity: *self.entity_by_collider.get(&handle)?,
            distance: hit.time_of_impact,
            point: hit.witness1,
            normal: hit.normal1,
            started_inside: hit.status == ShapeCastStatus::PenetratingOrWithinTargetDist,
            bone: self.bone_of_collider(handle),
        })
    }

    /// The closest point on a solid collider on the layers in `mask`, within `max_distance`.
    /// With `solid`, a point inside a collider projects onto itself; otherwise onto the
    /// collider's surface.
    pub fn project_point(
        &self,
        point: Vec3,
        max_distance: f32,
        solid: bool,
        mask: LayerMask,
    ) -> Option<PointHit> {
        let on_layers = on_layers(mask);
        let filter = QueryFilter::default()
            .exclude_sensors()
            .predicate(&on_layers);
        let (handle, projection) = self
            .world
            .project_point(point, max_distance, solid, filter)?;
        Some(PointHit {
            entity: *self.entity_by_collider.get(&handle)?,
            point: projection.point,
            inside: projection.is_inside,
            distance: if projection.is_inside {
                0.0
            } else {
                projection.point.distance(point)
            },
        })
    }

    /// What the entity's collider is touching: one [`Contact`] per other collider with points
    /// in its contact manifolds. Sensors have no contacts (see [`Physics::overlapping`]).
    pub fn contacts(&self, entity: Entity) -> Vec<Contact> {
        let collider = match self.records.get(&entity) {
            Some(record) => record.collider,
            None => self.attached.get(&entity).map(|a| a.collider),
        };
        let Some(handle) = collider else {
            return Vec::new();
        };
        let mut contacts = Vec::new();
        for pair in self.world.contact_pairs_with(handle) {
            if !pair.has_any_active_contact() {
                continue;
            }
            let this_is_first = pair.collider1 == handle;
            let other = if this_is_first {
                pair.collider2
            } else {
                pair.collider1
            };
            let (Some(&other), Some(first), Some(second)) = (
                self.entity_by_collider.get(&other),
                self.world.colliders.get(pair.collider1),
                self.world.colliders.get(pair.collider2),
            ) else {
                continue;
            };
            let sign = if this_is_first { 1.0 } else { -1.0 };
            let mut normal = Vec3::ZERO;
            let mut points = Vec::new();
            for manifold in pair.solver_manifolds() {
                normal += manifold.data.normal;
                for tracked in &manifold.points {
                    let point = if this_is_first {
                        *first.position() * tracked.local_p1
                    } else {
                        *second.position() * tracked.local_p2
                    };
                    points.push(ContactPoint {
                        point,
                        separation: tracked.dist,
                        impulse: tracked.data.impulse,
                    });
                }
            }
            contacts.push(Contact {
                other,
                normal: (normal * sign).normalize_or_zero(),
                points,
                impulse: -pair.total_impulse() * sign,
            });
        }
        contacts
    }

    /// Contact force events from the steps since [`Physics::begin_frame`] (or the last
    /// [`Physics::step`]), for colliders with a `force_event_threshold`.
    pub fn force_events(&self) -> &[ContactForceEvent] {
        &self.force_events
    }
}

/// Solid colliders that queries can't find yet (Phase 45): made since the last step, so not in
/// the broad phase that rays search, or not taken in by a sync at all. A wall spawned or
/// streamed in during a tick is one of these until the next step; perception asks
/// [`PendingColliders::blocks`] so it doesn't see through such a wall on its first tick.
#[derive(Default)]
pub struct PendingColliders {
    /// Shapes known exactly: where each is, and its layers.
    exact: Vec<(Entity, SharedShape, Pose, u32)>,
    /// Mesh shapes and height fields not built yet: their bounds in world space, and layers.
    bounds: Vec<(Entity, Vec3, Vec3, u32)>,
}

impl std::fmt::Debug for PendingColliders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingColliders")
            .field("exact", &self.exact.len())
            .field("bounds", &self.bounds.len())
            .finish()
    }
}

impl PendingColliders {
    pub fn is_empty(&self) -> bool {
        self.exact.is_empty() && self.bounds.is_empty()
    }

    /// Whether the segment from `from` to `to` passes through one of them on a layer in
    /// `mask`, leaving out `exclude`'s colliders. Exact for primitive shapes and for anything
    /// already built; by its bounds for a mesh or height field that isn't, which can only
    /// block more than the shape would, for the one tick until the step builds it.
    pub fn blocks(&self, from: Vec3, to: Vec3, mask: LayerMask, exclude: &[Entity]) -> bool {
        let offset = to - from;
        let length = offset.length();
        let Some(direction) = offset.try_normalize() else {
            return false;
        };
        let ray = Ray::new(from, direction);
        let wanted =
            |entity: &Entity, layers: u32| layers & mask.0 != 0 && !exclude.contains(entity);
        self.exact.iter().any(|(entity, shape, pose, layers)| {
            wanted(entity, *layers) && shape.cast_ray(pose, &ray, length, true).is_some()
        }) || self.bounds.iter().any(|(entity, min, max, layers)| {
            wanted(entity, *layers) && segment_meets_box(from, offset, *min, *max)
        })
    }
}

/// Whether `from + t * offset`, for `t` in 0..=1, meets the box from `min` to `max`.
fn segment_meets_box(from: Vec3, offset: Vec3, min: Vec3, max: Vec3) -> bool {
    let (mut near, mut far) = (0.0_f32, 1.0_f32);
    for axis in 0..3 {
        let (o, d, lo, hi) = (from[axis], offset[axis], min[axis], max[axis]);
        if d.abs() <= f32::EPSILON {
            if o < lo || o > hi {
                return false;
            }
            continue;
        }
        let (a, b) = ((lo - o) / d, (hi - o) / d);
        near = near.max(a.min(b));
        far = far.min(a.max(b));
        if near > far {
            return false;
        }
    }
    true
}

/// The world-space bounds of `points`, placed by `transform`.
fn placed_bounds(
    points: impl Iterator<Item = Vec3>,
    transform: &Transform,
) -> Option<(Vec3, Vec3)> {
    points
        .map(|p| transform.translation + transform.rotation * p)
        .fold(None, |bounds, p| match bounds {
            None => Some((p, p)),
            Some((min, max)) => Some((min.min(p), max.max(p))),
        })
}

impl Physics {
    /// The solid colliders queries can't find yet: see [`PendingColliders`]. Empty in the
    /// usual tick, when nothing was spawned since the last step.
    pub fn pending_colliders(&self, world: &World) -> PendingColliders {
        let mut pending = PendingColliders::default();
        // Built and in the sets, but not in the broad phase until the step.
        for &handle in &self.fresh {
            let (Some(collider), Some(&entity)) = (
                self.world.colliders.get(handle),
                self.entity_by_collider.get(&handle),
            ) else {
                continue;
            };
            if collider.is_sensor() {
                continue;
            }
            pending.exact.push((
                entity,
                collider.shared_shape().clone(),
                *collider.position(),
                collider.collision_groups().memberships.bits(),
            ));
        }
        // Not taken in yet: what the next sync will add.
        for (entity, collider) in world.query_ref::<(Entity, &Collider)>() {
            let c = &collider.0;
            if c.sensor
                || self.records.contains_key(&entity)
                || self.attached.contains_key(&entity)
                || self.invalid.contains(&entity)
            {
                continue;
            }
            let Some(transform) = world_transform(world, entity) else {
                continue;
            };
            let layers = self
                .layers
                .groups(self.layers.index(&c.layer).unwrap_or(0))
                .memberships
                .bits();
            if let Some(shape) = query_shape(&c.shape) {
                let pose = Pose::from_parts(transform.translation, transform.rotation);
                pending.exact.push((entity, shape, pose, layers));
                continue;
            }
            let bounds = match &c.shape {
                ShapeDesc::ConvexHull { .. } | ShapeDesc::TriMesh { .. } => {
                    let Some(mesh) = world.get::<ColliderMesh>(entity) else {
                        // Not built until its mesh is there, so not a wall yet either.
                        continue;
                    };
                    let scale = transform.scale;
                    placed_bounds(mesh.0.vertices.iter().map(|v| *v * scale), &transform)
                }
                ShapeDesc::HeightField { size, heights, .. } => {
                    let (low, high) = heights
                        .iter()
                        .fold((f32::MAX, f32::MIN), |(lo, hi), h| (lo.min(*h), hi.max(*h)));
                    let (x, z) = (size[0] * 0.5, size[2] * 0.5);
                    let (low, high) = (low * size[1], high * size[1]);
                    let corners = [low, high].into_iter().flat_map(|y| {
                        [(-x, -z), (x, -z), (-x, z), (x, z)].map(|(cx, cz)| Vec3::new(cx, y, cz))
                    });
                    placed_bounds(corners, &transform)
                }
                _ => None,
            };
            if let Some((min, max)) = bounds {
                pending.bounds.push((entity, min, max, layers));
            }
        }
        pending
    }
}
