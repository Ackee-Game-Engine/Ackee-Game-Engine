//! The appearance override: a tint and a dithered opacity on an entity and everything under it
//! ([ADR 0070](../../../docs/adr/0070-an-appearance-override.md)).
//!
//! A game that wants a model drawn differently for a while -- a ghost made of a creature's own
//! materials, a copy of the player in fog, a piece of a level dissolving out -- would otherwise
//! need a second set of materials and prefabs for each look. This is the same model with its
//! own materials, multiplied by a colour and drawn at a share of its pixels.
//!
//! The opacity is an ordered dither in the opaque passes, not blending: the surface keeps that
//! share of a 4x4 pattern's cells and discards the rest, so it needs no sorting, writes depth,
//! casts a shadow of the cells it keeps and is outlined where it stands. Under a temporal filter
//! (TAA or an upscaler) the pattern moves each frame, and the filter resolves it into a
//! see-through surface; without one it holds still, a screen door.
//!
//! What it applies to: meshes, skinned meshes and virtual meshes of the entity and its
//! descendants. Not lights, particles, sprites, hair strands or terrain, and nothing outside
//! the pictures: physics, navigation, audio and gameplay see the entity as before.

use std::collections::HashMap;

use ackee_ecs::{Component, Entity, World};

/// How an entity and its descendants are drawn: their own materials, tinted, at an opacity.
///
/// The nearest one wins: an entity's own, else its parent's, and so on up. A descendant that
/// wants to be drawn plain under a tinted parent carries a default one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Appearance {
    /// rgb multiplies the material's base colour (white leaves it), and the fourth component
    /// is how much of that is then replaced by the tint colour itself: 0 a plain multiply, 1
    /// the surface flat in the tint's colour, lit as before. The base colour only: emissive
    /// light is the material's own.
    pub tint: [f32; 4],
    /// The share of the surface's pixels drawn, by an ordered dither: 1 whole, 0 nothing at
    /// all (left out of every view and shadow).
    pub opacity: f32,
    /// Which cells of the dither a fraction keeps first, 0 to 15. Two entities at the same
    /// opacity with different values interleave rather than keep the same pixels; pieces of
    /// one model keep the same value, so that a shirt's gaps do not show the body under it.
    pub dither: u32,
}

impl Default for Appearance {
    fn default() -> Self {
        Self::PLAIN
    }
}

impl Component for Appearance {}

impl Appearance {
    /// The appearance an entity has without one: its materials as they are, whole.
    pub const PLAIN: Self = Self {
        tint: [1.0, 1.0, 1.0, 0.0],
        opacity: 1.0,
        dither: 0,
    };

    /// Whether this draws anything differently from no override at all.
    pub fn is_plain(&self) -> bool {
        let opacity = self.opacity_clamped();
        opacity >= 1.0 && self.tint_clamped() == Self::PLAIN.tint
    }

    /// The opacity, with anything that is not a number taken as whole.
    pub fn opacity_clamped(&self) -> f32 {
        match self.opacity.is_nan() {
            true => 1.0,
            false => self.opacity.clamp(0.0, 1.0),
        }
    }

    /// The tint: a colour at or above zero (a multiply may brighten) and a share from 0 to 1.
    pub fn tint_clamped(&self) -> [f32; 4] {
        let [r, g, b, a] = self.tint.map(|v| if v.is_nan() { 0.0 } else { v });
        [r.max(0.0), g.max(0.0), b.max(0.0), a.clamp(0.0, 1.0)]
    }

    /// Whether nothing of the surface is drawn.
    pub fn is_invisible(&self) -> bool {
        self.opacity_clamped() <= 0.0
    }
}

