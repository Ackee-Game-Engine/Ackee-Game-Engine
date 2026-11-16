//! Parent/child relationships between entities, and world-space transforms.
//!
//! An entity's [`Transform`] is relative to its [`Parent`], or to the world when it has
//! none. Only entities that take part in a hierarchy (they have a `Parent` or
//! [`Children`]) carry a [`GlobalTransform`], which [`propagate_transforms`] recomputes
//! once per frame for rendering. Everything else can ask for an up-to-date world-space
//! transform at any time with [`world_transform`].
//!
//! Keeping hierarchy components off entities that don't need them means scenes without
//! parenting store, iterate and render exactly as before.
//!
//! A schedule runs [`propagate_changed_transforms`] instead, which only walks the subtrees
//! under something that changed since it last ran: a level of thousands of pieces nothing
//! moves costs nothing a frame.
//!
//! World transforms compose translation, rotation and scale separately (like the
//! transforms themselves), so non-uniform scale on a rotated parent does not shear its
//! children.

use ackee_core::math::Vec3;
use std::collections::HashSet;

use ackee_ecs::{Added, Changed, Component, Entity, With, Without, World, WorldView};

use crate::Transform;

/// The entity this entity's [`Transform`] is relative to.
///
/// `repr(transparent)`: a module system's query reads it across the C ABI as an `AckeeEntity`.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parent(pub Entity);

impl Component for Parent {}

/// The entities whose [`Parent`] is this entity, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Children(pub Vec<Entity>);

impl Component for Children {}

/// World-space transform of an entity in a hierarchy, as of the last
/// [`propagate_transforms`].
///
/// `repr(transparent)`: a module system's query reads it as an `AckeeTransformData`.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlobalTransform(pub Transform);

impl Component for GlobalTransform {}

/// Why [`set_parent`] refused a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HierarchyError {
    /// The child or the new parent is not alive.
    NoSuchEntity(Entity),
    /// The new parent is the child itself or one of its descendants.
    Cycle,
}

impl std::fmt::Display for HierarchyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSuchEntity(e) => write!(f, "entity {e:?} does not exist"),
            Self::Cycle => f.write_str("an entity cannot be parented to itself or a descendant"),
        }
    }
}

impl std::error::Error for HierarchyError {}

impl Transform {
    /// This transform applied after `child`: `child` is relative to `self`, the result
    /// is relative to whatever `self` is relative to.
    #[must_use]
    pub fn mul_transform(&self, child: &Transform) -> Transform {
        Transform {
            translation: self.translation + self.rotation * (self.scale * child.translation),
            rotation: (self.rotation * child.rotation).normalize(),
            scale: self.scale * child.scale,
        }
    }

    /// The transform that, applied after `self`, gives `target`: the inverse of
    /// [`Transform::mul_transform`]. Zero scale components are treated as one.
    #[must_use]
    pub fn relative(&self, target: &Transform) -> Transform {
        let inverse_rotation = self.rotation.inverse();
        let scale = nonzero(self.scale);
        Transform {
            translation: (inverse_rotation * (target.translation - self.translation)) / scale,
            rotation: (inverse_rotation * target.rotation).normalize(),
            scale: target.scale / scale,
        }
    }

    /// Blends toward `other`: translation and scale linearly, rotation spherically.
    #[must_use]
    pub fn lerp(&self, other: &Transform, t: f32) -> Transform {
        Transform {
            translation: self.translation.lerp(other.translation, t),
            rotation: self.rotation.slerp(other.rotation, t),
            scale: self.scale.lerp(other.scale, t),
        }
    }
}

fn nonzero(v: Vec3) -> Vec3 {
    Vec3::new(
        if v.x == 0.0 { 1.0 } else { v.x },
        if v.y == 0.0 { 1.0 } else { v.y },
        if v.z == 0.0 { 1.0 } else { v.z },
    )
}

/// The live parent of `entity`, if it has one.
pub fn parent(world: &World, entity: Entity) -> Option<Entity> {
    world
        .get::<Parent>(entity)
        .map(|p| p.0)
        .filter(|&p| world.is_alive(p))
}

/// The children of `entity`, in order (empty if it has none).
pub fn children(world: &World, entity: Entity) -> &[Entity] {
    world
        .get::<Children>(entity)
        .map_or(&[], |c| c.0.as_slice())
}

