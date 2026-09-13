//! ABI 1.3: fixed-step time and the transform hierarchy.

use ackee_script_api::*;

use crate::{Context, Entity, Transform};

impl Context<'_> {
    /// Number of fixed simulation steps so far; inside `on_fixed_tick`, the current step
    /// (starting at 1).
    pub fn fixed_tick(&self) -> u64 {
        // SAFETY: calling an engine function with the engine-provided host pointer.
        unsafe { (self.api().fixed_tick)(self.raw.host) }
    }

    /// Length of a fixed simulation step in seconds.
    pub fn fixed_step(&self) -> f32 {
        // SAFETY: as above.
        unsafe { (self.api().fixed_step_seconds)(self.raw.host) }
    }

    /// This entity's transform relative to its parent (its world transform if it has no
    /// parent; identity if it has no transform).
    pub fn local_transform(&self) -> Transform {
        self.local_transform_of(self.entity()).unwrap_or_default()
    }

    pub fn local_transform_of(&self, entity: Entity) -> Option<Transform> {
        let mut out = Transform::default().to_raw();
        // SAFETY: `out` is a valid, writable `AckeeTransform`.
        let status = unsafe { (self.api().get_local_transform)(self.raw.host, entity.0, &mut out) };
        (status == ACKEE_OK).then(|| Transform::from_raw(&out))
    }

    pub fn set_local_transform(&mut self, transform: &Transform) {
        self.set_local_transform_of(self.entity(), transform);
    }

    pub fn set_local_transform_of(&mut self, entity: Entity, transform: &Transform) -> bool {
        let raw = transform.to_raw();
        // SAFETY: `raw` is a valid `AckeeTransform`.
        unsafe { (self.api().set_local_transform)(self.raw.host, entity.0, &raw) == ACKEE_OK }
    }

    /// The entity's parent, if it has one.
    pub fn parent_of(&self, entity: Entity) -> Option<Entity> {
        // SAFETY: as above.
        let raw = unsafe { (self.api().get_parent)(self.raw.host, entity.0) };
        (raw.generation != 0).then_some(Entity(raw))
    }

    /// Makes `parent` the entity's parent (or detaches it with `None`). With
    /// `keep_world_transform` the entity stays where it is; otherwise it keeps its local
    /// transform and moves with the parent. Returns `false` on cycles or dead entities.
    pub fn set_parent(
        &mut self,
        entity: Entity,
        parent: Option<Entity>,
        keep_world_transform: bool,
    ) -> bool {
        let parent = parent.map_or(AckeeEntity::default(), |p| p.0);
        // SAFETY: as above.
        unsafe {
            (self.api().set_parent)(self.raw.host, entity.0, parent, keep_world_transform)
                == ACKEE_OK
        }
    }

    /// The entity's children, in order.
    pub fn children_of(&self, entity: Entity) -> Vec<Entity> {
        // SAFETY: as above.
        let count = unsafe { (self.api().child_count)(self.raw.host, entity.0) };
        (0..count)
            .filter_map(|i| {
                // SAFETY: as above.
                let raw = unsafe { (self.api().child_at)(self.raw.host, entity.0, i) };
                (raw.generation != 0).then_some(Entity(raw))
            })
            .collect()
    }
}
