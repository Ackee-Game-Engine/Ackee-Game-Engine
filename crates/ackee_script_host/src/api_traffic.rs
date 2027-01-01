//! ABI 1.63 engine functions (ADR 0164): lanes, and the traffic on them.
//!
//! The lanes, the routes and the drivers' decisions are `ackee_traffic`'s. Here they meet the
//! world: lanes are laid along roads and over junctions and go with them, a driver is an entity
//! with its data a query term, and the rule `traffic` ([`update_traffic`]) moves the entities each
//! fixed step. A driver that is a vehicle and near a camera is given to the physics, and steered
//! along its lane as a player would steer it.

use std::collections::BTreeMap;

use ackee_abi_core::{OptOut, SliceOut};
use ackee_core::math::{Mat3, Quat, Vec3};
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{BodyKind, Physics, Vehicle, VehicleInput};
use ackee_scene::Transform;
use ackee_scene::hierarchy::{parent, world_transform};
use ackee_scene::traffic::{
    LaneEntry, LaneOwner, LanesDesc, TimetableEntry, TrafficDriverDesc, WayEntry,
};
use ackee_scene::world_origin::WorldOrigin;
use ackee_script_api::*;
use ackee_traffic::{
    Car, Driver, Lane, LaneDesc, LaneGraph, LaneId, NO_LANE, NO_MEASURE, Place, Schedule, Stop,
    Traffic, state,
};

use crate::api::HostState;
use crate::api_gameplay::abi_vec3;
use crate::api_roads;
use crate::from_abi_entity;

/// The most lanes each way on a road, and stops to a timetable.
const MAX_ABREAST: u32 = 8;
const MAX_STOPS: usize = 1024;
/// How much further than it is given to the physics a driver is taken back.
const HYSTERESIS: f32 = 1.2;

/// A driver's data: the query term `"TrafficDriver"` ([`AckeeTrafficDriverData`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TrafficDriverData {
    pub lane: u32,
    pub distance: f32,
    pub speed: f32,
    pub side: f32,
    pub goal_lane: u32,
    pub goal_distance: f32,
    pub state: u32,
    pub kinds: u32,
    pub length: f32,
    pub pace: f32,
    pub acceleration: f32,
    pub braking: f32,
    pub headway: f32,
    pub gap: f32,
}

impl Component for TrafficDriverData {}

/// A driver's timetable: the query term `"ScheduledRoute"` ([`AckeeScheduledRouteData`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ScheduledRouteData {
    pub timetable: u32,
    pub stop: u32,
}

impl Component for ScheduledRouteData {}

const _: () = {
    use std::mem::offset_of;
    assert!(size_of::<TrafficDriverData>() == size_of::<AckeeTrafficDriverData>());
    assert!(offset_of!(TrafficDriverData, gap) == offset_of!(AckeeTrafficDriverData, gap));
    assert!(offset_of!(TrafficDriverData, state) == offset_of!(AckeeTrafficDriverData, state));
    assert!(size_of::<ScheduledRouteData>() == size_of::<AckeeScheduledRouteData>());
    assert!(state::ARRIVED == ACKEE_TRAFFIC_ARRIVED && state::WAITING == ACKEE_TRAFFIC_WAITING);
    assert!(state::LOST == ACKEE_TRAFFIC_LOST && state::PHYSICAL == ACKEE_TRAFFIC_PHYSICAL);
    assert!(state::PULLED_OVER == ACKEE_TRAFFIC_PULLS_OVER);
};

impl TrafficDriverData {
    fn of(d: &Driver) -> Self {
        Self {
            lane: d.lane,
            distance: d.distance,
            speed: d.speed,
            side: d.side,
            goal_lane: d.goal_lane,
            goal_distance: d.goal_distance,
            state: d.state,
            kinds: d.kinds,
            length: d.length,
            pace: d.pace,
            acceleration: d.acceleration,
            braking: d.braking,
            headway: d.headway,
            gap: d.gap,
        }
    }

    /// The driver, with numbers a step can work with whatever a system wrote.
    fn driver(&self) -> Driver {
        let within = |v: f32, low: f32, high: f32, usual: f32| {
            if v.is_finite() {
                v.clamp(low, high)
            } else {
                usual
            }
        };
        Driver {
            lane: self.lane,
            distance: within(self.distance, 0.0, 1e6, 0.0),
            speed: within(self.speed, 0.0, 500.0, 0.0),
            side: within(self.side, -50.0, 50.0, 0.0),
            goal_lane: self.goal_lane,
            goal_distance: within(self.goal_distance, 0.0, 1e6, 0.0),
            state: self.state,
            kinds: self.kinds,
            length: within(self.length, 0.1, 500.0, 4.5),
            pace: within(self.pace, 0.01, 10.0, 1.0),
            acceleration: within(self.acceleration, 0.05, 50.0, 1.8),
            braking: within(self.braking, 0.05, 50.0, 2.5),
            headway: within(self.headway, 0.0, 30.0, 1.2),
            gap: within(self.gap, 0.1, 100.0, 2.0),
        }
    }
}

