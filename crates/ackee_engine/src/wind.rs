//! Wind zones: the world's one wind, plus the places where it is not the world's one wind.
//!
//! The weather blows a single vector ([`crate::simulation::Wind`]), which is right for a hill
//! and wrong for everywhere a game actually puts a character: a fan throws a draught a metre
//! wide, a vent blows up a shaft, an alley funnels, a barn is calm. A zone is an entity with a
//! [`WindZoneDesc`] section on it, so the draught is placed, turned and moved the way everything
//! else in a scene is placed, turned and moved.
//!
//! **The blend.** [`WindField::at`] starts from the global wind and then, for the point asked
//! about:
//!
//! 1. every **replacing** zone (`additive: false`) that contains the point competes, and the one
//!    whose weight is greatest wins; the global wind is mixed towards that zone's wind by the
//!    winner's weight, so a point deep inside a shelter feels the shelter and a point in its
//!    fringe feels part of it;
//! 2. every **additive** zone (`additive: true`) that contains the point then adds its own wind
//!    scaled by its weight, which is what a fan in a gale does.
//!
//! Strongest-wins rather than a sum for the replacing case because two shelters that overlap are
//! still one shelter, and summing them would blow harder than either. A tie is broken by the
//! zone's entity, and the zones are held in entity order, so the answer does not depend on the
//! order a query happened to walk the world in.
//!
//! A zone's weight is 1 well inside it, falls to 0 across `falloff` metres of its edge and is 0
//! outside, worked out in the zone's own local frame -- so a rotated box is a rotated box and a
//! scaled entity is a scaled zone.
//!
//! **The snapshot.** [`WindField`] is a resource rebuilt once a fixed tick (label
//! [`crate::game::labels::WIND_FIELD`], after the weather and before hair and cloth), holding
//! the global wind and every zone's world-to-local matrix and parameters. Sampling it is
//! arithmetic over a short slice with no world access at all, which is what lets the particle
//! walk -- a parallel system that may not query -- ask what the wind is where each emitter
//! stands.

use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::{Component, Entity, SystemAccess, World, WorldView};
use ackee_scene::Transform;
use ackee_scene::format::{WindZoneDesc, WindZoneShapeDesc};
use ackee_scene::hierarchy::world_transform;
use ackee_scene::weather_map::{WindMotorDesc, WindMotorKindDesc};

use crate::simulation::Wind;

/// A patch of local wind on an entity: the runtime side of [`WindZoneDesc`].
///
/// The fields are the section's, with the vectors as vectors. `wind` is still in the entity's
/// local frame; [`WindField`] is what turns it into the world, because that is where the
/// entity's world rotation is known.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindZone {
    pub shape: WindZoneShapeDesc,
    /// Box half-extents in metres, local. Ignored by a sphere.
    pub size: Vec3,
    /// Sphere radius in metres, local. Ignored by a box.
    pub radius: f32,
    /// Metres a second in the entity's local frame.
    pub wind: Vec3,
    /// Metres of blend at the edge.
    pub falloff: f32,
    /// Adds to the wind already blowing rather than replacing it.
    pub additive: bool,
}

impl Component for WindZone {}

impl Default for WindZone {
    fn default() -> Self {
        Self::from_desc(&WindZoneDesc::default())
    }
}

impl WindZone {
    /// The runtime zone a scene's section asks for.
    pub fn from_desc(desc: &WindZoneDesc) -> Self {
        Self {
            shape: desc.shape,
            size: Vec3::from(desc.size),
            radius: desc.radius,
            wind: Vec3::from(desc.wind),
            falloff: desc.falloff,
            additive: desc.additive,
        }
    }

    /// The section that would produce this zone, for [`crate::game::capture_scene`] and the
    /// editor.
    pub fn to_desc(self) -> WindZoneDesc {
        WindZoneDesc {
            shape: self.shape,
            size: self.size.to_array(),
            radius: self.radius,
            wind: self.wind.to_array(),
            falloff: self.falloff,
            additive: self.additive,
        }
    }

