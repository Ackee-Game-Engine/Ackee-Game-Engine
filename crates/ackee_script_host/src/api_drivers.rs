//! ABI 1.66 engine functions (ADR 0167): driving lines and who drives along them.
//!
//! A line is an entity's ([`DrivingLine`], the query term `DrivingLine`), found with
//! [`ackee_vehicle::line`]. A driver is a vehicle's ([`DriverAgentData`], the query term
//! `DriverAgent`): the rule `vehicle.drivers` ([`update_drivers`]) says before each step of the
//! physics what each does with the pedals and the wheel.

use ackee_abi_core::OptOut;
use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{Physics, Vehicle, VehicleInput};
use ackee_scene::Name;
use ackee_scene::hierarchy::world_transform;
use ackee_scene::vehicle_dynamics::{DriverAgentDesc, DrivingLineDesc, RoutePointDesc};
use ackee_scene::world_origin::WorldOrigin;
use ackee_script_api::*;
use ackee_vehicle::driver::{self, Body, Driver, Progress, Steers};
use ackee_vehicle::line::{Line, Pace, RoutePoint};

use crate::api::HostState;
use crate::api_gameplay::abi_vec3;
use crate::{from_abi_entity, to_abi_entity};

/// The query term `"DrivingLine"` ([`AckeeDrivingLineData`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DrivingLineData {
    pub length: f32,
    pub seconds: f32,
    pub slowest: f32,
    pub places: u32,
    pub closed: u32,
}

/// The query term `"DriverAgent"` ([`AckeeDriverAgentData`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DriverAgentData {
    pub line: AckeeEntity,
    pub skill: f32,
    pub aggression: f32,
    pub mistakes: f32,
    pub pace: f32,
    pub seed: u32,
    pub distance: f32,
    pub offset: f32,
    pub rounds: u32,
}

impl Component for DrivingLineData {}
impl Component for DriverAgentData {}

const _: () = {
    use std::mem::offset_of;
    assert!(size_of::<DrivingLineData>() == size_of::<AckeeDrivingLineData>());
    assert!(offset_of!(DrivingLineData, closed) == offset_of!(AckeeDrivingLineData, closed));
    assert!(size_of::<DriverAgentData>() == size_of::<AckeeDriverAgentData>());
    assert!(offset_of!(DriverAgentData, seed) == offset_of!(AckeeDriverAgentData, seed));
    assert!(offset_of!(DriverAgentData, rounds) == offset_of!(AckeeDriverAgentData, rounds));
};

/// An entity's line, and the route it was found along, which is absolute.
#[derive(Debug)]
struct DrivingLine {
    line: Line,
    route: DrivingLineDesc,
}

impl Component for DrivingLine {}

/// What a driver remembers, and the name of the line a scene sent them along until it is there.
#[derive(Debug, Default)]
struct AtWheel {
    progress: Progress,
    wants: String,
}

impl Component for AtWheel {}

/// Finds the line along a route and gives it to an entity. Whether there is one.
pub fn load_driving_line(world: &mut World, entity: Entity, route: &DrivingLineDesc) -> bool {
    let numbers = [
        route.grip,
        route.grip_by_speed,
        route.accelerate,
        route.brake,
        route.top,
        route.margin,
    ];
    let sound = numbers.iter().all(|v| v.is_finite() && *v >= 0.0);
    if !sound || route.grip <= 0.0 || route.accelerate <= 0.0 || route.brake <= 0.0 {
        return false;
    }
    let origin = world.resource::<WorldOrigin>();
    let local = |at: [f64; 3]| match origin {
        Some(origin) => origin.local(at),
        None => Vec3::from_array(at.map(|v| v as f32)),
    };
    let points: Vec<RoutePoint> = (route.points.iter())
        .map(|p| RoutePoint {
            position: local(p.at),
            left: p.left,
            right: p.right,
            bank: p.bank.to_radians(),
        })
        .collect();
    let pace = Pace {
        grip: route.grip,
        grip_by_speed: route.grip_by_speed,
        accelerate: route.accelerate,
        brake: route.brake,
        top: route.top,
        margin: route.margin,
    };
    let Some(line) = Line::along(&points, route.closed, &pace) else {
        return false;
    };
    let steps = line.along.windows(2).map(|w| w[1] - w[0]);
    let data = DrivingLineData {
        length: line.length(),
        seconds: (steps.enumerate())
            .map(|(i, step)| {
                let next = line.places[(i + 1) % line.places.len()].speed;
                2.0 * step / (line.places[i].speed + next).max(0.1)
            })
            .sum(),
        slowest: (line.places.iter().map(|p| p.speed)).fold(f32::INFINITY, f32::min),
        places: line.places.len() as u32,
        closed: u32::from(line.closed),
    };
    let route = route.clone();
    world.insert(entity, DrivingLine { line, route }).is_ok() && world.insert(entity, data).is_ok()
}