/// `entity` and all of its descendants, parents before their children.
pub fn with_descendants(world: &World, entity: Entity) -> Vec<Entity> {
    let mut out = Vec::new();
    let mut stack = vec![entity];
    while let Some(e) = stack.pop() {
        if !world.is_alive(e) {
            continue;
        }
        out.push(e);
        stack.extend(children(world, e).iter().rev().copied());
    }
    out
}

/// What composing a world transform needs: an entity's local transform and its parent.
///
/// Implemented for the whole [`World`] and for a
/// [`SystemWorld`](ackee_ecs::SystemWorld) view, so a system that walks hierarchies is written
/// once and runs either way. A view must declare `reads::<Transform>()` and
/// `reads::<Parent>()`.
pub trait Hierarchy {
    fn local_transform(&self, entity: Entity) -> Option<&Transform>;
    fn parent_of(&self, entity: Entity) -> Option<Entity>;
}

impl Hierarchy for World {
    fn local_transform(&self, entity: Entity) -> Option<&Transform> {
        self.get::<Transform>(entity)
    }
    fn parent_of(&self, entity: Entity) -> Option<Entity> {
        parent(self, entity)
    }
}

impl Hierarchy for ackee_ecs::SystemWorld<'_> {
    fn local_transform(&self, entity: Entity) -> Option<&Transform> {
        self.get::<Transform>(entity)
    }
    fn parent_of(&self, entity: Entity) -> Option<Entity> {
        self.get::<Parent>(entity)
            .map(|p| p.0)
            .filter(|&p| self.is_alive(p))
    }
}

/// The entity's transform in world space, composed through its parents.
///
/// For an entity without a parent this is exactly its `Transform`.
pub fn world_transform(world: &impl Hierarchy, entity: Entity) -> Option<Transform> {
    let local = *world.local_transform(entity)?;
    let mut result = local;
    let mut current = entity;
    let mut depth = 0;
    while let Some(p) = world.parent_of(current) {
        let Some(parent_local) = world.local_transform(p) else {
            break;
        };
        result = parent_local.mul_transform(&result);
        current = p;
        depth += 1;
        debug_assert!(depth < 10_000, "hierarchy cycle through {entity:?}");
    }
    Some(result)
}

/// Sets the entity's transform so that it ends up at `target` in world space.
///
/// For an entity without a parent this sets its `Transform` to exactly `target`.
/// Inserts a `Transform` if the entity had none. Returns `false` if it isn't alive.
pub fn set_world_transform(world: &mut World, entity: Entity, target: Transform) -> bool {
    if !world.is_alive(entity) {
        return false;
    }
    let local = match parent(world, entity).and_then(|p| world_transform(world, p)) {
        Some(parent_world) => parent_world.relative(&target),
        None => target,
    };
    match world.get_mut::<Transform>(entity) {
        Some(transform) => *transform = local,
        None => {
            let _ = world.insert(entity, local);
        }
    }
    true
}

/// Makes `parent` the parent of `child` (or detaches it with `None`), appending it to the
/// parent's children.
///
/// With `keep_world_transform`, the child's local transform is adjusted so it doesn't
/// move; otherwise its local transform is kept and it moves with its new parent.
pub fn set_parent(
    world: &mut World,
    child: Entity,
    new_parent: Option<Entity>,
    keep_world_transform: bool,
) -> Result<(), HierarchyError> {
    if !world.is_alive(child) {
        return Err(HierarchyError::NoSuchEntity(child));
    }
    if let Some(p) = new_parent {
        if !world.is_alive(p) {
            return Err(HierarchyError::NoSuchEntity(p));
        }
        let mut ancestor = Some(p);
        while let Some(a) = ancestor {
            if a == child {
                return Err(HierarchyError::Cycle);
            }
            ancestor = parent(world, a);
        }
    }
    let old_parent = world.get::<Parent>(child).map(|p| p.0);
    if old_parent == new_parent {
        return Ok(());
    }
    let world_before = keep_world_transform
        .then(|| world_transform(world, child))
        .flatten();

    if let Some(old) = old_parent {
        world.remove::<Parent>(child);
        // Its world transform changes with its parent even when its own does not: marked, so
        // what follows transforms by their changes (the schedule's propagation, a physics
        // sync) sees it.
        let _ = world.get_mut::<Transform>(child);
        if let Some(siblings) = world.get_mut::<Children>(old) {
            siblings.0.retain(|&c| c != child);
            if siblings.0.is_empty() {
                world.remove::<Children>(old);
            }
        }
        leave_hierarchy_if_alone(world, old);
    }
    if let Some(p) = new_parent {
        let _ = world.insert(child, Parent(p));
        match world.get_mut::<Children>(p) {
            Some(children) => children.0.push(child),
            None => {
                let _ = world.insert(p, Children(vec![child]));
            }
        }
        for e in [p, child] {
            if !world.has::<GlobalTransform>(e) {
                let global = world_transform(world, e).unwrap_or_default();
                let _ = world.insert(e, GlobalTransform(global));
            }
        }
    }
    leave_hierarchy_if_alone(world, child);

    if let Some(target) = world_before {
        set_world_transform(world, child, target);
    }
    Ok(())
}

