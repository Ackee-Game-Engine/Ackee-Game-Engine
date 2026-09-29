//! Reverb zones: what the world sounds like where the listener stands.
//!
//! A zone is an entity with a [`ReverbZoneDesc`] section on it: a box or a sphere, a preset
//! (or numbers of its own), a blend distance and a priority. Once a fixed tick
//! ([`update_reverb_zones`], after the ambience) the zones around the listener -- the active
//! camera -- are blended into one [`ReverbSettings`], and the `sfx` and `ambience` buses are
//! eased towards it. The music is never reverberated by a zone; it is not in the room.
//!
//! **The blend.** A zone's weight is 1 `blend` metres in from its face, falls to 0 at the
//! face and is 0 outside. The shape is the zone's own frame (so a turned, scaled box is a
//! turned, scaled box, and a unit box scaled to a room is the room), but the blend is metres in
//! the world whatever the scale, so a room-sized box with a 1.5 m blend fades over 1.5 m. The
//! zones are then taken highest priority first: a
//! priority's zones share the part of the blend their summed weight claims (at most all of
//! what is left), in proportion to their weights, and the lower priorities share whatever is
//! left after. The mix is the claimed parts' mixes added up, so a listener half out of every
//! zone hears half the reverb; the feedback, damping and pre-delay are the claimed parts'
//! average, so the character of the space holds while it fades. A station inside a mine-wide
//! tunnel zone is therefore the station in its middle, both at its doors, and the tunnel past
//! them. The walk is in (priority, entity) order, so the sum is the same on every machine.
//!
//! **Gameplay first.** A bus that gameplay has set with `sound_set_reverb` (ABI 1.19,
//! [`crate::audio::set_bus_reverb`]) is left alone by the zones until it is handed back with
//! `sound_clear_reverb`, which eases it to whatever the zones give it by then.
//!
//! **What reaches the report.** A zone change is posted only when the blend has moved by
//! [`ZONE_STEP`] on some parameter (or turned on or off), and eased over [`ZONE_EASE`], so a walk
//! across a doorway writes a handful of `bus sfx reverb ...` lines rather than one a tick.

use ackee_audio::{Audio, Bus, ReverbPreset, ReverbSettings};
use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::{Component, Entity, World};
use ackee_render::Camera;
use ackee_scene::format::{ReverbPresetDesc, ReverbZoneDesc, ReverbZoneShapeDesc};
use ackee_scene::hierarchy::world_transform;
use ackee_scene::{GlobalTransform, Transform};

/// The buses the zones drive.
pub const ZONE_BUSES: [Bus; 2] = [Bus::Ambience, Bus::Sfx];
/// Seconds a zone change is eased over.
pub const ZONE_EASE: f32 = 0.25;
/// The smallest change in the blend worth sending to the buses.
pub const ZONE_STEP: f32 = 0.02;

/// A reverb zone on an entity: the runtime side of [`ReverbZoneDesc`], with its preset
/// resolved to numbers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReverbZone {
    pub shape: ReverbZoneShapeDesc,
    /// Box half-extents in metres, local. Ignored by a sphere.
    pub half_extents: Vec3,
    /// Sphere radius in metres, local. Ignored by a box.
    pub radius: f32,
    /// What the zone sounds like.
    pub settings: ReverbSettings,
    /// Metres in from the face over which the zone fades in.
    pub blend: f32,
    /// Higher wins where zones overlap.
    pub priority: i32,
}

impl Component for ReverbZone {}

impl Default for ReverbZone {
    fn default() -> Self {
        Self::from_desc(&ReverbZoneDesc::default())
    }
}

/// The engine preset a scene's preset names, or `None` for its own numbers.
pub fn preset(desc: ReverbPresetDesc) -> Option<ReverbPreset> {
    match desc {
        ReverbPresetDesc::Tunnel => Some(ReverbPreset::Tunnel),
        ReverbPresetDesc::Station => Some(ReverbPreset::Station),
        ReverbPresetDesc::Stope => Some(ReverbPreset::Stope),
        ReverbPresetDesc::Chapel => Some(ReverbPreset::Chapel),
        ReverbPresetDesc::Cavern => Some(ReverbPreset::Cavern),
        ReverbPresetDesc::Custom => None,
    }
}