/// The route an entity's line goes along, for a save.
pub fn save_driving_line(world: &World, entity: Entity) -> Option<DrivingLineDesc> {
    Some(world.get::<DrivingLine>(entity)?.route.clone())
}

/// Has somebody drive a vehicle as its scene says.
pub fn load_driver_agent(world: &mut World, entity: Entity, desc: &DriverAgentDesc) {
    let data = DriverAgentData {
        skill: desc.skill,
        aggression: desc.aggression,
        mistakes: desc.mistakes,
        pace: desc.pace,
        seed: desc.seed,
        rounds: desc.rounds,
        ..DriverAgentData::default()
    };
    let at = AtWheel {
        wants: desc.line.clone(),
        progress: Progress {
            rounds: desc.rounds,
            ..Progress::default()
        },
    };
    let _ = world.insert(entity, data);
    let _ = world.insert(entity, at);
}

/// Who drives an entity, for a save.
pub fn save_driver_agent(world: &World, entity: Entity) -> Option<DriverAgentDesc> {
    let data = world.get::<DriverAgentData>(entity)?;
    let at = world.get::<AtWheel>(entity)?;
    let name = world.get::<Name>(from_abi_entity(data.line));
    Some(DriverAgentDesc {
        line: name.map_or_else(|| at.wants.clone(), |name| name.0.clone()),
        skill: data.skill,
        aggression: data.aggression,
        mistakes: data.mistakes,
        pace: data.pace,
        seed: data.seed,
        rounds: data.rounds,
    })
}

/// Half a vehicle's length and width, by its wheels.
fn extent(vehicle: &Vehicle) -> (f32, f32) {
    let most = |axis: usize, more: f32| {
        (vehicle.desc.wheels.iter())
            .map(|w| w.position[axis].abs() + more * w.radius)
            .fold(0.3, f32::max)
    };
    (most(2, 2.0), most(0, 0.4))
}

/// The rule `vehicle.drivers`: what each driver does in the next `dt` seconds.
pub fn update_drivers(world: &mut World, dt: f32) {
    let mut agents: Vec<(Entity, DriverAgentData)> = (world
        .query_ref::<(Entity, &DriverAgentData)>())
    .map(|(entity, data)| (entity, *data))
    .collect();
    if agents.is_empty() {
        return;
    }
    ackee_core::profile_scope!("vehicle.drivers");
    agents.sort_unstable_by_key(|(entity, _)| entity.to_bits());
    // A scene names the line.
    for (entity, data) in &mut agents {
        if world.is_alive(from_abi_entity(data.line)) && data.line != AckeeEntity::default() {
            continue;
        }
        let wants = match world.get::<AtWheel>(*entity) {
            Some(at) if !at.wants.is_empty() => at.wants.clone(),
            _ => continue,
        };
        let named = (world.query_ref::<(Entity, &Name, &DrivingLineData)>())
            .filter(|(_, name, _)| name.0 == wants)
            .map(|(entity, ..)| entity)
            .min_by_key(|entity| entity.to_bits());
        if let Some(line) = named {
            data.line = to_abi_entity(line);
        }
    }
    let Some(physics) = world.resource::<Physics>() else {
        return;
    };
    let mut bodies: Vec<(Entity, Body, Steers)> = (world.query_ref::<(Entity, &Vehicle)>())
        .filter_map(|(entity, vehicle)| {
            let at = world_transform(world, entity)?;
            let z = || vehicle.desc.wheels.iter().map(|w| w.position[2]);
            let (half_length, half_width) = extent(vehicle);
            let body = Body {
                position: at.translation,
                forward: at.rotation * Vec3::NEG_Z,
                velocity: physics.linear_velocity(entity).unwrap_or(Vec3::ZERO),
                half_length,
                half_width,
            };
            let steers = Steers {
                wheelbase: (z().fold(f32::MIN, f32::max) - z().fold(f32::MAX, f32::min)).max(0.5),
                furthest: vehicle.desc.max_steer_degrees.to_radians(),
            };
            Some((entity, body, steers))
        })
        .collect();
    bodies.sort_unstable_by_key(|(entity, ..)| entity.to_bits());
    let mut done = Vec::new();
    for (entity, mut data) in agents {
        let own = bodies.binary_search_by_key(&entity.to_bits(), |(e, ..)| e.to_bits());
        let (Ok(own), Some(at)) = (own, world.get::<AtWheel>(entity)) else {
            continue;
        };
        let (_, me, steers) = bodies[own];
        let mut progress = at.progress;
        let input = match world.get::<DrivingLine>(from_abi_entity(data.line)) {
            Some(line) => {
                let others: Vec<Body> = (bodies.iter().enumerate())
                    .filter(|(i, (_, b, _))| {
                        *i != own && b.position.distance_squared(me.position) < 150.0 * 150.0
                    })
                    .map(|(_, (_, body, _))| *body)
                    .collect();
                let person = Driver {
                    skill: data.skill,
                    aggression: data.aggression,
                    mistakes: data.mistakes,
                    pace: data.pace,
                    seed: data.seed,
                };
                let c = driver::drive(
                    &line.line,
                    &person,
                    &mut progress,
                    &me,
                    &steers,
                    &others,
                    dt,
                );
                VehicleInput {
                    throttle: c.throttle,
                    brake: c.brake,
                    steer: c.steer,
                    ..VehicleInput::default()
                }
            }
            // Nowhere to go.
            None => VehicleInput {
                brake: 1.0,
                ..VehicleInput::default()
            },
        };
        data.distance = progress.distance;
        data.offset = progress.offset;
        data.rounds = progress.rounds;
        done.push((entity, data, progress, input));
    }
    for (entity, data, progress, input) in done {
        if let Some(own) = world.get_mut::<DriverAgentData>(entity) {
            *own = data;
        }
        if let Some(at) = world.get_mut::<AtWheel>(entity) {
            at.progress = progress;
        }
        if let Some(vehicle) = world.get_mut::<Vehicle>(entity) {
            vehicle.input = input;
        }
    }
}