    /// How much of this zone is felt at a point in its own local frame: 1 well inside, fading
    /// to 0 across `falloff` metres of the edge, 0 outside.
    pub fn weight_local(&self, local: Vec3) -> f32 {
        let depth = match self.shape {
            WindZoneShapeDesc::Box => {
                let half = self.size.abs();
                (half.x - local.x.abs())
                    .min(half.y - local.y.abs())
                    .min(half.z - local.z.abs())
            }
            WindZoneShapeDesc::Sphere => self.radius.abs() - local.length(),
        };
        if depth < 0.0 || !depth.is_finite() {
            return 0.0;
        }
        if self.falloff <= 0.0 {
            return 1.0;
        }
        (depth / self.falloff).clamp(0.0, 1.0)
    }
}

/// One zone as the snapshot holds it: where it is, which way it blows and how it blends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindZoneInstance {
    /// The entity the section is on. Also the tie-break when two replacing zones overlap with
    /// the same weight, which is why the zones are kept in this order.
    pub entity: Entity,
    /// World space into the zone's local frame, the entity's whole transform inverted, so the
    /// extents are read in the frame they were written in.
    pub to_local: Mat4,
    /// The zone's parameters, with `wind` still local.
    pub zone: WindZone,
    /// The zone's wind in world space: the local vector turned by the entity's world rotation.
    pub wind: Vec3,
}

impl WindZoneInstance {
    /// How much of this zone is felt at a world point.
    pub fn weight(&self, position: Vec3) -> f32 {
        self.zone
            .weight_local(self.to_local.transform_point3(position))
    }
}

/// A `wind_motor` section on an entity (Phase 53d): a source of wind added round it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindMotor(pub WindMotorDesc);

impl Component for WindMotor {}

/// A motor where it stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindMotorInstance {
    pub center: Vec3,
    pub rotation: ackee_core::math::Quat,
    pub desc: WindMotorDesc,
}

impl WindMotorInstance {
    /// The wind it adds at a world point.
    pub fn at(&self, position: Vec3) -> Vec3 {
        let offset = position - self.center;
        let distance = offset.length();
        let radius = self.desc.radius.max(0.0);
        if distance >= radius {
            return Vec3::ZERO;
        }
        let falloff = self.desc.falloff.max(0.0);
        let weight = if falloff > 0.0 {
            ((radius - distance) / falloff).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let strength = self.desc.strength * weight;
        match self.desc.kind {
            WindMotorKindDesc::Directional => self.rotation * Vec3::NEG_Z * strength,
            WindMotorKindDesc::Omni => offset.normalize_or_zero() * strength,
            WindMotorKindDesc::Vortex { pull } => {
                let axis = self.rotation * Vec3::Y;
                let radial = offset - axis * offset.dot(axis);
                let around = axis.cross(radial).normalize_or_zero();
                around * strength - radial.normalize_or_zero() * pull * weight
            }
        }
    }
}

/// Gusts that travel (Phase 53d): the weather's gust, read at each point as it was when the
/// front now there passed the reference point, so a gust sweeps downwind at the wind's speed
/// instead of flickering everywhere at once.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GustFronts {
    pub seed: u64,
    /// This tick, and seconds a tick.
    pub tick: u64,
    pub step: f32,
    /// Where the gust is the weather's own gust this tick: the camera.
    pub origin: Vec3,
    /// The steady wind there, metres a second.
    pub wind: Vec3,
    /// The weather's gustiness, 0 to 1.
    pub gustiness: f32,
}

impl GustFronts {
    /// The gust's speed at `position` this tick, metres a second along the wind.
    pub fn gust(&self, position: Vec3) -> f32 {
        let speed = self.wind.length();
        if speed < 1e-3 || self.step <= 0.0 {
            return crate::weather::gust_at_time(self.seed, self.tick as f64)
                * self.gustiness
                * speed;
        }
        let along = (position - self.origin).dot(self.wind / speed);
        // Downwind is later: the front reaches it `along / speed` seconds after the origin.
        let delay = f64::from(along / speed / self.step);
        crate::weather::gust_at_time(self.seed, self.tick as f64 - delay) * self.gustiness * speed
    }
}