/// What the traffic keeps of a driver beside its data.
#[derive(Debug, Clone)]
pub struct TrafficCar {
    car: Car,
    /// The data as the last step left it: what differs, a system wrote.
    wrote: TrafficDriverData,
    /// How high the entity stands over the lane.
    height: f32,
    /// The lane it came off, which its back may still be on.
    behind: LaneId,
    /// Whether the physics moves it, once it has been told either way.
    physical: Option<bool>,
}

impl Component for TrafficCar {}

/// The world's lanes and traffic (a resource, made with the first lane).
#[derive(Debug, Default)]
pub struct WorldTraffic {
    pub traffic: Traffic,
    /// The roads and junctions lanes were made for, and go with.
    pub(crate) owners: BTreeMap<LaneId, Entity>,
    /// Metres from a camera within which drivers that are vehicles are the physics'.
    physics_reach: f32,
    /// Whether the scene came with lanes, so that its saves do.
    authored: bool,
}

pub(crate) fn all(world: &mut World) -> &mut WorldTraffic {
    if world.resource::<WorldTraffic>().is_none() {
        world.insert_resource(WorldTraffic::default());
    }
    (world.resource_mut::<WorldTraffic>()).expect("made above")
}

fn graph(world: &World) -> Option<&LaneGraph> {
    world.resource::<WorldTraffic>().map(|t| &t.traffic.graph)
}

fn graph_mut(world: &mut World) -> Option<&mut LaneGraph> {
    (world.resource_mut::<WorldTraffic>()).map(|t| &mut t.traffic.graph)
}

