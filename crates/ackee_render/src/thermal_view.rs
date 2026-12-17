//! What a thermal imager sees ([ADR 0159](../../../docs/adr/0159-a-thermal-view.md)): the frame
//! drawn by how warm things are rather than by the light on them.
//!
//! [`ThermalView`], a world resource, turns it on. Every surface is shaded by an apparent
//! temperature (`shaders/common/thermal.wesl`): what the sun has warmed and the sky cooled, by its
//! material and the way it faces, and the [`Heat`] of the entity it belongs to. Particles glow by
//! how hot they are and hide little; fog and haze let most of it through; the sky is cold. The
//! composite makes a picture of it: white hot or black hot, at a gain, with a sensor's noise and
//! its pixels.
//!
//! To the passes it is a debug view ([`DebugView::Thermal`](crate::DebugView::Thermal)), which is
//! what keeps everything that only light needs out of the frame: no exposure, bloom, reflections,
//! outlines or deferred lighting. The Full tier only.

use std::collections::HashMap;

use ackee_ecs::{Component, Entity, World};

/// What an entity and everything under it gives off, for a [`ThermalView`] to see: nothing in any
/// other picture. The nearest one wins, as an [`Appearance`](crate::Appearance) does, so a cold
/// barrel on a warm tank carries one of its own.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Heat {
    /// Kelvin warmer than its surroundings (below zero: colder): 8 for a hull that has been
    /// driven, 60 an engine deck, 150 a barrel after a few rounds, 300 an exhaust, 900 a fire.
    pub kelvin: f32,
}

impl Component for Heat {}

impl Heat {
    /// As hot as a draw can say, and as cold.
    pub const LIMIT: f32 = 1000.0;

    /// The kelvin, held to what a draw can say; 0 for what is not a number.
    pub fn held(&self) -> f32 {
        match self.kelvin.is_nan() {
            true => 0.0,
            false => self.kelvin.clamp(-Self::LIMIT, Self::LIMIT),
        }
    }
}

/// A thermal imager's picture in place of the frame. A world resource, drawn on the Full tier while
/// it is there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThermalView {
    /// Hot things are white; otherwise black on white.
    pub white_hot: bool,
    /// How much of the picture a degree takes: 1 shows ground by day with contrast to spare, 2
    /// finds a warm engine sooner and blinds sooner.
    pub gain: f32,
    /// The sensor's noise, 0 for none to 1 for an old one.
    pub noise: f32,
    /// The sensor's pixels along each side, as a share of the window's: 0.5 for half as many, 1
    /// for one each.
    pub resolution: f32,
}

impl Default for ThermalView {
    fn default() -> Self {
        Self {
            white_hot: true,
            gain: 1.0,
            noise: 0.25,
            resolution: 1.0,
        }
    }
}

impl ThermalView {
    /// Whether it is a view at all: numbers, a gain and a resolution above zero, and a noise that is
    /// not below it.
    pub fn is_valid(&self) -> bool {
        [self.gain, self.noise, self.resolution]
            .iter()
            .all(|v| v.is_finite())
            && self.gain > 0.0
            && self.noise >= 0.0
            && self.resolution > 0.0
    }

    /// What the composite reads: the polarity (1 or -1), the gain, the noise and the resolution.
    pub(crate) fn params(&self) -> [f32; 4] {
        [
            if self.white_hot { 1.0 } else { -1.0 },
            self.gain.clamp(0.01, 100.0),
            self.noise.clamp(0.0, 4.0),
            self.resolution.clamp(0.02, 1.0),
        ]
    }
}

/// Every entity with heat of its own or its parents', and how much: the nearest [`Heat`] at or
/// above it.
pub(crate) fn resolved(world: &World) -> HashMap<Entity, f32> {
    let mut found: Vec<(usize, Entity, f32)> = world
        .query_ref::<(Entity, &Heat)>()
        .map(|(entity, heat)| (crate::appearance::depth(world, entity), entity, heat.held()))
        .collect();
    // Shallowest first, so a nearer one is written over what its parents' reached; ties by entity,
    // so the result does not depend on the query's order.
    found.sort_by_key(|(depth, entity, _)| (*depth, entity.to_bits()));
    let mut out = HashMap::new();
    for (_, entity, kelvin) in found {
        for e in ackee_scene::hierarchy::with_descendants(world, entity) {
            match kelvin == 0.0 {
                true => out.remove(&e),
                false => out.insert(e, kelvin),
            };
        }
    }
    out
}