/// The wind of a weather map that varies (Phase 53): the steady wind at each point from the
/// map's volumes and storms, with its gust as fronts or as the weather's one gust.
#[derive(Debug, Clone, PartialEq)]
pub struct MapWind {
    pub map: crate::weather_map::WeatherMap,
    pub base: crate::weather_map::WeatherSample,
    pub fronts: Option<GustFronts>,
    /// The weather's gust this tick, metres a second, where fronts are off.
    pub gust: f32,
}

impl MapWind {
    pub fn at(&self, position: Vec3) -> Vec3 {
        let steady = self.map.steady_wind(&self.base, position);
        let direction = steady.normalize_or_zero();
        let gust = match &self.fronts {
            Some(fronts) => fronts.gust(position),
            None => self.gust,
        };
        steady + direction * gust
    }
}

/// This tick's wind, everywhere: the global vector and every zone standing in the world.
///
/// A resource rebuilt each fixed tick rather than a query run on demand, because the systems
/// that want it most -- the particle walk, and anything else that runs in parallel -- cannot
/// compose a world transform while the schedule is running. An empty field is still air, which
/// is what a world with no weather and no zones has always had.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WindField {
    global: Vec3,
    zones: Vec<WindZoneInstance>,
    /// Motors round their entities (Phase 53d); empty in a scene without them.
    motors: Vec<WindMotorInstance>,
    /// The map's wind where the weather varies over the world (Phase 53); `None` where it is
    /// one wind everywhere, which is the wind every scene before it had.
    map: Option<MapWind>,
}

impl WindField {
    /// A field with no zones at all: the one global wind, everywhere.
    pub fn global_only(wind: Vec3) -> Self {
        Self {
            global: wind,
            zones: Vec::new(),
            motors: Vec::new(),
            map: None,
        }
    }

    /// Reads the world and builds the field: the [`Wind`] resource, and every entity carrying a
    /// [`WindZone`], in entity order.
    pub fn from_world(world: &World) -> Self {
        let mut zones: Vec<(Entity, WindZone)> = world
            .query_ref::<(Entity, &WindZone)>()
            .map(|(entity, zone)| (entity, *zone))
            .collect();
        // Entity order, so the tie-break between two equally strong shelters is the same on
        // every machine and every thread count rather than whatever the archetype walk found.
        zones.sort_unstable_by_key(|(entity, _)| entity.to_bits());
        let zones = zones
            .into_iter()
            .filter_map(|(entity, zone)| {
                let placed = world_transform(world, entity)?;
                let matrix = Mat4::from_scale_rotation_translation(
                    placed.scale,
                    placed.rotation,
                    placed.translation,
                );
                let to_local = matrix.inverse();
                if !to_local.is_finite() {
                    // A zone scaled to nothing on some axis has no inside; skip it rather than
                    // hand every sample a NaN.
                    return None;
                }
                Some(WindZoneInstance {
                    entity,
                    to_local,
                    zone,
                    wind: placed.rotation * zone.wind,
                })
            })
            .collect();
        let mut motors: Vec<(Entity, WindMotorDesc)> = world
            .query_ref::<(Entity, &WindMotor)>()
            .map(|(entity, motor)| (entity, motor.0))
            .collect();
        motors.sort_unstable_by_key(|(entity, _)| entity.to_bits());
        let motors = motors
            .into_iter()
            .filter_map(|(entity, desc)| {
                let placed = world_transform(world, entity)?;
                Some(WindMotorInstance {
                    center: placed.translation,
                    rotation: placed.rotation,
                    desc,
                })
            })
            .collect();
        Self {
            global: crate::simulation::wind(world),
            zones,
            motors,
            map: map_wind(world),
        }
    }