/// Every entity drawn with an override, and the override: the nearest [`Appearance`] at or
/// above it in the hierarchy, where that is not [plain](Appearance::is_plain).
pub fn resolved(world: &World) -> HashMap<Entity, Appearance> {
    let mut found: Vec<(usize, Entity, Appearance)> = world
        .query_ref::<(Entity, &Appearance)>()
        .map(|(entity, appearance)| (depth(world, entity), entity, *appearance))
        .collect();
    let mut out = HashMap::new();
    if found.iter().all(|(_, _, a)| a.is_plain()) {
        return out;
    }
    // Shallowest first, so a deeper override is written over the subtree its ancestor's
    // reached; ties by entity so the result does not depend on the query's order.
    found.sort_by_key(|(depth, entity, _)| (*depth, entity.to_bits()));
    for (_, entity, appearance) in found {
        let plain = appearance.is_plain();
        for e in ackee_scene::hierarchy::with_descendants(world, entity) {
            match plain {
                true => {
                    out.remove(&e);
                }
                false => {
                    out.insert(e, appearance);
                }
            }
        }
    }
    out
}

/// How many parents an entity has above it.
pub(crate) fn depth(world: &World, entity: Entity) -> usize {
    let mut depth = 0;
    let mut at = entity;
    while let Some(parent) = world.get::<ackee_scene::hierarchy::Parent>(at) {
        depth += 1;
        at = parent.0;
        // A cycle is not a hierarchy; stop rather than spin.
        if depth > 4096 {
            break;
        }
    }
    depth
}

/// The override as the object buffer carries it (`common/object.wgsl`), with zero meaning
/// none: `1 - tint.rgb`, the tint's share, `1 - opacity` and the dither's offset.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct ObjectAppearance {
    pub untint: [f32; 3],
    pub wash: f32,
    pub transparency: f32,
    pub dither: f32,
}

impl ObjectAppearance {
    pub fn new(appearance: &Appearance) -> Self {
        let [r, g, b, a] = appearance.tint_clamped();
        Self {
            untint: [1.0 - r, 1.0 - g, 1.0 - b],
            wash: a,
            transparency: 1.0 - appearance.opacity_clamped(),
            dither: (appearance.dither % 16) as f32,
        }
    }

    /// Whether some of the surface's pixels are discarded, which the shadow views need a
    /// fragment stage for.
    pub fn dithered(&self) -> bool {
        self.transparency > 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_scene::hierarchy::set_parent;

    #[test]
    fn the_nearest_override_wins_and_a_plain_one_resets() {
        let mut world = World::new();
        let root = world.spawn_bundle((Appearance {
            tint: [0.5, 0.5, 0.5, 0.0],
            opacity: 0.5,
            dither: 0,
        },));
        let child = world.spawn_bundle(());
        let grandchild = world.spawn_bundle(());
        let plain = world.spawn_bundle((Appearance::PLAIN,));
        let under_plain = world.spawn_bundle(());
        set_parent(&mut world, child, Some(root), false).unwrap();
        set_parent(&mut world, grandchild, Some(child), false).unwrap();
        set_parent(&mut world, plain, Some(root), false).unwrap();
        set_parent(&mut world, under_plain, Some(plain), false).unwrap();
        let ghost = Appearance {
            tint: [0.8, 0.9, 1.0, 0.3],
            opacity: 0.65,
            dither: 3,
        };
        let _ = world.insert(child, ghost);
        let map = resolved(&world);
        assert_eq!(map.get(&root).map(|a| a.opacity), Some(0.5));
        assert_eq!(map.get(&child), Some(&ghost));
        assert_eq!(map.get(&grandchild), Some(&ghost));
        assert!(!map.contains_key(&plain));
        assert!(!map.contains_key(&under_plain));
    }

    #[test]
    fn a_world_of_plain_appearances_resolves_to_nothing() {
        let mut world = World::new();
        world.spawn_bundle((Appearance::PLAIN,));
        world.spawn_bundle(());
        assert!(resolved(&world).is_empty());
    }

    #[test]
    fn the_object_encoding_is_zero_for_plain() {
        assert_eq!(
            ObjectAppearance::new(&Appearance::PLAIN),
            ObjectAppearance::default()
        );
        let odd = Appearance {
            tint: [f32::NAN, -1.0, 2.0, 5.0],
            opacity: f32::NAN,
            dither: 17,
        };
        let encoded = ObjectAppearance::new(&odd);
        assert_eq!(encoded.untint, [1.0, 1.0, -1.0]);
        assert_eq!(encoded.wash, 1.0);
        assert_eq!(encoded.transparency, 0.0);
        assert_eq!(encoded.dither, 1.0);
    }
}