/// The appearance overrides of a thermal frame: each entity's opacity and dither as they are, and
/// its heat where its tint would be, which nothing in this frame is coloured by
/// (`thermal_heat` in `common/forward_shading.wesl` reads it back).
pub(crate) fn appearances(
    looks: &HashMap<Entity, crate::Appearance>,
    heats: &HashMap<Entity, f32>,
) -> HashMap<Entity, crate::Appearance> {
    let mut out: HashMap<Entity, crate::Appearance> = looks
        .iter()
        .map(|(entity, look)| {
            let plain = crate::Appearance {
                tint: crate::Appearance::PLAIN.tint,
                ..*look
            };
            (*entity, plain)
        })
        .collect();
    for (entity, kelvin) in heats {
        // A share from 0 to 1, with nothing in the middle: 0 would be no override at all.
        let share = 0.5 + 0.5 * kelvin / Heat::LIMIT;
        out.entry(*entity).or_default().tint = [1.0, 1.0, 1.0, share.max(1e-3)];
    }
    out
}

/// What a particle of this colour is in a thermal frame (`thermal_particle` in
/// `common/particle_look.wesl`): whether it adds its light (x) or lies over what is behind it, how
/// many kelvin it is over the air (y), how much of what is behind it the imager loses to it (z),
/// and its alpha. `kelvin` is what its emitter says it is; without, it is told from the colour, as
/// the only thing that shines by itself in the picture is hot.
pub(crate) fn particle(
    color: [f32; 4],
    additive: bool,
    blocks: bool,
    kelvin: Option<f32>,
) -> [f32; 4] {
    let [r, g, b, a] = color;
    let light = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let told = kelvin.unwrap_or(match additive {
        true => (light * 220.0).min(900.0),
        // Smoke is a little warmer than the air it came out of; a flame drawn over the scene is
        // brighter than any lit surface.
        false => 3.0 + ((light - 1.0).max(0.0) * 260.0).min(900.0),
    });
    // Hot gas hides what is behind it in its own glow. Smoke hides a little a particle, as a plume is
    // dozens of them deep.
    let hides = match blocks {
        true => 1.0,
        false => (0.02 + told.abs() / 400.0).min(1.0),
    };
    [f32::from(u8::from(additive)), told, hides, a]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Appearance;

    #[test]
    fn the_nearest_heat_wins_and_rides_where_the_tint_would() {
        let mut world = World::new();
        let tank = world.spawn();
        let barrel = world.spawn();
        let sight = world.spawn();
        for (child, parent) in [(barrel, tank), (sight, barrel)] {
            ackee_scene::hierarchy::set_parent(&mut world, child, Some(parent), false).unwrap();
        }
        let _ = world.insert(tank, Heat { kelvin: 40.0 });
        let _ = world.insert(barrel, Heat { kelvin: 1e9 });
        let _ = world.insert(sight, Heat { kelvin: f32::NAN });
        let heats = resolved(&world);
        assert_eq!(heats.get(&tank), Some(&40.0));
        assert_eq!(heats.get(&barrel), Some(&Heat::LIMIT), "held");
        assert_eq!(heats.get(&sight), None, "cold under a hot parent");

        let ghost = world.spawn();
        let looks = HashMap::from([
            (
                tank,
                Appearance {
                    tint: [0.2, 0.4, 0.6, 0.5],
                    opacity: 0.5,
                    dither: 3,
                },
            ),
            (
                ghost,
                Appearance {
                    tint: [0.0, 0.0, 0.0, 1.0],
                    opacity: 0.25,
                    dither: 0,
                },
            ),
        ]);
        let both = appearances(&looks, &heats);
        assert_eq!(both[&tank].tint, [1.0, 1.0, 1.0, 0.52]);
        assert_eq!((both[&tank].opacity, both[&tank].dither), (0.5, 3));
        assert_eq!(both[&barrel].tint[3], 1.0);
        assert_eq!(both[&ghost].tint, Appearance::PLAIN.tint, "no colour in it");
        assert_eq!(both[&ghost].opacity, 0.25);
    }

    #[test]
    fn particles_are_as_hot_as_they_shine_unless_they_say() {
        let fire = particle([3.0, 1.5, 0.4, 0.8], true, false, None);
        assert_eq!(fire[0], 1.0);
        assert!(fire[1] > 300.0 && fire[3] == 0.8, "{fire:?}");
        let smoke = particle([0.3, 0.3, 0.3, 0.9], false, false, None);
        assert!(
            smoke[1] < 5.0 && smoke[2] < 0.15,
            "it hides little: {smoke:?}"
        );
        let screen = particle([0.3, 0.3, 0.3, 0.9], false, true, None);
        assert_eq!(screen[2], 1.0, "but one made to does");
        let flare = particle([0.3, 0.3, 0.3, 1.0], false, false, Some(800.0));
        assert_eq!((flare[1], flare[2]), (800.0, 1.0));
    }

    #[test]
    fn a_view_is_numbers_above_zero() {
        let view = ThermalView::default();
        assert!(view.is_valid() && view.params()[0] == 1.0);
        for bad in [
            ThermalView { gain: 0.0, ..view },
            ThermalView {
                gain: f32::NAN,
                ..view
            },
            ThermalView {
                noise: -0.1,
                ..view
            },
            ThermalView {
                resolution: 0.0,
                ..view
            },
        ] {
            assert!(!bad.is_valid(), "{bad:?}");
        }
    }
}