/// Like [`set_parent`], but places the child at `index` among the parent's children
/// (clamped to the end) instead of appending it. Also reorders a child that already has
/// this parent.
pub fn set_parent_at(
    world: &mut World,
    child: Entity,
    new_parent: Option<Entity>,
    index: usize,
    keep_world_transform: bool,
) -> Result<(), HierarchyError> {
    set_parent(world, child, new_parent, keep_world_transform)?;
    if let Some(p) = new_parent
        && let Some(children) = world.get_mut::<Children>(p)
    {
        children.0.retain(|&c| c != child);
        let index = index.min(children.0.len());
        children.0.insert(index, child);
    }
    Ok(())
}

/// Removes `GlobalTransform` from an entity that no longer has a parent or children.
fn leave_hierarchy_if_alone(world: &mut World, entity: Entity) {
    if !world.has::<Parent>(entity) && !world.has::<Children>(entity) {
        world.remove::<GlobalTransform>(entity);
    }
}

/// Detaches `entity` from its parent and its children from it, so it can be despawned
/// without leaving dangling references. Children become roots and keep their world
/// transforms.
pub fn detach(world: &mut World, entity: Entity) {
    for child in children(world, entity).to_vec() {
        let _ = set_parent(world, child, None, true);
    }
    let _ = set_parent(world, entity, None, false);
}

/// Recomputes [`GlobalTransform`] for every entity in a hierarchy, parents first.
pub fn propagate_transforms(world: &mut World) {
    let roots: Vec<Entity> = world
        .query_ref_filtered::<Entity, (With<GlobalTransform>, Without<Parent>)>()
        .collect();
    // Entities whose parent was despawned without detaching them count as roots too.
    let orphans: Vec<Entity> = world
        .query_ref_filtered::<(Entity, &Parent), With<GlobalTransform>>()
        .filter(|(_, p)| !world.is_alive(p.0))
        .map(|(e, _)| e)
        .collect();
    let mut stack: Vec<(Entity, Option<Transform>)> = roots
        .into_iter()
        .chain(orphans)
        .rev()
        .map(|e| (e, None))
        .collect();
    while let Some((entity, parent_world)) = stack.pop() {
        let Some(local) = world.get::<Transform>(entity).copied() else {
            continue;
        };
        let global = match parent_world {
            Some(p) => p.mul_transform(&local),
            None => local,
        };
        match world.get_mut::<GlobalTransform>(entity) {
            Some(g) => g.0 = global,
            None => {
                let _ = world.insert(entity, GlobalTransform(global));
            }
        }
        stack.extend(
            children(world, entity)
                .iter()
                .rev()
                .map(|&c| (c, Some(global))),
        );
    }
}

