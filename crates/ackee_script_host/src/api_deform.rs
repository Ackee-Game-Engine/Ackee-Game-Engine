//! ABI 1.66 engine functions (ADR 0167): entities that dent, and the parts that come off them.
//!
//! A [`Deformable`] has its dents in metres in its own space, turned and moved as it is but not
//! scaled. The engine gives it those of its impacts ([`hit`]) and draws its mesh, and its parts',
//! with them (`ackee_engine`'s `deform`). What collides keeps its shape.

use ackee_core::math::Vec3;
use ackee_destruction::{Dent, add_dent};
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{
    BodyKind, Collider, ColliderDesc, Physics, RigidBody, RigidBodyDesc, ShapeDesc,
};
use ackee_render::Visibility;
use ackee_scene::deformable::{DeformPartDesc, DeformableDesc, DentDesc};
use ackee_scene::hierarchy::{self, world_transform};
use ackee_scene::{Name, Transform};
use ackee_script_api::*;

use crate::api::HostState;
use crate::api_dynamics::vec3_bytes;
use crate::{from_abi_entity, to_abi_entity};

/// The event raised on what was dented, with an [`AckeeDeformDent`].
pub const DEFORM_DENT: &str = "deform.Dent";
/// The event raised on what lost a part, with an [`AckeeDeformPartOff`].
pub const DEFORM_PART_OFF: &str = "deform.PartOff";

/// The query term `"DeformableMesh"` ([`AckeeDeformableData`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DeformableData {
    pub harmless: f32,
    pub give: f32,
    pub radius: f32,
    pub deepest: f32,
    pub damage: f32,
    pub dents: u32,
    pub parts_off: u32,
}

impl Component for DeformableData {}

const _: () = {
    use std::mem::offset_of;
    assert!(size_of::<DeformableData>() == size_of::<AckeeDeformableData>());
    assert!(offset_of!(DeformableData, damage) == offset_of!(AckeeDeformableData, damage));
    assert!(offset_of!(DeformableData, parts_off) == offset_of!(AckeeDeformableData, parts_off));
};

/// A part of a [`Deformable`].
#[derive(Debug, Clone)]
struct Part {
    entity: Entity,
    desc: DeformPartDesc,
    /// What it was below, and where on that and on the whole.
    parent: Entity,
    local: Transform,
    place: Transform,
    /// The dents the whole had when it came off.
    off: Option<Vec<Dent>>,
}

/// An entity's dents and parts.
#[derive(Debug, Clone, Default)]
pub struct Deformable {
    dents: Vec<Dent>,
    parts: Vec<Part>,
    /// The parts a scene names, until they are there.
    named: Vec<DeformPartDesc>,
    /// One more each time what is seen of it changes.
    pub version: u64,
}

impl Component for Deformable {}

/// A body that was a part, so that a save has it as one.
#[derive(Debug, Clone)]
pub struct CameOff {
    pub body: RigidBodyDesc,
    /// The collider it was given; it had its own without.
    pub collider: Option<ColliderDesc>,
}

impl Component for CameOff {}

/// Something to draw with dents: where its own space is in that of the dents.
#[derive(Debug, Clone)]
pub struct Dented {
    pub entity: Entity,
    pub place: Transform,
    pub dents: Vec<Dent>,
}

impl Deformable {
    /// All that is to be drawn of it: itself and its parts, those that came off as they did.
    pub fn drawn(&self, entity: Entity) -> Vec<Dented> {
        let own = Dented {
            entity,
            place: Transform::default(),
            dents: self.dents.clone(),
        };
        let parts = self.parts.iter().map(|part| Dented {
            entity: part.entity,
            place: part.place,
            dents: part.off.as_ref().unwrap_or(&self.dents).clone(),
        });
        std::iter::once(own).chain(parts).collect()
    }
}

fn sound(numbers: &[f32]) -> bool {
    numbers.iter().all(|v| v.is_finite() && *v >= 0.0)
}