/// The world's origin moved by `delta`.
pub fn shift_driving_lines(world: &mut World, delta: Vec3) {
    for (_, line) in world.query::<(Entity, &mut DrivingLine)>() {
        line.line.shift_origin(delta);
    }
}

pub(crate) fn driving_line_set(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    points: &[AckeeRoutePoint],
    closed: bool,
    pace: AckeeLinePace,
) -> bool {
    let entity = from_abi_entity(entity);
    if !world.is_alive(entity) {
        return false;
    }
    let origin = world.resource::<WorldOrigin>();
    let absolute = |p: AckeeVec3| match origin {
        Some(origin) => origin.absolute(Vec3::new(p.x, p.y, p.z)),
        None => [p.x, p.y, p.z].map(f64::from),
    };
    let route = DrivingLineDesc {
        points: (points.iter())
            .map(|p| RoutePointDesc {
                at: absolute(p.position),
                left: p.left,
                right: p.right,
                bank: p.bank.to_degrees(),
            })
            .collect(),
        closed,
        grip: pace.grip,
        grip_by_speed: pace.grip_by_speed,
        accelerate: pace.accelerate,
        brake: pace.brake,
        top: pace.top,
        margin: pace.margin,
    };
    load_driving_line(world, entity, &route)
}

pub(crate) fn driving_line_at(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    distance: f32,
    out: OptOut<'_, AckeeLinePlace>,
) -> bool {
    let Some(line) = world.get::<DrivingLine>(from_abi_entity(entity)) else {
        return false;
    };
    if !distance.is_finite() {
        return false;
    }
    let place = line.line.at(distance);
    out.set(AckeeLinePlace {
        position: abi_vec3(place.position),
        heading: abi_vec3(place.heading),
        distance: line.line.wrap(distance),
        bend: place.bend,
        speed: place.speed,
        gains: place.gains,
        left: place.left,
        right: place.right,
    });
    true
}

pub(crate) fn driving_line_nearest(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    position: AckeeVec3,
    near: f32,
    out: OptOut<'_, AckeeLineNearest>,
) -> bool {
    let Some(line) = world.get::<DrivingLine>(from_abi_entity(entity)) else {
        return false;
    };
    let point = Vec3::new(position.x, position.y, position.z);
    if !point.is_finite() {
        return false;
    }
    let (distance, offset) = line.line.nearest(point, (near >= 0.0).then_some(near));
    out.set(AckeeLineNearest { distance, offset });
    true
}

pub(crate) fn driver_agent_set(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    line: AckeeEntity,
    style: AckeeDriverStyle,
) -> bool {
    let vehicle = from_abi_entity(entity);
    let numbers = [style.skill, style.aggression, style.mistakes, style.pace];
    if !numbers.iter().all(|v| v.is_finite())
        || world.get::<Vehicle>(vehicle).is_none()
        || world.get::<DrivingLine>(from_abi_entity(line)).is_none()
    {
        return false;
    }
    let data = DriverAgentData {
        line,
        skill: style.skill,
        aggression: style.aggression,
        mistakes: style.mistakes,
        pace: style.pace,
        seed: style.seed,
        ..DriverAgentData::default()
    };
    world.insert(vehicle, data).is_ok() && world.insert(vehicle, AtWheel::default()).is_ok()
}

pub(crate) fn driver_agent_remove(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> bool {
    let entity = from_abi_entity(entity);
    world.remove::<AtWheel>(entity);
    let had = world.remove::<DriverAgentData>(entity).is_some();
    if had && let Some(vehicle) = world.get_mut::<Vehicle>(entity) {
        vehicle.input = VehicleInput::default();
    }
    had
}
