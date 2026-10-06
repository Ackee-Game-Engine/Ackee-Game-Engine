//! The switch that takes an entity, and everything under it, out of every view
//! ([ADR 0062](../../../docs/adr/0062-a-visibility-switch.md)).
//!
//! A level built as a few thousand pieces costs the renderer for every piece, every frame,
//! whether or not the camera can see it: the GPU's occlusion culling hides what the rock hides,
//! but the draw lists, the shadow views' caster lists and the object buffer are built on the
//! CPU from everything first. A game that knows which parts of a level cannot be seen from
//! where the player stands -- the other floors of a mine -- turns them off here, and they cost
//! nothing but the walk over this component.
//!
//! What is hidden is what an editor's hidden entities leave out ([`Renderer::set_hidden`]):
//! meshes, skinned and virtual meshes, sprites, hair, cloth, particles, local lights, and
//! terrains with their foliage. Physics, navigation, audio and gameplay see the entity as
//! before; only the pictures lose it.
//!
//! [`Renderer::set_hidden`]: crate::Renderer::set_hidden

use std::collections::HashSet;

use ackee_ecs::{Component, Entity, World};

/// Whether an entity and its descendants are drawn. An entity without one is visible; so is
/// one whose component says `visible`, unless an ancestor's says otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Visibility {
    pub visible: bool,
}

impl Default for Visibility {
    fn default() -> Self {
        Self { visible: true }
    }
}

impl Component for Visibility {}

/// Every entity switched off: each one whose [`Visibility`] is not `visible`, and everything
/// under it.
pub fn switched_off(world: &World) -> HashSet<Entity> {
    let mut hidden = HashSet::new();
    for (entity, visibility) in world.query_ref::<(Entity, &Visibility)>() {
        if !visibility.visible && !hidden.contains(&entity) {
            hidden.extend(ackee_scene::hierarchy::with_descendants(world, entity));
        }
    }
    hidden
}
