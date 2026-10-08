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