fn vec3(v: AckeeVec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

/// Lets an entity dent as its scene says, with the dents it was saved with.
pub fn load_deformable(world: &mut World, entity: Entity, desc: &DeformableDesc) -> bool {
    if !sound(&[desc.harmless, desc.give, desc.radius, desc.deepest]) || !world.is_alive(entity) {
        return false;
    }
    let deformable = Deformable {
        dents: (desc.dents.iter())
            .map(|d| Dent {
                at: d.at,
                push: d.push,
                radius: d.radius,
            })
            .collect(),
        parts: Vec::new(),
        named: desc.parts.clone(),
        version: u64::from(!desc.dents.is_empty()),
    };
    let data = DeformableData {
        harmless: desc.harmless,
        give: desc.give,
        radius: desc.radius,
        deepest: desc.deepest,
        ..DeformableData::default()
    };
    let _ = world.insert(entity, data);
    let _ = world.insert(entity, deformable);
    count(world, entity);
    true
}

/// What a scene says of an entity that dents, as it is now.
pub fn save_deformable(world: &World, entity: Entity) -> Option<DeformableDesc> {
    let data = world.get::<DeformableData>(entity)?;
    let deformable = world.get::<Deformable>(entity)?;
    let parts = (deformable.parts.iter())
        // One that came off is a body of its own.
        .filter(|part| part.off.is_none() || part.desc.glass)
        .filter_map(|part| {
            Some(DeformPartDesc {
                name: world.get::<Name>(part.entity)?.0.clone(),
                broken: part.off.is_some(),
                ..part.desc.clone()
            })
        });
    Some(DeformableDesc {
        harmless: data.harmless,
        give: data.give,
        radius: data.radius,
        deepest: data.deepest,
        parts: parts.chain(deformable.named.iter().cloned()).collect(),
        dents: (deformable.dents.iter())
            .map(|d| DentDesc {
                at: d.at,
                push: d.push,
                radius: d.radius,
            })
            .collect(),
    })
}

/// Writes what the query term counts.
fn count(world: &mut World, entity: Entity) {
    let Some(deformable) = world.get::<Deformable>(entity) else {
        return;
    };
    let (dents, off) = (
        deformable.dents.len() as u32,
        deformable.parts.iter().filter(|p| p.off.is_some()).count() as u32,
    );
    let depth = (deformable.dents.iter())
        .map(|d| Vec3::from_array(d.push).length())
        .fold(0.0, f32::max);
    if let Some(data) = world.get_mut::<DeformableData>(entity) {
        (data.dents, data.parts_off) = (dents, off);
        data.damage = match data.deepest > 0.0 {
            true => (depth / data.deepest).min(1.0),
            false => 0.0,
        };
    }
}

/// Finds the parts that scenes name, once they are there.
pub fn find_parts(world: &mut World) {
    let waiting: Vec<Entity> = (world.query_ref::<(Entity, &Deformable)>())
        .filter(|(_, d)| !d.named.is_empty())
        .map(|(entity, _)| entity)
        .collect();
    for entity in waiting {
        let Some(deformable) = world.get_mut::<Deformable>(entity) else {
            continue;
        };
        let named = std::mem::take(&mut deformable.named);
        let below = hierarchy::with_descendants(world, entity);
        for desc in named {
            let part = (below.iter().skip(1)).find(|e| {
                world
                    .get::<Name>(**e)
                    .is_some_and(|name| name.0 == desc.name)
            });
            match part {
                Some(&part) => {
                    let broken = desc.broken;
                    add_part(world, entity, part, desc);
                    if broken {
                        take_off(world, entity, part, false);
                    }
                }
                None => {
                    ackee_core::log::warn!(part = %desc.name, "a deformable entity has no such part");
                }
            }
        }
    }
}

/// Where a place in the world is for an entity, in metres along its own axes.
fn inside(whole: &Transform, at: Vec3) -> Vec3 {
    whole.rotation.inverse() * (at - whole.translation)
}

fn add_part(world: &mut World, entity: Entity, part: Entity, desc: DeformPartDesc) -> bool {
    let mut above = Some(part);
    while let Some(e) = above
        && e != entity
    {
        above = hierarchy::parent(world, e);
    }
    let (Some(whole), Some(own), Some(parent)) = (
        world_transform(world, entity),
        world_transform(world, part),
        hierarchy::parent(world, part),
    ) else {
        return false;
    };
    let Some(&local) = world.get::<Transform>(part).filter(|_| above.is_some()) else {
        return false;
    };
    let place = Transform {
        translation: inside(&whole, own.translation),
        rotation: whole.rotation.inverse() * own.rotation,
        scale: own.scale,
    };
    let Some(deformable) = world.get_mut::<Deformable>(entity) else {
        return false;
    };
    deformable.parts.retain(|p| p.entity != part);
    deformable.parts.push(Part {
        entity: part,
        desc,
        parent,
        local,
        place,
        off: None,
    });
    deformable.version += 1;
    true
}

/// Takes a part off, with `deform.PartOff` where `told`. Whether it was on.
fn take_off(world: &mut World, entity: Entity, part: Entity, told: bool) -> bool {
    let Some(deformable) = world.get_mut::<Deformable>(entity) else {
        return false;
    };
    let dents = deformable.dents.clone();
    let found = (deformable.parts.iter_mut()).find(|p| p.entity == part && p.off.is_none());
    let Some(own) = found else {
        return false;
    };
    own.off = Some(dents);
    let desc = own.desc.clone();
    deformable.version += 1;
    count(world, entity);
    if !world.is_alive(part) {
        return false;
    }
    if desc.glass {
        show(world, part, false);
    } else {
        let middle = world_transform(world, part).map_or(Vec3::ZERO, |t| t.translation);
        let (linear, angular) = moving(world, entity, middle);
        let _ = hierarchy::set_parent(world, part, None, true);
        let body = RigidBodyDesc {
            kind: BodyKind::Dynamic,
            mass: Some(desc.mass.max(0.01)),
            linear_velocity: linear.to_array(),
            angular_velocity: angular.to_array(),
            ..RigidBodyDesc::default()
        };
        let collider = world.get::<Collider>(part).is_none().then(|| ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: desc.half_extents.map(|v| v.max(0.01)),
            },
            ..ColliderDesc::default()
        });
        // What it had was the whole's.
        if let Some(physics) = world.resource_mut::<Physics>() {
            physics.forget(part);
        }
        if let Some(collider) = &collider {
            let _ = world.insert(part, Collider(collider.clone()));
        }
        let _ = world.insert(part, RigidBody(body));
        let _ = world.insert(part, CameOff { body, collider });
    }
    if told {
        let raw = to_abi_entity(part);
        let words = [raw.index, raw.generation, u32::from(desc.glass)];
        let bytes: Vec<u8> = words.iter().flat_map(|v| v.to_ne_bytes()).collect();
        world.send_event(Some(entity), DEFORM_PART_OFF, &bytes);
    }
    true
}