impl ReverbZone {
    /// The runtime zone a scene's section asks for.
    pub fn from_desc(desc: &ReverbZoneDesc) -> Self {
        let settings = match preset(desc.preset) {
            Some(preset) => preset.settings(),
            None => ReverbSettings {
                mix: desc.mix,
                feedback: desc.feedback,
                damping: desc.damping,
                pre_delay: desc.pre_delay,
            }
            .clamped(),
        };
        Self {
            shape: desc.shape,
            half_extents: Vec3::from(desc.half_extents),
            radius: desc.radius,
            settings,
            blend: desc.blend,
            priority: desc.priority,
        }
    }

    /// How much of this zone is heard at a point in its own local frame, on an entity of world
    /// scale `scale`: 1 `blend` metres in, fading to 0 at the face, 0 outside. The depth is
    /// measured in metres (a local distance times the scale along it; a sphere's by its mean
    /// scale), so the blend is the same however the zone is scaled.
    pub fn weight_local(&self, local: Vec3, scale: Vec3) -> f32 {
        let scale = scale.abs();
        let depth = match self.shape {
            ReverbZoneShapeDesc::Box => {
                let half = self.half_extents.abs();
                ((half.x - local.x.abs()) * scale.x)
                    .min((half.y - local.y.abs()) * scale.y)
                    .min((half.z - local.z.abs()) * scale.z)
            }
            ReverbZoneShapeDesc::Sphere => {
                (self.radius.abs() - local.length()) * (scale.x + scale.y + scale.z) / 3.0
            }
        };
        if depth < 0.0 || !depth.is_finite() {
            return 0.0;
        }
        if self.blend <= 0.0 {
            return 1.0;
        }
        (depth / self.blend).clamp(0.0, 1.0)
    }
}

/// One zone's say at a point: its priority, its entity (the tie-break), its weight there and
/// its settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoneWeight {
    pub priority: i32,
    pub entity: u64,
    pub weight: f32,
    pub settings: ReverbSettings,
}

/// The reverb a set of weighted zones gives (see the module docs for the rule).
pub fn blend(zones: &mut [ZoneWeight]) -> ReverbSettings {
    zones.sort_unstable_by(|a, b| b.priority.cmp(&a.priority).then(a.entity.cmp(&b.entity)));
    let mut remaining = 1.0f32;
    let mut claimed = 0.0f32;
    let (mut mix, mut feedback, mut damping, mut pre_delay) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let mut start = 0;
    while start < zones.len() && remaining > 0.0 {
        let priority = zones[start].priority;
        let end = zones[start..]
            .iter()
            .position(|zone| zone.priority != priority)
            .map_or(zones.len(), |n| start + n);
        let group = &zones[start..end];
        start = end;
        let sum: f32 = group.iter().map(|zone| zone.weight.max(0.0)).sum();
        if sum <= 0.0 {
            continue;
        }
        let share = sum.min(1.0) * remaining;
        for zone in group {
            let part = share * zone.weight.max(0.0) / sum;
            let settings = zone.settings.clamped();
            mix += part * settings.mix;
            feedback += part * settings.feedback;
            damping += part * settings.damping;
            pre_delay += part * settings.pre_delay;
            claimed += part;
        }
        remaining -= share;
    }
    if claimed <= 0.0 {
        return ReverbSettings::OFF;
    }
    ReverbSettings {
        mix,
        feedback: feedback / claimed,
        damping: damping / claimed,
        pre_delay: pre_delay / claimed,
    }
    .clamped()
}

/// The reverb the zones give at a world point.
pub fn reverb_at(world: &World, position: Vec3) -> ReverbSettings {
    let mut zones: Vec<ZoneWeight> = world
        .query_ref::<(Entity, &ReverbZone)>()
        .map(|(entity, zone)| (entity, *zone))
        .collect::<Vec<_>>()
        .into_iter()
        .filter_map(|(entity, zone)| {
            let placed = world_transform(world, entity)?;
            let to_local = Mat4::from_scale_rotation_translation(
                placed.scale,
                placed.rotation,
                placed.translation,
            )
            .inverse();
            if !to_local.is_finite() {
                return None;
            }
            let weight = zone.weight_local(to_local.transform_point3(position), placed.scale);
            (weight > 0.0).then_some(ZoneWeight {
                priority: zone.priority,
                entity: entity.to_bits(),
                weight,
                settings: zone.settings,
            })
        })
        .collect();
    blend(&mut zones)
}