fn vec3(v: AckeeVec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

fn place(p: AckeeLanePlace) -> Place {
    Place {
        lane: p.lane,
        distance: p.distance,
    }
}

// ----- Lanes ----------------------------------------------------------------------------------

pub(crate) fn lane_add(
    _: &mut HostState,
    world: &mut World,
    points: &[AckeeVec3],
    desc: AckeeLaneDesc,
) -> u32 {
    let lane = LaneDesc {
        points: points.iter().copied().map(vec3).collect(),
        width: desc.width,
        speed: desc.speed,
        kinds: desc.kinds,
        priority: desc.priority,
    };
    all(world).traffic.graph.add(lane).unwrap_or(NO_LANE)
}

pub(crate) fn lanes_from_road(
    _: &mut HostState,
    world: &mut World,
    road: AckeeEntity,
    desc: AckeeRoadLanes,
    out: SliceOut<'_, u32>,
) -> u32 {
    let sound = desc.forward <= MAX_ABREAST
        && desc.backward <= MAX_ABREAST
        && desc.width.is_finite()
        && desc.width > 0.0
        && desc.median.is_finite()
        && desc.median >= 0.0;
    let road = from_abi_entity(road);
    if !sound || api_roads::road_line(world, road, 0.0).is_none() {
        return 0;
    }
    let lines = lanes_abreast(&desc, |offset| {
        api_roads::road_line(world, road, offset).unwrap_or_default()
    });
    let all = all(world);
    let laid = lay_abreast(&mut all.traffic.graph, lines, &desc);
    for (i, &id) in laid.iter().enumerate() {
        all.owners.insert(id, road);
        out.set(i, id);
    }
    laid.len() as u32
}

/// The lines of a road's lanes, those each way from its inside out, by its `line` so many metres to
/// the right of its middle.
pub(crate) fn lanes_abreast(
    desc: &AckeeRoadLanes,
    line: impl Fn(f32) -> Vec<Vec3>,
) -> [Vec<Vec<Vec3>>; 2] {
    // The side of the road that goes the way it was built.
    let side = match desc.flags & ACKEE_LANES_KEEP_LEFT != 0 {
        true => -1.0,
        false => 1.0,
    };
    // A road of one direction has its lanes in the middle of it.
    let both = desc.forward > 0 && desc.backward > 0;
    let offset = |i: u32, count: u32| match both {
        true => desc.median * 0.5 + desc.width * (i as f32 + 0.5),
        false => desc.width * (i as f32 + 0.5 - count as f32 * 0.5),
    };
    [(desc.forward, 1.0), (desc.backward, -1.0)].map(|(count, way)| {
        (0..count)
            .map(|i| {
                let mut points = line(offset(i, count) * side * way);
                if way < 0.0 {
                    points.reverse();
                }
                points
            })
            .collect()
    })
}

/// Lays them, as far as they can be.
pub(crate) fn lay_abreast(
    graph: &mut LaneGraph,
    lines: [Vec<Vec<Vec3>>; 2],
    desc: &AckeeRoadLanes,
) -> Vec<LaneId> {
    let mut laid = Vec::new();
    for way in lines {
        let mut inner = NO_LANE;
        for points in way {
            let Some(id) = graph.add(LaneDesc {
                points,
                width: desc.width,
                speed: desc.speed,
                kinds: desc.kinds,
                priority: desc.priority,
            }) else {
                return laid;
            };
            if inner != NO_LANE {
                graph.set_beside(inner, id);
            }
            inner = id;
            laid.push(id);
        }
    }
    laid
}

pub(crate) fn lanes_join(
    _: &mut HostState,
    world: &mut World,
    junction: AckeeEntity,
    speed: f32,
) -> u32 {
    let junction = from_abi_entity(junction);
    let Some(mouths) = api_roads::junction_mouths(world, junction) else {
        return 0;
    };
    let Some(all) = world.resource_mut::<WorldTraffic>() else {
        return 0;
    };
    let graph = &mut all.traffic.graph;
    let lanes: Vec<LaneId> = (graph.lanes())
        .filter(|(_, lane)| !lane.connector)
        .map(|(id, _)| id)
        .collect();
    let ways = lay_ways(graph, &lanes, &mouths, |_| speed);
    for (_, made) in &ways {
        if let Some(way) = made {
            all.owners.insert(*way, junction);
        }
    }
    ways.len() as u32
}

/// Leads those of the lanes `among` that end at each of a junction's mouths into those that begin at the others, at
/// the speed `speed` says for the lane come from. Answers that lane, and the connector where one was
/// laid, for each way.
pub(crate) fn lay_ways(
    graph: &mut LaneGraph,
    among: &[LaneId],
    mouths: &[(Vec3, Vec3, f32)],
    speed: impl Fn(LaneId) -> f32,
) -> Vec<(LaneId, Option<LaneId>)> {
    // The lanes that end and begin at each road's mouth, from its left to its right as they go.
    let at_mouth = |middle: Vec3, heading: Vec3, half: f32, arrives: bool| {
        let right = Vec3::new(-heading.z, 0.0, heading.x);
        let mut found: Vec<(f32, LaneId, i32)> = (among.iter())
            .filter_map(|&id| {
                let lane = graph.lane(id)?;
                let (at, way) = lane.at(if arrives { lane.length() } else { 0.0 });
                let (from, along) = (at - middle, if arrives { 1.0 } else { -1.0 });
                let here = from.dot(heading).abs() < 1.5
                    && from.dot(right).abs() < half + 0.5
                    && from.y.abs() < 2.0
                    && way.dot(heading) * along > 0.5;
                here.then(|| (from.dot(right) * along, id, lane.desc.priority))
            })
            .collect();
        found.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        found
    };
    let arriving: Vec<_> = mouths
        .iter()
        .map(|m| at_mouth(m.0, m.1, m.2, true))
        .collect();
    let leaving: Vec<_> = mouths
        .iter()
        .map(|m| at_mouth(m.0, m.1, m.2, false))
        .collect();
    let mut ways = Vec::new();
    for (i, into) in arriving.iter().enumerate() {
        for (o, out) in leaving.iter().enumerate() {
            if i == o || into.is_empty() || out.is_empty() {
                continue;
            }
            // Lane by lane from the right, the last taking what the others have left over.
            for k in 0..into.len().max(out.len()) {
                let pick = |lanes: &[(f32, LaneId, i32)]| lanes[lanes.len().saturating_sub(k + 1)];
                let (from, to) = (pick(into), pick(out));
                ways.push((from.1, to.1, from.2));
            }
        }
    }
    (ways.into_iter())
        .filter_map(|(from, to, priority)| {
            let before = graph.last_id();
            let way = graph.connect(from, to, speed(from), priority)?;
            Some((from, (way > before).then_some(way)))
        })
        .collect()
}

pub(crate) fn lane_connect(
    _: &mut HostState,
    world: &mut World,
    from: u32,
    to: u32,
    speed: f32,
    priority: i32,
) -> u32 {
    graph_mut(world)
        .and_then(|graph| graph.connect(from, to, speed, priority))
        .unwrap_or(NO_LANE)
}

pub(crate) fn lanes_beside(_: &mut HostState, world: &mut World, a: u32, b: u32) -> bool {
    graph_mut(world).is_some_and(|graph| graph.set_beside(a, b))
}

pub(crate) fn lane_remove(_: &mut HostState, world: &mut World, lane: u32) -> bool {
    graph_mut(world).is_some_and(|graph| graph.remove(lane))
}

pub(crate) fn lane_set_open(_: &mut HostState, world: &mut World, lane: u32, open: bool) -> bool {
    graph_mut(world).is_some_and(|graph| graph.set_open(lane, open))
}

pub(crate) fn lane_set_speed(_: &mut HostState, world: &mut World, lane: u32, speed: f32) -> bool {
    graph_mut(world).is_some_and(|graph| graph.set_speed(lane, speed))
}

pub(crate) fn lane_state(
    _: &mut HostState,
    world: &mut World,
    id: u32,
    distance: f32,
    out: OptOut<'_, AckeeLaneState>,
) -> bool {
    let Some(all) = world.resource::<WorldTraffic>() else {
        return false;
    };
    let Some(lane) = all.traffic.graph.lane(id) else {
        return false;
    };
    let (position, heading) = lane.at(if distance.is_finite() { distance } else { 0.0 });
    let mut flags = 0;
    if lane.open {
        flags |= ACKEE_LANE_OPEN;
    }
    if lane.connector {
        flags |= ACKEE_LANE_CONNECTOR;
    }
    out.set(AckeeLaneState {
        position: abi_vec3(position),
        heading: abi_vec3(heading),
        length: lane.length(),
        width: lane.desc.width,
        speed: lane.desc.speed,
        busy: all.traffic.busy().get(id as usize).copied().unwrap_or(0.0),
        kinds: lane.desc.kinds,
        flags,
    });
    true
}

pub(crate) fn lane_nearest(
    _: &mut HostState,
    world: &mut World,
    position: AckeeVec3,
    heading: AckeeVec3,
    reach: f32,
    kinds: u32,
    out: OptOut<'_, AckeeLanePlace>,
) -> bool {
    let heading = vec3(heading).try_normalize();
    let found = graph(world).and_then(|g| g.nearest(vec3(position), heading, reach, kinds));
    if let Some(found) = found {
        out.set(AckeeLanePlace {
            lane: found.lane,
            distance: found.distance,
        });
    }
    found.is_some()
}

pub(crate) fn route_find(
    _: &mut HostState,
    world: &mut World,
    from: AckeeLanePlace,
    to: AckeeLanePlace,
    kinds: u32,
    out: SliceOut<'_, u32>,
    seconds: OptOut<'_, f32>,
) -> u32 {
    let Some(all) = world.resource::<WorldTraffic>() else {
        return 0;
    };
    let traffic = &all.traffic;
    let Some((lanes, time)) = (traffic.graph).route(place(from), place(to), kinds, traffic.busy())
    else {
        return 0;
    };
    let count = lanes.len() as u32;
    out.fill(lanes);
    seconds.set(time);
    count
}

// ----- Drivers --------------------------------------------------------------------------------

/// Puts an entity into the traffic, or somewhere else in it.
fn drive(world: &mut World, entity: Entity, mut car: Car, height: f32) -> bool {
    let driver = TrafficDriverData::of(&car.driver).driver();
    car.driver = driver;
    let on_a_lane = graph(world).is_some_and(|g| g.lane(driver.lane).is_some());
    if !on_a_lane || !world.is_alive(entity) || parent(world, entity).is_some() {
        return false;
    }
    let data = TrafficDriverData::of(&driver);
    let car = TrafficCar {
        car,
        wrote: data,
        height,
        behind: NO_LANE,
        physical: None,
    };
    if let Some(transform) = pose(world, &car)
        && let Some(mine) = world.get_mut::<Transform>(entity)
    {
        (mine.translation, mine.rotation) = (transform.0, transform.1);
    }
    world.insert(entity, data).is_ok() && world.insert(entity, car).is_ok()
}

pub(crate) fn traffic_driver_add(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    at: AckeeLanePlace,
    desc: AckeeTrafficDriverDesc,
) -> bool {
    if !at.distance.is_finite() || !desc.height.is_finite() || desc.kinds == 0 {
        return false;
    }
    let driver = Driver {
        lane: at.lane,
        distance: at.distance,
        state: match desc.flags & ACKEE_TRAFFIC_PULL_OVER != 0 {
            true => state::PULLED_OVER,
            false => 0,
        },
        kinds: desc.kinds,
        length: desc.length,
        pace: desc.pace,
        acceleration: desc.acceleration,
        braking: desc.braking,
        headway: desc.headway,
        gap: desc.gap,
        ..Driver::default()
    };
    let entity = from_abi_entity(entity);
    let put = drive(world, entity, Car::new(driver, desc.seed), desc.height);
    if put {
        world.remove::<ScheduledRouteData>(entity);
    }
    put
}

pub(crate) fn traffic_driver_remove(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> bool {
    let entity = from_abi_entity(entity);
    let Some(car) = world.remove::<TrafficCar>(entity) else {
        return false;
    };
    world.remove::<TrafficDriverData>(entity);
    world.remove::<ScheduledRouteData>(entity);
    // A body the traffic moved is its own again.
    if car.physical == Some(false) {
        let kind = (world.get::<ackee_physics::RigidBody>(entity)).map(|body| body.0.kind);
        if let (Some(kind), Some(physics)) = (kind, world.resource_mut::<Physics>()) {
            physics.set_body_kind(entity, kind);
        }
    }
    true
}

pub(crate) fn traffic_driver_go(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    to: AckeeLanePlace,
) -> bool {
    let entity = from_abi_entity(entity);
    let there = to.lane == NO_LANE || graph(world).is_some_and(|g| g.lane(to.lane).is_some());
    if !there || !to.distance.is_finite() || !world.has::<TrafficCar>(entity) {
        return false;
    }
    world.remove::<ScheduledRouteData>(entity);
    let Some(data) = world.get_mut::<TrafficDriverData>(entity) else {
        return false;
    };
    (data.goal_lane, data.goal_distance) = (to.lane, to.distance);
    true
}

pub(crate) fn timetable_add(
    _: &mut HostState,
    world: &mut World,
    stops: &[AckeeTrafficStop],
    headway: f32,
) -> u32 {
    let sound = (1..=MAX_STOPS).contains(&stops.len())
        && headway.is_finite()
        && headway >= 0.0
        && (stops.iter()).all(|s| {
            s.dwell.is_finite()
                && s.dwell >= 0.0
                && s.place.distance.is_finite()
                && graph(world).is_some_and(|g| g.lane(s.place.lane).is_some())
        });
    if !sound {
        return 0;
    }
    let stops = (stops.iter())
        .map(|s| Stop {
            place: place(s.place),
            dwell: s.dwell,
        })
        .collect();
    let schedules = &mut all(world).traffic.schedules;
    schedules.push(Schedule::new(stops, headway));
    schedules.len() as u32
}

pub(crate) fn traffic_driver_keep(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    timetable: u32,
    first: u32,
) -> bool {
    let entity = from_abi_entity(entity);
    let stops = (world.resource::<WorldTraffic>())
        .and_then(|t| {
            t.traffic
                .schedules
                .get((timetable as usize).checked_sub(1)?)
        })
        .map_or(0, |s| s.stops.len());
    if first as usize >= stops || !world.has::<TrafficCar>(entity) {
        return false;
    }
    let keeps = ScheduledRouteData {
        timetable,
        stop: first,
    };
    world.insert(entity, keeps).is_ok()
}

pub(crate) fn traffic_set_physics(_: &mut HostState, world: &mut World, reach: f32) -> bool {
    if !reach.is_finite() || reach < 0.0 {
        return false;
    }
    all(world).physics_reach = reach;
    true
}

// ----- The rule `traffic` ---------------------------------------------------------------------

/// A place `distance` metres along a car's way, which may be before its lane or past it.
fn along(graph: &LaneGraph, car: &TrafficCar, mut distance: f32) -> Option<Vec3> {
    let lane = graph.lane(car.car.driver.lane)?;
    if distance < 0.0 {
        return Some(match graph.lane(car.behind) {
            Some(before) => before.at(before.length() + distance).0,
            // On along the lane backwards.
            None => lane.at(0.0).0 + lane.at(0.0).1 * distance,
        });
    }
    let mut last: &Lane = lane;
    for &id in car.car.route.iter().skip(1).take(4) {
        if distance <= last.length() || last.beside.contains(&id) {
            break;
        }
        distance -= last.length();
        last = graph.lane(id)?;
    }
    let past = (distance - last.length()).max(0.0);
    let (at, way) = last.at(distance);
    Some(at + way * past)
}

/// Where a car stands and how it is turned: its middle on the lane, pointing from where its
/// back wheels would be to its front.
fn pose(world: &World, car: &TrafficCar) -> Option<(Vec3, Quat)> {
    let graph = graph(world)?;
    let d = &car.car.driver;
    let (middle, way) = graph.lane(d.lane)?.at(d.distance);
    let reach = d.length * 0.3;
    let front = along(graph, car, d.distance + reach)?;
    let back = along(graph, car, d.distance - reach)?;
    let forward = (front - back).try_normalize().unwrap_or(way);
    let right = forward.cross(Vec3::Y).try_normalize()?;
    let up = right.cross(forward);
    let turn = Quat::from_mat3(&Mat3::from_cols(right, up, -forward));
    // Between the ends on a bend, as a real one is, and not out on the curve.
    let middle = middle.lerp((front + back) * 0.5, 0.5);
    Some((middle + right * d.side + up * car.height, turn))
}

/// Steers a vehicle at the place a little further on along its lane, and drives it at the
/// acceleration its driver wants.
fn steer(graph: &LaneGraph, car: &TrafficCar, at: &Transform, vehicle: &Vehicle) -> VehicleInput {
    let d = &car.car.driver;
    let look = (d.speed * 0.7).max(d.length);
    let wheelbase = {
        let z = || vehicle.desc.wheels.iter().map(|w| w.position[2]);
        (z().fold(f32::MIN, f32::max) - z().fold(f32::MAX, f32::min)).max(0.5)
    };
    let furthest = vehicle.desc.max_steer_degrees.to_radians().max(0.01);
    let steer = along(graph, car, d.distance + look).map_or(0.0, |target| {
        let to = at.rotation.inverse() * (target - at.translation);
        let far = (to.x * to.x + to.z * to.z).max(0.25);
        // The arc through the target, and the wheels' angle that drives it.
        libm::atanf(2.0 * to.x / far * wheelbase) / furthest
    });
    let wish = car.car.wish;
    let standing = d.state & state::ARRIVED != 0 || (wish <= 0.0 && d.speed < 0.5);
    VehicleInput {
        throttle: if standing || wish < 0.0 {
            0.0
        } else {
            (wish / d.acceleration).min(1.0)
        },
        brake: match standing {
            true => 1.0,
            false => (-wish / (d.braking * 2.0)).clamp(0.0, 1.0),
        },
        steer: steer.clamp(-1.0, 1.0),
        handbrake: standing,
        ..VehicleInput::default()
    }
}

/// How far along its way the physics has carried a car, which may be past its lane's end.
fn measure(graph: &LaneGraph, car: &Car, at: Vec3) -> f32 {
    let d = &car.driver;
    let Some((here, off)) = graph.along(d.lane, at) else {
        return d.distance;
    };
    let length = graph.lane(d.lane).map_or(0.0, Lane::length);
    let next = (car.route.get(1)).and_then(|&next| graph.along(next, at));
    match next {
        Some((there, aside)) if here > length - 0.1 && there > 0.0 && aside <= off + 0.1 => {
            length + there
        }
        _ => here,
    }
}

/// The rule `traffic`: moves every driver on by a fixed step.
pub fn update_traffic(world: &mut World, dt: f32) {
    let Some(mut all) = (world.resource_mut::<WorldTraffic>()).map(std::mem::take) else {
        return;
    };
    ackee_core::profile_scope!("traffic");
    // Lanes go with the road or the junction they were made for.
    let gone: Vec<LaneId> = (all.owners.iter())
        .filter(|(_, owner)| !world.is_alive(**owner))
        .map(|(lane, _)| *lane)
        .collect();
    for lane in gone {
        all.owners.remove(&lane);
        all.traffic.graph.remove(lane);
    }

    // In the entities' order, whatever order the world keeps them in.
    let mut entities: Vec<Entity> = (world.query_ref::<(Entity, &TrafficCar)>())
        .map(|(entity, _)| entity)
        .collect();
    entities.sort_unstable_by_key(|e| e.to_bits());
    let cameras: Vec<Vec3> = match all.physics_reach > 0.0 {
        true => (world.query_ref::<(Entity, &ackee_render::Camera)>())
            .filter(|(_, camera)| camera.active)
            .filter_map(|(entity, _)| Some(world_transform(world, entity)?.translation))
            .collect(),
        false => Vec::new(),
    };
    let mut drivers: Vec<(Entity, TrafficCar)> = Vec::with_capacity(entities.len());
    let mut cars: Vec<Car> = Vec::with_capacity(entities.len());
    for entity in entities {
        let (Some(&data), Some(&at)) = (
            world.get::<TrafficDriverData>(entity),
            world.get::<Transform>(entity),
        ) else {
            continue;
        };
        let timetable = world.get::<ScheduledRouteData>(entity).copied();
        let near = |reach: f32| {
            (cameras.iter()).any(|c| c.distance_squared(at.translation) < reach * reach)
        };
        let vehicle = world.has::<Vehicle>(entity);
        let speed = (world.resource::<Physics>())
            .and_then(|physics| physics.linear_velocity(entity))
            .map(|v| v.dot(at.rotation * Vec3::NEG_Z).max(0.0));
        let Some(mine) = world.get_mut::<TrafficCar>(entity) else {
            continue;
        };
        let mut car = std::mem::replace(&mut mine.car, Car::new(Driver::default(), 0));
        let (put, state) = (
            data.lane != mine.wrote.lane || data.distance != mine.wrote.distance,
            car.driver.state,
        );
        car.driver = Driver {
            state,
            ..data.driver()
        };
        car.schedule =
            timetable.and_then(|t| Some(((t.timetable as usize).checked_sub(1)?, t.stop as usize)));
        if put {
            car.moved();
            mine.behind = NO_LANE;
        }
        let reach = match mine.physical {
            Some(true) => all.physics_reach * HYSTERESIS,
            _ => all.physics_reach,
        };
        // Only a body the physics has made can be handed over.
        let physical = speed.map(|_| vehicle && near(reach));
        car.measured = NO_MEASURE;
        if mine.physical == Some(true) && physical == Some(true) && !put {
            car.measured = measure(&all.traffic.graph, &car, at.translation);
            car.driver.speed = speed.unwrap_or(0.0);
        }
        let mine = TrafficCar {
            car: Car::new(Driver::default(), 0),
            ..mine.clone()
        };
        if let Some(physical) = physical.filter(|&p| mine.physical != Some(p) || put)
            && let Some(physics) = world.resource_mut::<Physics>()
        {
            physics.set_body_kind(
                entity,
                match physical {
                    true => BodyKind::Dynamic,
                    false => BodyKind::Kinematic,
                },
            );
            if physical {
                let forward = at.rotation * Vec3::NEG_Z;
                physics.set_linear_velocity(entity, forward * car.driver.speed);
            }
        }
        cars.push(car);
        drivers.push((entity, TrafficCar { physical, ..mine }));
    }
    let driving = cars.len();
    // Vehicles that do not drive by the traffic are in its way.
    let mut others: Vec<(Entity, Vec3, Vec3)> = (world.query_ref::<(Entity, &Vehicle)>())
        .filter(|(entity, _)| !world.has::<TrafficCar>(*entity))
        .filter_map(|(entity, _)| {
            let at = world_transform(world, entity)?;
            Some((entity, at.translation, at.rotation * Vec3::NEG_Z))
        })
        .collect();
    others.sort_unstable_by_key(|(entity, ..)| entity.to_bits());
    for (entity, at, forward) in others {
        let Some(on) = all.traffic.graph.nearest(at, None, 2.5, u32::MAX) else {
            continue;
        };
        let way = (all.traffic.graph.lane(on.lane)).map_or(forward, |l| l.at(on.distance).1);
        let speed = (world.resource::<Physics>())
            .and_then(|physics| physics.linear_velocity(entity))
            .map_or(0.0, |v| v.dot(way).max(0.0));
        let mut car = Car::new(
            Driver {
                lane: on.lane,
                distance: on.distance,
                speed,
                ..Driver::default()
            },
            0,
        );
        car.obstacle = true;
        cars.push(car);
    }

    all.traffic.step(&mut cars, dt);

    cars.truncate(driving);
    *world.resource_mut::<WorldTraffic>().expect("taken above") = all;
    for ((entity, mut mine), car) in drivers.into_iter().zip(cars) {
        let before = mine.wrote.lane;
        mine.car = car;
        if mine.car.driver.lane != before {
            let follows = (graph(world).and_then(|g| g.lane(before)))
                .is_some_and(|lane| lane.next.contains(&mine.car.driver.lane));
            mine.behind = if follows { before } else { NO_LANE };
        }
        let physical = mine.physical == Some(true);
        let d = &mut mine.car.driver;
        d.state = match physical {
            true => d.state | state::PHYSICAL,
            false => d.state & !state::PHYSICAL,
        };
        mine.wrote = TrafficDriverData::of(d);
        if let (Some((_, stop)), Some(row)) = (
            mine.car.schedule,
            world.get_mut::<ScheduledRouteData>(entity),
        ) && row.stop != stop as u32
        {
            row.stop = stop as u32;
        }
        if physical {
            let input = match (
                graph(world),
                world.get::<Transform>(entity),
                world.get::<Vehicle>(entity),
            ) {
                (Some(graph), Some(at), Some(vehicle)) => steer(graph, &mine, at, vehicle),
                _ => VehicleInput::default(),
            };
            if let Some(vehicle) = world.get_mut::<Vehicle>(entity) {
                vehicle.input = input;
            }
        } else if let Some((at, turn)) = pose(world, &mine)
            && let Some(transform) = world.get_mut::<Transform>(entity)
            && (transform.translation, transform.rotation) != (at, turn)
        {
            (transform.translation, transform.rotation) = (at, turn);
        }
        if let Some(row) = world.get_mut::<TrafficDriverData>(entity) {
            *row = mine.wrote;
        }
        if let Some(car) = world.get_mut::<TrafficCar>(entity) {
            *car = mine;
        }
    }
}

/// Moves the lanes with the rest of the world when its origin moves.
pub fn shift_traffic(world: &mut World, delta: Vec3) {
    if let Some(graph) = graph_mut(world) {
        graph.shift_origin(delta);
    }
}

/// Takes the lanes of a scene that is going with it.
pub fn clear_lanes(world: &mut World) {
    world.remove_resource::<WorldTraffic>();
}

// ----- Scenes and saves -----------------------------------------------------------------------

/// What a scene file says of the world's lanes: all of them in a save of a project that keeps
/// its world's changes, or where the scene came with some.
pub fn save_lanes(world: &World, edits: bool) -> Option<Box<LanesDesc>> {
    let all = world.resource::<WorldTraffic>()?;
    let graph = &all.traffic.graph;
    if graph.is_empty() || !(edits || all.authored) {
        return None;
    }
    let origin = world.resource::<WorldOrigin>().copied().unwrap_or_default();
    // A road is found again by its place in the save, so only with the save that has the roads.
    let owner = |lane: LaneId| {
        (edits.then(|| all.owners.get(&lane)).flatten())
            .and_then(|&entity| api_roads::saved_place(world, entity))
            .map(|(junction, i)| match junction {
                true => LaneOwner::Junction(i),
                false => LaneOwner::Road(i),
            })
    };
    let mut desc = LanesDesc {
        physics_reach: all.physics_reach,
        last_id: graph.last_id(),
        ..LanesDesc::default()
    };
    for (id, lane) in graph.lanes() {
        if !lane.open {
            desc.closed.push(id);
        }
        desc.beside.extend(
            (lane.beside.iter())
                .filter(|&&other| other > id)
                .map(|&other| (id, other)),
        );
        if lane.connector {
            for (&from, &to) in lane.before.iter().zip(&lane.next) {
                desc.ways.push(WayEntry {
                    from,
                    to,
                    id,
                    speed: lane.desc.speed,
                    priority: lane.desc.priority,
                    owner: owner(id),
                });
            }
            continue;
        }
        let at = lane.desc.points[0];
        desc.lanes.push(LaneEntry {
            id,
            points: (lane.desc.points.iter())
                .map(|p| (*p - at).to_array())
                .collect(),
            at: origin.absolute(at),
            width: lane.desc.width,
            speed: lane.desc.speed,
            kinds: lane.desc.kinds,
            priority: lane.desc.priority,
            owner: owner(id),
        });
        // Lanes whose ends touch lead into each other without a connector.
        for &to in &lane.next {
            if graph.lane(to).is_some_and(|l| !l.connector) {
                desc.ways.push(WayEntry {
                    from: id,
                    to,
                    id: 0,
                    speed: lane.desc.speed,
                    priority: 0,
                    owner: None,
                });
            }
        }
    }
    desc.timetables = (all.traffic.schedules.iter())
        .map(|s| TimetableEntry {
            stops: (s.stops.iter())
                .map(|s| (s.place.lane, s.place.distance, s.dwell))
                .collect(),
            headway: s.headway,
        })
        .collect();
    Some(Box::new(desc))
}

/// Lays a scene's lanes, before its entities come and drive on them.
pub fn load_lanes(world: &mut World, desc: &LanesDesc) {
    let origin = world.resource::<WorldOrigin>().copied().unwrap_or_default();
    let mut all = WorldTraffic {
        authored: true,
        physics_reach: desc.physics_reach.max(0.0),
        ..WorldTraffic::default()
    };
    let graph = &mut all.traffic.graph;
    for entry in &desc.lanes {
        let at = origin.local(entry.at);
        let lane = LaneDesc {
            points: (entry.points.iter()).map(|p| at + Vec3::from(*p)).collect(),
            width: entry.width,
            speed: entry.speed,
            kinds: entry.kinds,
            priority: entry.priority,
        };
        if graph.add_as(entry.id, lane).is_none() {
            ackee_core::log::error!(id = entry.id, "a scene's lane cannot be laid");
        }
    }
    // New connectors come after every id the scene names.
    let named = desc.ways.iter().map(|way| way.id).max().unwrap_or(0);
    graph.reserve(desc.last_id.max(named));
    for way in &desc.ways {
        let id = if way.id == 0 {
            graph.last_id() + 1
        } else {
            way.id
        };
        if (graph.connect_as(id, way.from, way.to, way.speed, way.priority)).is_none() {
            ackee_core::log::error!(way.from, way.to, "a scene's lanes cannot be connected");
        }
    }
    for &(a, b) in &desc.beside {
        if !graph.set_beside(a, b) {
            ackee_core::log::error!(a, b, "a scene's lanes cannot be side by side");
        }
    }
    for &lane in &desc.closed {
        graph.set_open(lane, false);
    }
    all.traffic.schedules = (desc.timetables.iter())
        .map(|t| {
            let stops = (t.stops.iter())
                .map(|&(lane, distance, dwell)| Stop {
                    place: Place { lane, distance },
                    dwell,
                })
                .collect();
            Schedule::new(stops, t.headway)
        })
        .collect();
    world.insert_resource(all);
}

/// Has a save's lanes go with the roads and the junctions they were made for again: `built` are
/// those of the save, in order.
pub fn own_lanes(world: &mut World, desc: &LanesDesc, built: &[Vec<Option<Entity>>; 2]) {
    let owned = (desc.lanes.iter().map(|lane| (lane.id, lane.owner)))
        .chain(desc.ways.iter().map(|way| (way.id, way.owner)));
    let Some(all) = world.resource_mut::<WorldTraffic>() else {
        return;
    };
    for (lane, owner) in owned {
        let (list, i) = match owner {
            Some(LaneOwner::Road(i)) => (&built[0], i),
            Some(LaneOwner::Junction(i)) => (&built[1], i),
            None => continue,
        };
        if let Some(Some(entity)) = list.get(i as usize) {
            all.owners.insert(lane, *entity);
        }
    }
}

/// What a scene file says of an entity that drives.
pub fn save_driver(world: &World, entity: Entity) -> Option<TrafficDriverDesc> {
    let (car, data) = (
        world.get::<TrafficCar>(entity)?,
        world.get::<TrafficDriverData>(entity)?,
    );
    Some(TrafficDriverDesc {
        lane: data.lane,
        distance: data.distance,
        speed: data.speed,
        goal: (data.goal_lane != NO_LANE).then_some((data.goal_lane, data.goal_distance)),
        timetable: (world.get::<ScheduledRouteData>(entity)).map(|t| (t.timetable, t.stop)),
        kinds: data.kinds,
        length: data.length,
        height: car.height,
        pace: data.pace,
        acceleration: data.acceleration,
        braking: data.braking,
        headway: data.headway,
        gap: data.gap,
        pulls_over: data.state & state::PULLED_OVER != 0,
        seed: car.car.seed,
    })
}

/// Has a scene's entity drive as its file says. False where its lane is not there.
pub fn load_driver(world: &mut World, entity: Entity, desc: &TrafficDriverDesc) -> bool {
    let (goal_lane, goal_distance) = desc.goal.unwrap_or_default();
    let driver = Driver {
        lane: desc.lane,
        distance: desc.distance,
        speed: desc.speed,
        side: 0.0,
        goal_lane,
        goal_distance,
        state: if desc.pulls_over {
            state::PULLED_OVER
        } else {
            0
        },
        kinds: desc.kinds,
        length: desc.length,
        pace: desc.pace,
        acceleration: desc.acceleration,
        braking: desc.braking,
        headway: desc.headway,
        gap: desc.gap,
    };
    let seed = match desc.seed {
        0 => entity.index(),
        seed => seed,
    };
    let put = drive(world, entity, Car::new(driver, seed), desc.height);
    if let Some((timetable, stop)) = desc.timetable.filter(|_| put) {
        let _ = world.insert(entity, ScheduledRouteData { timetable, stop });
    }
    put
}

/// Every driver's place and speed by their exact bits, in the entities' order: what two runs of
/// one game are compared by. `None` without any.
pub fn traffic_hash(world: &World) -> Option<u64> {
    let mut rows: Vec<(Entity, TrafficDriverData)> = (world
        .query_ref::<(Entity, &TrafficDriverData)>())
    .map(|(entity, data)| (entity, *data))
    .collect();
    rows.sort_unstable_by_key(|(entity, _)| entity.to_bits());
    if rows.is_empty() {
        return None;
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for (_, d) in rows {
        for part in [d.lane, d.distance.to_bits(), d.speed.to_bits(), d.state] {
            hash = (hash ^ u64::from(part)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    Some(hash)
}