    /// The wind before zones and motors at a point: the map's, or the one global wind.
    fn base(&self, position: Vec3) -> Vec3 {
        match &self.map {
            Some(map) => map.at(position),
            None => self.global,
        }
    }

    /// The wind at a world point, in metres a second. See the module docs for the blend.
    pub fn at(&self, position: Vec3) -> Vec3 {
        self.at_over(position, self.base(position))
    }

    /// The wind before zones and motors at a point: the weather map's where it varies, the one
    /// global wind otherwise. What the wind volume (Phase 53d) samples once a column.
    pub fn base_at(&self, position: Vec3) -> Vec3 {
        self.base(position)
    }

    /// Whether any zone or motor stands in the field: without them [`WindField::at`] is
    /// [`WindField::base_at`].
    pub fn has_local(&self) -> bool {
        !self.zones.is_empty() || !self.motors.is_empty()
    }

    /// World-space boxes outside which no zone or motor changes the wind, one for each: what
    /// lets the wind volume (Phase 53d) add them only where they reach.
    pub fn local_bounds(&self) -> Vec<(Vec3, Vec3)> {
        let mut bounds = Vec::with_capacity(self.zones.len() + self.motors.len());
        for instance in &self.zones {
            let half = match instance.zone.shape {
                WindZoneShapeDesc::Box => instance.zone.size.abs(),
                WindZoneShapeDesc::Sphere => Vec3::splat(instance.zone.radius.abs()),
            };
            let to_world = instance.to_local.inverse();
            let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
            for corner in 0..8u32 {
                let sign = |bit: u32| if corner & bit == 0 { -1.0 } else { 1.0 };
                let local = half * Vec3::new(sign(1), sign(2), sign(4));
                let world = to_world.transform_point3(local);
                lo = lo.min(world);
                hi = hi.max(world);
            }
            bounds.push((lo, hi));
        }
        for motor in &self.motors {
            let reach = Vec3::splat(motor.desc.radius.max(0.0));
            bounds.push((motor.center - reach, motor.center + reach));
        }
        bounds
    }

    /// [`WindField::at`] over a base wind already worked out for the point.
    pub fn at_over(&self, position: Vec3, global: Vec3) -> Vec3 {
        let motors: Vec3 = self.motors.iter().map(|m| m.at(position)).sum();
        if self.zones.is_empty() {
            return global + motors;
        }
        let mut replacement: Option<(f32, Vec3)> = None;
        let mut added = Vec3::ZERO;
        for instance in &self.zones {
            let weight = instance.weight(position);
            if weight <= 0.0 {
                continue;
            }
            if instance.zone.additive {
                added += instance.wind * weight;
            } else if replacement.is_none_or(|(best, _)| weight > best) {
                replacement = Some((weight, instance.wind));
            }
        }
        let base = match replacement {
            Some((weight, wind)) => global.lerp(wind, weight),
            None => global,
        };
        base + added + motors
    }

    /// Whether the field is one wind everywhere: no zones, no motors and a weather map that does
    /// not vary. What lets the wind volume (Phase 53d) fill its lattice without sampling it.
    pub fn is_uniform(&self) -> bool {
        self.zones.is_empty() && self.motors.is_empty() && self.map.is_none()
    }

    /// The wind away from every zone.
    pub fn global(&self) -> Vec3 {
        self.global
    }

    /// The zones in the field, in entity order.
    pub fn zones(&self) -> &[WindZoneInstance] {
        &self.zones
    }
}

/// The map's wind, where the weather varies over the world.
fn map_wind(world: &World) -> Option<MapWind> {
    let weather = world.resource::<crate::weather::Weather>()?;
    let map = world.resource::<crate::weather_map::WeatherMap>()?;
    if !map.varies() {
        return None;
    }
    let base = weather.base_sample();
    let fronts = map.climate.filter(|c| c.gust_fronts).and_then(|_| {
        let fixed = world.resource::<ackee_core::FixedTime>()?;
        let origin = world
            .query_ref::<(&Transform, &ackee_render::Camera)>()
            .find(|(_, camera)| camera.active)
            .map_or(Vec3::ZERO, |(t, _)| t.translation);
        Some(GustFronts {
            seed: weather.seed(),
            tick: fixed.tick(),
            step: fixed.step_secs(),
            origin,
            wind: map.steady_wind(&base, origin),
            gustiness: weather.wind_gustiness(),
        })
    });
    Some(MapWind {
        map: map.clone(),
        base,
        fronts,
        gust: weather.gust(),
    })
}