/// Where the listener is: the active 3D camera.
pub fn listener(world: &World) -> Option<Vec3> {
    world
        .query_ref::<(&Transform, Option<&GlobalTransform>, &Camera)>()
        .find(|(.., camera)| camera.active)
        .map(|(transform, global, _)| global.map_or(*transform, |g| g.0).translation)
}

/// Who has each bus's reverb: the zones or gameplay.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BusReverbs {
    /// By [`Bus::index`]: gameplay has set the bus and the zones leave it alone.
    overridden: [bool; 4],
    /// By [`Bus::index`]: what the zones last sent the bus (or would have, where it is
    /// overridden). Always off for the buses the zones do not drive.
    zone: [ReverbSettings; 4],
    /// The blend at the listener on the last tick.
    heard: ReverbSettings,
}

impl BusReverbs {
    /// Whether gameplay holds a bus's reverb.
    pub fn is_overridden(&self, bus: Bus) -> bool {
        self.overridden[bus.index() as usize]
    }

    /// What the zones give the listener, as of the last fixed tick.
    pub fn heard(&self) -> ReverbSettings {
        self.heard
    }
}

/// Gameplay takes a bus's reverb: sends it towards `settings` over `seconds` and keeps the
/// zones off it.
pub(crate) fn override_bus(world: &mut World, bus: Bus, settings: ReverbSettings, seconds: f32) {
    state(world).overridden[bus.index() as usize] = true;
    if let Some(audio) = world.resource_mut::<Audio>() {
        audio.set_bus_reverb(bus, settings, seconds);
    }
}

/// Gameplay hands a bus back to the zones: it eases to what they give it over `seconds`.
pub(crate) fn clear_bus(world: &mut World, bus: Bus, seconds: f32) {
    let state = state(world);
    state.overridden[bus.index() as usize] = false;
    let settings = state.zone[bus.index() as usize];
    if let Some(audio) = world.resource_mut::<Audio>() {
        audio.set_bus_reverb(bus, settings, seconds);
    }
}

fn state(world: &mut World) -> &mut BusReverbs {
    if world.resource::<BusReverbs>().is_none() {
        world.insert_resource(BusReverbs::default());
    }
    world
        .resource_mut::<BusReverbs>()
        .expect("inserted just now")
}