/// [`propagate_transforms`] for a system in a schedule: recomputes [`GlobalTransform`] only
/// under the entities whose [`Transform`], [`Parent`] or [`Children`] changed since the system
/// last ran (the world's [`last_change_tick`](World::last_change_tick), which the schedule
/// sets), those that joined a hierarchy since, and entities whose parent was despawned. What
/// it leaves alone was computed from values that have not changed, so the result is the one
/// `propagate_transforms` gives.
///
/// Run outside a schedule, with nothing moving the world's tick on, every entity counts as
/// changed and this is `propagate_transforms`.
pub fn propagate_changed_transforms(world: &mut World) {
    let in_hierarchy =
        |world: &World, e: Entity| world.has::<GlobalTransform>(e) || world.has::<Parent>(e);
    let mut dirty: HashSet<Entity> = world
        .query_ref_filtered::<Entity, Changed<Transform>>()
        .chain(world.query_ref_filtered::<Entity, Changed<Parent>>())
        .chain(world.query_ref_filtered::<Entity, Changed<Children>>())
        .chain(world.query_ref_filtered::<Entity, Added<GlobalTransform>>())
        .filter(|&e| in_hierarchy(world, e))
        .collect();
    // Entities whose parent was despawned without detaching them count as roots, as in
    // `propagate_transforms`; they are recomputed every time, since nothing marks them.
    dirty.extend(
        world
            .query_ref_filtered::<(Entity, &Parent), With<GlobalTransform>>()
            .filter(|(_, p)| !world.is_alive(p.0))
            .map(|(e, _)| e),
    );
    // The tops of the changed subtrees: a changed entity under another is walked with it.
    // Their parents' global transforms are current (nothing above them changed), and the
    // subtrees are disjoint, so the order they are walked in does not matter.
    let mut stack: Vec<(Entity, Option<Transform>)> = Vec::new();
    for &entity in &dirty {
        let mut above = parent(world, entity);
        let mut covered = false;
        while let Some(p) = above {
            if dirty.contains(&p) {
                covered = true;
                break;
            }
            above = parent(world, p);
        }
        if covered {
            continue;
        }
        let parent_world = parent(world, entity).map(|p| {
            world
                .get::<GlobalTransform>(p)
                .map(|g| g.0)
                .or_else(|| world_transform(world, p))
                .unwrap_or_default()
        });
        stack.push((entity, parent_world));
    }
    while let Some((entity, parent_world)) = stack.pop() {
        let Some(local) = world.get::<Transform>(entity).copied() else {
            continue;
        };
        let global = match parent_world {
            Some(p) => p.mul_transform(&local),
            None => local,
        };
        match world.get_mut::<GlobalTransform>(entity) {
            Some(g) => g.0 = global,
            None => {
                let _ = world.insert(entity, GlobalTransform(global));
            }
        }
        stack.extend(
            children(world, entity)
                .iter()
                .rev()
                .map(|&c| (c, Some(global))),
        );
    }
}

/// Blends an entity's rendered transform between fixed-update steps.
///
/// Add it to entities moved in the fixed-update stage (physics bodies, characters) so
/// they move smoothly when the frame rate differs from the fixed rate. The rendered
/// transform is `previous.lerp(current, alpha)`, which trails the simulation by up to
/// one fixed step, so a camera following such an entity should be interpolated too.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Interpolated {
    /// World transform at the start of the latest fixed step.
    pub previous: Option<Transform>,
}

impl Component for Interpolated {}

/// Records the world transform of every [`Interpolated`] entity; run at the start of each
/// fixed step.
pub fn capture_interpolation(world: &mut (impl WorldView + Hierarchy)) {
    let entities: Vec<Entity> = world
        .query_filtered::<Entity, With<Interpolated>>()
        .collect();
    // Two passes: the walk up the parents reads transforms of entities the query never
    // yielded, so it cannot run while a `&mut Interpolated` is held.
    let captured: Vec<Option<Transform>> = entities
        .iter()
        .map(|&entity| world_transform(world, entity))
        .collect();
    for (&entity, current) in entities.iter().zip(captured) {
        if let Some(i) = world.get_mut::<Interpolated>(entity) {
            i.previous = current;
        }
    }
}