/// The wind at a world point: the global wind blended with the zones around it.
///
/// This tick's snapshot where the schedule has made one, and a field read out of the world
/// where it has not -- so gameplay and a test that steps a simulation by hand both get the same
/// answer. Building a field walks every zone in the world, so a caller asking about many points
/// at once should hold a [`WindField`] instead of calling this in a loop.
pub fn wind_at(world: &World, position: Vec3) -> Vec3 {
    match world.resource::<WindField>() {
        Some(field) => field.at(position),
        None => WindField::from_world(world).at(position),
    }
}

/// The field to sample from an exclusive system: this tick's snapshot, or one built now.
///
/// Hair and cloth take this rather than the resource directly, so that a test which calls
/// [`crate::hair::update_hair`] without running the schedule still feels the zones it spawned.
pub fn field(world: &World) -> WindField {
    match world.resource::<WindField>() {
        Some(field) => field.clone(),
        None => WindField::from_world(world),
    }
}

/// The field to sample from a **parallel** system, which cannot compose a world transform:
/// this tick's snapshot, or the bare global wind where no tick has made one.
///
/// The fallback is the global wind rather than nothing, because the particle walk ran on the
/// [`Wind`] resource before there were zones and a world that never runs the fixed stage must
/// go on getting exactly what it got then.
pub fn field_snapshot(view: &impl WorldView) -> WindField {
    match view.resource::<WindField>() {
        Some(field) => field.clone(),
        None => WindField::global_only(view.resource::<Wind>().map_or(Vec3::ZERO, |wind| wind.0)),
    }
}

/// What the fixed-step wind-field system touches.
pub fn wind_field_access() -> SystemAccess {
    SystemAccess::new()
        .reads::<Transform>()
        .reads::<ackee_scene::Parent>()
        .reads::<WindZone>()
        .reads::<WindMotor>()
        .resource::<Wind>()
        .resource_mut::<WindField>()
}