/// Fixed update, after the ambience: blends the zones at the listener and eases the `sfx`
/// and `ambience` buses towards the blend, where gameplay does not hold them.
pub fn update_reverb_zones(world: &mut World) {
    let Some(position) = listener(world) else {
        return;
    };
    let target = reverb_at(world, position);
    state(world).heard = target;
    for bus in ZONE_BUSES {
        let state = state(world);
        let index = bus.index() as usize;
        let last = state.zone[index];
        let changed = target.is_off() != last.is_off()
            || (!target.is_off() && target.distance(last) >= ZONE_STEP);
        if !changed {
            continue;
        }
        state.zone[index] = target;
        if state.overridden[index] {
            continue;
        }
        if let Some(audio) = world.resource_mut::<Audio>() {
            audio.set_bus_reverb(bus, target, ZONE_EASE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone(priority: i32, entity: u64, weight: f32, preset: ReverbPreset) -> ZoneWeight {
        ZoneWeight {
            priority,
            entity,
            weight,
            settings: preset.settings(),
        }
    }

    #[test]
    fn no_zone_is_no_reverb_and_one_zone_is_its_preset() {
        assert!(blend(&mut []).is_off());
        let tunnel = ReverbPreset::Tunnel.settings();
        let inside = blend(&mut [zone(0, 1, 1.0, ReverbPreset::Tunnel)]);
        assert!(inside.distance(tunnel) < 1e-6);
        let half = blend(&mut [zone(0, 1, 0.5, ReverbPreset::Tunnel)]);
        assert!((half.mix - tunnel.mix * 0.5).abs() < 1e-6, "the mix fades");
        assert!(
            (half.feedback - tunnel.feedback).abs() < 1e-6,
            "the space holds"
        );
    }

    #[test]
    fn a_higher_priority_takes_the_middle_and_shares_its_edge() {
        let station = ReverbPreset::Station.settings();
        let tunnel = ReverbPreset::Tunnel.settings();
        // Deep in the station: the station alone, the tunnel round it unheard.
        let middle = blend(&mut [
            zone(0, 1, 1.0, ReverbPreset::Tunnel),
            zone(1, 2, 1.0, ReverbPreset::Station),
        ]);
        assert!(middle.distance(station) < 1e-6);
        // At its door: a quarter station, three quarters tunnel.
        let door = blend(&mut [
            zone(0, 1, 1.0, ReverbPreset::Tunnel),
            zone(1, 2, 0.25, ReverbPreset::Station),
        ]);
        let expected = 0.25 * station.mix + 0.75 * tunnel.mix;
        assert!((door.mix - expected).abs() < 1e-6);
        let feedback = 0.25 * station.feedback + 0.75 * tunnel.feedback;
        assert!((door.feedback - feedback).abs() < 1e-6);
    }

    #[test]
    fn equal_priorities_share_by_weight_in_any_order() {
        let mut a = [
            zone(0, 7, 1.0, ReverbPreset::Chapel),
            zone(0, 3, 1.0, ReverbPreset::Cavern),
        ];
        let mut b = [a[1], a[0]];
        let first = blend(&mut a);
        let second = blend(&mut b);
        assert_eq!(first, second);
        let chapel = ReverbPreset::Chapel.settings();
        let cavern = ReverbPreset::Cavern.settings();
        assert!((first.mix - (chapel.mix + cavern.mix) * 0.5).abs() < 1e-6);
    }

    #[test]
    fn a_zone_s_weight_ramps_over_its_blend() {
        let zone = ReverbZone {
            shape: ReverbZoneShapeDesc::Box,
            half_extents: Vec3::new(4.0, 2.0, 4.0),
            blend: 2.0,
            ..ReverbZone::default()
        };
        let one = Vec3::ONE;
        assert_eq!(zone.weight_local(Vec3::ZERO, one), 1.0);
        assert_eq!(zone.weight_local(Vec3::new(3.0, 0.0, 0.0), one), 0.5);
        assert_eq!(zone.weight_local(Vec3::new(0.0, 2.0, 0.0), one), 0.0);
        assert_eq!(zone.weight_local(Vec3::new(9.0, 0.0, 0.0), one), 0.0);
        // A unit box scaled to a room: the blend is still two metres, not two room-widths.
        let room = ReverbZone {
            half_extents: Vec3::splat(0.5),
            ..zone
        };
        let scale = Vec3::new(20.0, 4.0, 10.0);
        assert_eq!(room.weight_local(Vec3::ZERO, scale), 1.0);
        // 9 m along x from the centre is 1 m in from the face at 10 m.
        let edge = room.weight_local(Vec3::new(9.0 / 20.0, 0.0, 0.0), scale);
        assert!((edge - 0.5).abs() < 1e-5, "{edge}");
        let sphere = ReverbZone {
            shape: ReverbZoneShapeDesc::Sphere,
            radius: 10.0,
            blend: 0.0,
            ..ReverbZone::default()
        };
        assert_eq!(sphere.weight_local(Vec3::new(0.0, 9.9, 0.0), one), 1.0);
        assert_eq!(sphere.weight_local(Vec3::new(0.0, 10.1, 0.0), one), 0.0);
    }

    #[test]
    fn a_custom_zone_uses_its_own_numbers_clamped() {
        let zone = ReverbZone::from_desc(&ReverbZoneDesc {
            preset: ReverbPresetDesc::Custom,
            mix: 0.3,
            feedback: 2.0,
            damping: 0.2,
            pre_delay: 0.03,
            ..Default::default()
        });
        assert_eq!(zone.settings.mix, 0.3);
        assert_eq!(zone.settings.feedback, ackee_audio::reverb::MAX_FEEDBACK);
        let cavern = ReverbZone::from_desc(&ReverbZoneDesc {
            preset: ReverbPresetDesc::Cavern,
            ..Default::default()
        });
        assert_eq!(cavern.settings, ReverbPreset::Cavern.settings());
    }
}