/// How fast a place on an entity moves, and how it turns.
fn moving(world: &World, entity: Entity, at: Vec3) -> (Vec3, Vec3) {
    let Some(physics) = world.resource::<Physics>() else {
        return (Vec3::ZERO, Vec3::ZERO);
    };
    let (Some(linear), Some(angular)) = (
        physics.linear_velocity(entity),
        physics.angular_velocity(entity),
    ) else {
        return (Vec3::ZERO, Vec3::ZERO);
    };
    let middle = (physics.body_pose(entity)).map_or(at, |(at, _)| at);
    (linear + angular.cross(at - middle), angular)
}

fn show(world: &mut World, entity: Entity, visible: bool) {
    if let Some(own) = world.get_mut::<Visibility>(entity) {
        own.visible = visible;
    } else {
        let _ = world.insert(entity, Visibility { visible });
    }
}

/// Dents an entity at a place in the world. The metres it goes in; 0 where it does not dent.
fn dent(world: &mut World, entity: Entity, at: Vec3, push: Vec3, radius: f32) -> f32 {
    let (Some(whole), Some(&data)) = (
        world_transform(world, entity),
        world.get::<DeformableData>(entity),
    ) else {
        return 0.0;
    };
    let depth = push.length().min(data.deepest);
    let Some(deformable) = world.get_mut::<Deformable>(entity) else {
        return 0.0;
    };
    if depth <= 0.0 || radius <= 0.0 {
        return 0.0;
    }
    let dent = Dent {
        at: inside(&whole, at).to_array(),
        push: (whole.rotation.inverse() * push).to_array(),
        radius,
    };
    add_dent(&mut deformable.dents, dent, data.deepest);
    deformable.version += 1;
    count(world, entity);
    depth
}