/// The transform to render an entity with: its world transform (from `global` when it is
/// in a hierarchy, otherwise `local`), blended by `alpha` from its previous fixed-step
/// transform when it is [`Interpolated`].
pub fn render_transform(
    local: &Transform,
    global: Option<&GlobalTransform>,
    interpolated: Option<&Interpolated>,
    alpha: f32,
) -> Transform {
    let current = global.map_or(*local, |g| g.0);
    match interpolated.and_then(|i| i.previous) {
        Some(previous) => previous.lerp(&current, alpha),
        None => current,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_core::math::Quat;

    fn approx(a: Transform, b: Transform) -> bool {
        a.translation.abs_diff_eq(b.translation, 1e-4)
            && a.rotation.abs_diff_eq(b.rotation, 1e-4)
            && a.scale.abs_diff_eq(b.scale, 1e-4)
    }

    #[test]
    fn relative_inverts_mul_transform() {
        let parent = Transform {
            translation: Vec3::new(1.0, 2.0, 3.0),
            rotation: Quat::from_rotation_y(0.7),
            scale: Vec3::new(2.0, 1.0, 0.5),
        };
        let child = Transform {
            translation: Vec3::new(-1.0, 0.5, 4.0),
            rotation: Quat::from_rotation_x(-0.3),
            scale: Vec3::splat(1.5),
        };
        let world = parent.mul_transform(&child);
        assert!(approx(parent.relative(&world), child));
        let p = world.translation;
        let expected = parent.matrix().transform_point3(child.translation);
        assert!(p.abs_diff_eq(expected, 1e-4));
    }

    #[test]
    fn parenting_composes_and_propagates() {
        let mut world = World::new();
        let root = world.spawn_bundle(Transform::from_xyz(10.0, 0.0, 0.0));
        let child = world.spawn_bundle(Transform::from_xyz(0.0, 1.0, 0.0));
        let grandchild = world.spawn_bundle(Transform::from_xyz(0.0, 0.0, 1.0));
        let loner = world.spawn_bundle(Transform::from_xyz(5.0, 5.0, 5.0));

        set_parent(&mut world, child, Some(root), false).unwrap();
        set_parent(&mut world, grandchild, Some(child), false).unwrap();
        assert_eq!(children(&world, root), &[child]);
        assert_eq!(parent(&world, grandchild), Some(child));
        assert_eq!(
            world_transform(&world, grandchild).unwrap().translation,
            Vec3::new(10.0, 1.0, 1.0)
        );
        assert_eq!(
            with_descendants(&world, root),
            vec![root, child, grandchild]
        );

        world.get_mut::<Transform>(root).unwrap().translation.x = 20.0;
        propagate_transforms(&mut world);
        assert_eq!(
            world
                .get::<GlobalTransform>(grandchild)
                .unwrap()
                .0
                .translation,
            Vec3::new(20.0, 1.0, 1.0)
        );
        assert!(
            !world.has::<GlobalTransform>(loner),
            "entities outside hierarchies get no hierarchy components"
        );
        assert_eq!(
            world_transform(&world, loner),
            world.get::<Transform>(loner).copied()
        );

        assert_eq!(
            set_parent(&mut world, root, Some(grandchild), false),
            Err(HierarchyError::Cycle)
        );
    }

    #[test]
    fn reparenting_can_keep_the_world_transform() {
        let mut world = World::new();
        let a = world.spawn_bundle(Transform {
            translation: Vec3::new(3.0, 0.0, 0.0),
            rotation: Quat::from_rotation_z(1.0),
            scale: Vec3::splat(2.0),
        });
        let child = world.spawn_bundle(Transform::from_xyz(1.0, 1.0, 1.0));
        let before = world_transform(&world, child).unwrap();
        set_parent(&mut world, child, Some(a), true).unwrap();
        assert!(approx(world_transform(&world, child).unwrap(), before));

        set_parent(&mut world, child, None, true).unwrap();
        assert!(approx(*world.get::<Transform>(child).unwrap(), before));
        assert!(!world.has::<Parent>(child));
        assert!(!world.has::<Children>(a));
        assert!(!world.has::<GlobalTransform>(a) && !world.has::<GlobalTransform>(child));
    }

    #[test]
    fn set_parent_at_places_children_in_order() {
        let mut world = World::new();
        let p = world.spawn_bundle(Transform::IDENTITY);
        let [a, b, c] = [(); 3].map(|_| world.spawn_bundle(Transform::IDENTITY));
        set_parent(&mut world, a, Some(p), false).unwrap();
        set_parent(&mut world, b, Some(p), false).unwrap();
        set_parent_at(&mut world, c, Some(p), 0, false).unwrap();
        assert_eq!(children(&world, p), &[c, a, b]);
        set_parent_at(&mut world, c, Some(p), 99, false).unwrap();
        assert_eq!(
            children(&world, p),
            &[a, b, c],
            "reorders within the parent"
        );
    }

    #[test]
    fn set_world_transform_accounts_for_the_parent() {
        let mut world = World::new();
        let p =
            world.spawn_bundle(Transform::from_xyz(0.0, 10.0, 0.0).with_scale(Vec3::splat(2.0)));
        let c = world.spawn_bundle(Transform::IDENTITY);
        set_parent(&mut world, c, Some(p), false).unwrap();
        set_world_transform(&mut world, c, Transform::from_xyz(4.0, 10.0, 0.0));
        assert_eq!(
            world.get::<Transform>(c).unwrap().translation,
            Vec3::new(2.0, 0.0, 0.0)
        );
        assert!(approx(
            world_transform(&world, c).unwrap(),
            Transform::from_xyz(4.0, 10.0, 0.0)
        ));
    }

    /// The schedule's propagation, run as a schedule runs it (the world's tick moved on after
    /// each run, and the last run's tick as `last_change_tick`), leaves every global transform
    /// where the full walk would -- after a move, a reparenting, a detach, a despawned parent --
    /// and does not touch a subtree nothing changed in.
    #[test]
    fn propagating_only_what_changed_matches_the_full_walk() {
        let mut world = World::new();
        let spawn =
            |world: &mut World, x: f32| world.spawn_bundle(Transform::from_xyz(x, 1.0, 0.0));
        let root = spawn(&mut world, 10.0);
        let child = spawn(&mut world, 1.0);
        let grandchild = spawn(&mut world, 0.5);
        let level = spawn(&mut world, -40.0);
        let piece = spawn(&mut world, 3.0);
        let other = spawn(&mut world, 7.0);
        let mover = spawn(&mut world, 2.0);
        set_parent(&mut world, child, Some(root), false).unwrap();
        set_parent(&mut world, grandchild, Some(child), false).unwrap();
        set_parent(&mut world, piece, Some(level), false).unwrap();
        set_parent(&mut world, mover, Some(other), false).unwrap();
        let mut last_run = 0;
        let mut run = |world: &mut World| {
            world.set_last_change_tick(last_run);
            propagate_changed_transforms(world);
            last_run = world.increment_change_tick();
            let placed: Vec<(Entity, Transform)> = world
                .query_ref::<(Entity, &GlobalTransform)>()
                .map(|(e, g)| (e, g.0))
                .collect();
            for (e, global) in placed {
                assert!(
                    approx(global, world_transform(world, e).unwrap()),
                    "{e:?}: {global:?}"
                );
            }
        };
        run(&mut world);
        let level_tick = |world: &World| {
            world
                .component_ticks::<GlobalTransform>(piece)
                .unwrap()
                .changed
        };
        let untouched = level_tick(&world);

        world.get_mut::<Transform>(root).unwrap().translation.x = 20.0;
        world.get_mut::<Transform>(child).unwrap().rotation = Quat::from_rotation_y(0.5);
        run(&mut world);
        assert_eq!(
            level_tick(&world),
            untouched,
            "nothing under the level changed"
        );
        assert_eq!(
            world
                .get::<GlobalTransform>(grandchild)
                .unwrap()
                .0
                .translation
                .x,
            world_transform(&world, grandchild).unwrap().translation.x
        );

        // Reparented, detached with its own child (not keeping its world transform), and a
        // parent despawned without detaching its child.
        set_parent(&mut world, mover, Some(level), true).unwrap();
        run(&mut world);
        set_parent(&mut world, child, None, false).unwrap();
        run(&mut world);
        assert!(approx(
            world.get::<GlobalTransform>(child).unwrap().0,
            *world.get::<Transform>(child).unwrap()
        ));
        world.despawn(level);
        run(&mut world);
        assert_eq!(
            world.get::<GlobalTransform>(piece).unwrap().0,
            *world.get::<Transform>(piece).unwrap()
        );
    }

    #[test]
    fn detach_turns_children_into_roots() {
        let mut world = World::new();
        let p = world.spawn_bundle(Transform::from_xyz(1.0, 0.0, 0.0));
        let c = world.spawn_bundle(Transform::from_xyz(1.0, 0.0, 0.0));
        set_parent(&mut world, c, Some(p), false).unwrap();
        detach(&mut world, p);
        world.despawn(p);
        assert_eq!(
            world.get::<Transform>(c).unwrap().translation,
            Vec3::new(2.0, 0.0, 0.0)
        );
        assert!(!world.has::<Parent>(c));
    }

    #[test]
    fn interpolation_blends_from_the_previous_fixed_step() {
        let mut world = World::new();
        let e = world.spawn_bundle((Transform::IDENTITY, Interpolated::default()));
        capture_interpolation(&mut world);
        world.get_mut::<Transform>(e).unwrap().translation.x = 1.0;
        let t = render_transform(
            world.get::<Transform>(e).unwrap(),
            None,
            world.get::<Interpolated>(e),
            0.25,
        );
        assert_eq!(t.translation.x, 0.25);
        let plain = render_transform(world.get::<Transform>(e).unwrap(), None, None, 0.25);
        assert_eq!(plain.translation.x, 1.0);
    }
}