/// Rebuilds the [`WindField`] snapshot from the world, once a fixed tick.
///
/// Exclusive rather than parallel only because the resource has to exist before it can be
/// written and a view cannot insert one; the work itself is a query over the zones, of which a
/// level has a handful.
pub fn update_wind_field(world: &mut World) {
    let field = WindField::from_world(world);
    match world.resource_mut::<WindField>() {
        Some(current) => *current = field,
        None => {
            world.insert_resource(field);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone(shape: WindZoneShapeDesc, wind: Vec3, falloff: f32, additive: bool) -> WindZone {
        WindZone {
            shape,
            size: Vec3::splat(4.0),
            radius: 4.0,
            wind,
            falloff,
            additive,
        }
    }

    /// The weight is the whole of the blend: one well inside, nothing outside, and a ramp
    /// exactly `falloff` metres wide between them.
    #[test]
    fn a_zones_weight_ramps_over_its_falloff_and_stops_at_its_face() {
        let box_zone = zone(WindZoneShapeDesc::Box, Vec3::X, 2.0, false);
        assert_eq!(box_zone.weight_local(Vec3::ZERO), 1.0);
        assert_eq!(box_zone.weight_local(Vec3::new(3.0, 0.0, 0.0)), 0.5);
        assert_eq!(box_zone.weight_local(Vec3::new(4.0, 0.0, 0.0)), 0.0);
        assert_eq!(box_zone.weight_local(Vec3::new(4.5, 0.0, 0.0)), 0.0);

        let sphere = zone(WindZoneShapeDesc::Sphere, Vec3::X, 0.0, false);
        assert_eq!(
            sphere.weight_local(Vec3::new(0.0, 3.9, 0.0)),
            1.0,
            "hard edge"
        );
        assert_eq!(sphere.weight_local(Vec3::new(0.0, 4.1, 0.0)), 0.0);
    }

    /// A gust front reaches a flag 100 m downwind as many ticks later as the wind takes to blow
    /// 100 m, and a vortex turns the air round its axis.
    #[test]
    fn a_gust_front_travels_and_a_vortex_turns() {
        let fronts = GustFronts {
            seed: 11,
            tick: 2_000,
            step: 1.0 / 60.0,
            origin: Vec3::ZERO,
            wind: Vec3::new(10.0, 0.0, 0.0),
            gustiness: 0.5,
        };
        // 100 m at 10 m/s is ten seconds: six hundred ticks.
        let later = GustFronts {
            tick: 2_600,
            ..fronts
        };
        // Within rounding: 100 m / 10 m/s / (1/60 s) is 599.99994 ticks in f32, not 600.
        let (downwind, here) = (
            later.gust(Vec3::new(100.0, 0.0, 0.0)),
            fronts.gust(Vec3::ZERO),
        );
        assert!(
            (downwind - here).abs() <= 1e-4 * here.abs(),
            "{downwind} {here}"
        );
        assert_ne!(
            fronts.gust(Vec3::new(100.0, 0.0, 0.0)),
            fronts.gust(Vec3::ZERO)
        );
        // Across the wind, the same front at the same moment.
        assert_eq!(
            fronts.gust(Vec3::new(0.0, 0.0, 70.0)),
            fronts.gust(Vec3::ZERO)
        );

        let vortex = WindMotorInstance {
            center: Vec3::ZERO,
            rotation: ackee_core::math::Quat::IDENTITY,
            desc: WindMotorDesc {
                kind: WindMotorKindDesc::Vortex { pull: 0.0 },
                strength: 4.0,
                radius: 20.0,
                falloff: 0.0,
            },
        };
        // Round +Y: east of the axis the air goes north-ish (−Z), north of it west.
        let east = vortex.at(Vec3::new(5.0, 0.0, 0.0));
        let north = vortex.at(Vec3::new(0.0, 0.0, -5.0));
        assert!((east - Vec3::new(0.0, 0.0, -4.0)).length() < 1e-5, "{east}");
        assert!(
            (north - Vec3::new(-4.0, 0.0, 0.0)).length() < 1e-5,
            "{north}"
        );
        assert_eq!(vortex.at(Vec3::new(25.0, 0.0, 0.0)), Vec3::ZERO);
    }

    /// Replacing zones compete and additive ones pile up, on top of the global wind.
    #[test]
    fn the_strongest_shelter_wins_and_the_fans_add() {
        let field = WindField {
            global: Vec3::new(10.0, 0.0, 0.0),
            zones: vec![
                WindZoneInstance {
                    entity: Entity::from_bits(1),
                    to_local: Mat4::IDENTITY,
                    zone: zone(WindZoneShapeDesc::Box, Vec3::ZERO, 0.0, false),
                    wind: Vec3::ZERO,
                },
                WindZoneInstance {
                    entity: Entity::from_bits(2),
                    to_local: Mat4::IDENTITY,
                    zone: zone(WindZoneShapeDesc::Box, Vec3::ZERO, 0.0, true),
                    wind: Vec3::new(0.0, 0.0, -3.0),
                },
            ],
            motors: Vec::new(),
            map: None,
        };
        // Inside both: the shelter replaces the gale, the fan adds its own draught.
        assert_eq!(field.at(Vec3::ZERO), Vec3::new(0.0, 0.0, -3.0));
        // Outside both: the gale, untouched.
        assert_eq!(
            field.at(Vec3::new(100.0, 0.0, 0.0)),
            Vec3::new(10.0, 0.0, 0.0)
        );
    }
}