/// An impact on an entity: `way` is which way it was pushed, and `change` the metres a second that
/// changed a speed by. It is dented and loses what does not hold.
pub fn hit(world: &mut World, entity: Entity, other: Entity, at: Vec3, way: Vec3, change: f32) {
    let Some(&data) = world.get::<DeformableData>(entity) else {
        return;
    };
    let past = change - data.harmless;
    if past <= 0.0 || !at.is_finite() {
        return;
    }
    let depth = dent(world, entity, at, way * (past * data.give), data.radius);
    let other = to_abi_entity(other);
    let mut bytes = vec3_bytes(at).to_vec();
    bytes.extend(change.to_ne_bytes());
    bytes.extend(depth.to_ne_bytes());
    bytes.extend(other.index.to_ne_bytes());
    bytes.extend(other.generation.to_ne_bytes());
    world.send_event(Some(entity), DEFORM_DENT, &bytes);
    let Some(whole) = world_transform(world, entity) else {
        return;
    };
    let at = inside(&whole, at);
    let reach = (2.0 * data.radius).max(0.1);
    let Some(deformable) = world.get_mut::<Deformable>(entity) else {
        return;
    };
    let mut off = Vec::new();
    for part in (deformable.parts.iter_mut()).filter(|p| p.off.is_none() && p.desc.holds > 0.0) {
        // From the nearest place of its box.
        let away = part.place.rotation.inverse() * (at - part.place.translation);
        let half = Vec3::from_array(part.desc.half_extents);
        let far = (away.abs() - half).max(Vec3::ZERO).length();
        part.desc.taken += past * (1.0 - far / reach).max(0.0);
        if part.desc.taken >= part.desc.holds {
            off.push(part.entity);
        }
    }
    for part in off {
        take_off(world, entity, part, true);
    }
}

pub(crate) fn deformable_set(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    desc: AckeeDeformableDesc,
) -> bool {
    let entity = from_abi_entity(entity);
    let new = DeformableDesc {
        harmless: desc.harmless,
        give: desc.give,
        radius: desc.radius,
        deepest: desc.deepest,
        ..DeformableDesc::default()
    };
    if world.get::<Deformable>(entity).is_none() {
        return load_deformable(world, entity, &new);
    }
    // One that is keeps its dents and its parts.
    if !sound(&[new.harmless, new.give, new.radius, new.deepest]) {
        return false;
    }
    if let Some(data) = world.get_mut::<DeformableData>(entity) {
        (data.harmless, data.give) = (new.harmless, new.give);
        (data.radius, data.deepest) = (new.radius, new.deepest);
    }
    true
}

pub(crate) fn deformable_add_part(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    part: AckeeEntity,
    desc: AckeeDeformPartDesc,
) -> bool {
    let half = desc.half_extents;
    if !sound(&[desc.holds, half.x, half.y, half.z, desc.mass]) {
        return false;
    }
    let (entity, part) = (from_abi_entity(entity), from_abi_entity(part));
    if !world.is_alive(entity) || !world.is_alive(part) || entity == part {
        return false;
    }
    let desc = DeformPartDesc {
        name: String::new(),
        holds: desc.holds,
        glass: desc.glass != 0,
        half_extents: [half.x, half.y, half.z],
        mass: desc.mass,
        ..DeformPartDesc::default()
    };
    add_part(world, entity, part, desc)
}

pub(crate) fn deform_dent(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    position: AckeeVec3,
    push: AckeeVec3,
    radius: f32,
) -> bool {
    let (at, push) = (vec3(position), vec3(push));
    at.is_finite()
        && push.is_finite()
        && radius.is_finite()
        && dent(world, from_abi_entity(entity), at, push, radius) > 0.0
}

pub(crate) fn deform_repair(_: &mut HostState, world: &mut World, entity: AckeeEntity) -> bool {
    repair(world, from_abi_entity(entity))
}

fn repair(world: &mut World, entity: Entity) -> bool {
    let Some(deformable) = world.get_mut::<Deformable>(entity) else {
        return false;
    };
    deformable.dents.clear();
    deformable.version += 1;
    let mut back = Vec::new();
    for part in &mut deformable.parts {
        part.desc.taken = 0.0;
        if part.off.take().is_some() {
            back.push(part.clone());
        }
    }
    let mut gone = Vec::new();
    for part in back {
        if !world.is_alive(part.entity) || !world.is_alive(part.parent) {
            gone.push(part.entity);
            continue;
        }
        if part.desc.glass {
            show(world, part.entity, true);
            continue;
        }
        let was = world.remove::<CameOff>(part.entity);
        world.remove::<RigidBody>(part.entity);
        if was.is_some_and(|was| was.collider.is_some()) {
            world.remove::<Collider>(part.entity);
        }
        if let Some(physics) = world.resource_mut::<Physics>() {
            physics.forget(part.entity);
        }
        let _ = hierarchy::set_parent(world, part.entity, Some(part.parent), false);
        if let Some(transform) = world.get_mut::<Transform>(part.entity) {
            *transform = part.local;
        }
    }
    if let Some(deformable) = world.get_mut::<Deformable>(entity) {
        deformable.parts.retain(|p| !gone.contains(&p.entity));
    }
    count(world, entity);
    true
}

pub(crate) fn deform_part_off(_: &mut HostState, world: &mut World, part: AckeeEntity) -> bool {
    let part = from_abi_entity(part);
    let owner = (world.query_ref::<(Entity, &Deformable)>())
        .filter(|(_, d)| d.parts.iter().any(|p| p.entity == part && p.off.is_none()))
        .map(|(entity, _)| entity)
        .min_by_key(|entity| entity.to_bits());
    owner.is_some_and(|entity| take_off(world, entity, part, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repair_puts_back_what_came_off() {
        let mut world = World::new();
        world.insert_resource(Physics::default());
        let whole = world.spawn_bundle((Transform::from_xyz(3.0, 0.0, 0.0), Name("Box".into())));
        let mut part = |name: &str, x: f32| {
            let part = world.spawn_bundle((Transform::from_xyz(x, 0.0, 0.0), Name(name.into())));
            hierarchy::set_parent(&mut world, part, Some(whole), false).unwrap();
            part
        };
        let (lid, pane, far) = (part("Lid", 1.0), part("Pane", 1.1), part("Far", -9.0));
        let named = |name: &str, glass: bool| DeformPartDesc {
            name: name.into(),
            holds: 3.0,
            glass,
            ..DeformPartDesc::default()
        };
        let desc = DeformableDesc {
            parts: vec![
                named("Lid", false),
                named("Pane", true),
                named("Far", false),
            ],
            ..DeformableDesc::default()
        };
        assert!(load_deformable(&mut world, whole, &desc));
        find_parts(&mut world);

        let at = Vec3::new(4.0, 0.0, 0.0);
        hit(&mut world, whole, whole, at, Vec3::NEG_X, 1.0);
        let data = |world: &World| *world.get::<DeformableData>(whole).unwrap();
        assert_eq!(data(&world).dents, 0, "too soft to do harm");
        // What it is given adds up.
        for (taken, off) in [(3.5, 0), (3.5, 2)] {
            hit(&mut world, whole, whole, at, Vec3::NEG_X, taken);
            assert_eq!(data(&world).parts_off, off);
        }
        assert!(data(&world).damage > 0.0);
        assert_eq!(hierarchy::parent(&world, lid), None);
        let stands = world_transform(&world, lid).unwrap().translation;
        assert!((stands - at).length() < 1e-5, "where it was: {stands}");
        assert!(world.get::<RigidBody>(lid).is_some() && world.get::<Collider>(lid).is_some());
        assert!(!world.get::<Visibility>(pane).unwrap().visible);
        assert_eq!(hierarchy::parent(&world, far), Some(whole));

        world.get_mut::<Transform>(lid).unwrap().translation.y = 20.0;
        assert!(repair(&mut world, whole));
        let now = data(&world);
        assert_eq!((now.dents, now.parts_off, now.damage), (0, 0, 0.0));
        assert_eq!(hierarchy::parent(&world, lid), Some(whole));
        assert_eq!(
            world.get::<Transform>(lid).unwrap().translation,
            Vec3::X,
            "and it is back in its place"
        );
        assert!(world.get::<RigidBody>(lid).is_none() && world.get::<Collider>(lid).is_none());
        assert!(world.get::<Visibility>(pane).unwrap().visible);
        assert!(!repair(&mut world, lid), "a part is none");
    }
}
